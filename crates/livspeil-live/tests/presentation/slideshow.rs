// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! T82 (A65): a fullscreen slideshow on the default path. Every image is
//! one flat colour of its own, so the pixels of each frame say which
//! image it shows, and whether all of it is that image.

use std::path::Path;
use std::sync::mpsc;

use livspeil_floor::session::{FlipTap, FlippedFrame, Frame};

use super::pixels::{Band, Reader, coverage};
use super::{Display, host_on, installed, seat_file};

/// The colours of the images, in order; none is black, feh's background.
const COLOURS: [u32; 8] = [
    0xe0_20_20, 0x20_c0_30, 0x20_40_e0, 0xe0_c0_20, 0xc0_30_c0, 0x20_c0_c0, 0xf0_f0_f0, 0x80_60_40,
];

/// One image of the slideshow: `size` pixels of `colour`.
#[derive(Clone, Copy, Debug)]
struct Slide {
    colour: u32,
    size: (u32, u32),
}

impl Slide {
    fn write(self, path: &Path) {
        let (w, h) = self.size;
        let [_, r, g, b] = self.colour.to_be_bytes();
        let mut ppm = format!("P6\n{w} {h}\n255\n").into_bytes();
        ppm.extend([r, g, b].repeat(w as usize * h as usize));
        std::fs::write(path, ppm).expect("image");
    }

    /// Whether `bands` show this slide and nothing else: its colour in
    /// the middle of a `screen`, at its size, and black around it.
    fn fills(self, bands: &[Band], screen: (u32, u32)) -> bool {
        let shown = (self.size.0.min(screen.0), self.size.1.min(screen.1));
        let want = shown.0 as usize * shown.1 as usize;
        let total = screen.0 as usize * screen.1 as usize;
        let covered = coverage(bands, screen.0 as usize);
        match covered.as_slice() {
            [(colour, _)] => *colour == self.colour && want == total,
            [a, b] => {
                let (slide, around) = if a.0 == self.colour { (a, b) } else { (b, a) };
                slide.0 == self.colour && slide.1 == want && around.0 == 0
            }
            _ => false,
        }
    }
}

/// What one frame that reached the screen showed.
#[derive(Debug)]
struct Seen {
    sequence: u32,
    frame: Frame,
    /// The slide it shows whole, if it does.
    slide: Option<usize>,
    /// What it shows otherwise, in words.
    says: String,
}

impl Seen {
    fn of(
        sequence: u32,
        frame: Frame,
        slides: &[Slide],
        bands: &[Band],
        screen: (u32, u32),
    ) -> Seen {
        Seen {
            sequence,
            frame,
            slide: slides.iter().position(|s| s.fills(bands, screen)),
            says: describe(slides, bands, screen),
        }
    }
}

fn describe(slides: &[Slide], bands: &[Band], screen: (u32, u32)) -> String {
    let total = (screen.0 * screen.1) as f64;
    let covered = coverage(bands, screen.0 as usize);
    let parts: Vec<String> = covered
        .iter()
        .take(4)
        .map(|(colour, pixels)| {
            let name = match slides.iter().position(|s| s.colour == *colour) {
                Some(slide) => format!("slide {slide}"),
                None if *colour == 0 => "black".to_owned(),
                None => format!("#{colour:06x}"),
            };
            format!("{name} {:.1}%", *pixels as f64 * 100.0 / total)
        })
        .collect();
    format!(
        "{} ({} colours, {} bands)",
        parts.join(", "),
        covered.len(),
        bands.len()
    )
}

/// Play `slides` in feh, fullscreen on `display`, with `seat` as its
/// `seat.toml`: every frame that reached the screen, described.
fn play(slides: &[Slide], display: Display, seat: &str) -> Option<Vec<Seen>> {
    if !installed("feh") || !installed("Xwayland") {
        eprintln!("SKIPPING: feh or XWayland is not installed");
        return None;
    }
    let reader = Reader::new()?;
    let dir = tempfile::tempdir().expect("temporary directory");
    let home = dir.path().join("home");
    std::fs::create_dir_all(&home).expect("home");
    let mut command = format!(
        "env HOME={home} XDG_CONFIG_HOME={home} feh --fullscreen --hide-pointer \
         --no-menus --slideshow-delay 0.5 --on-last-slide quit",
        home = home.display(),
    );
    for (i, slide) in slides.iter().enumerate() {
        let path = dir.path().join(format!("{i:02}.ppm"));
        slide.write(&path);
        command.push_str(&format!(" {}", path.display()));
    }
    // Read at the vblank, described on a thread of its own: the next
    // vblank waits for the copy only.
    let (send, frames) = mpsc::channel();
    let screen = display.size;
    let tap = FlipTap::new(move |shown: FlippedFrame| {
        let pixels = reader.read(shown.plane, shown.size);
        let _ = send.send((shown.sequence, shown.frame, pixels));
    });
    let described = {
        let slides = slides.to_vec();
        std::thread::spawn(move || {
            frames
                .into_iter()
                .map(|(sequence, frame, pixels)| {
                    Seen::of(sequence, frame, &slides, &pixels.bands(), screen)
                })
                .collect::<Vec<Seen>>()
        })
    };
    let display = Display {
        on_flip: Some(tap),
        ..display
    };
    let ran = host_on(display, &command, Vec::new(), seat_file(dir.path(), seat));
    let seen = described.join().expect("every frame described");
    ran.map(|_| seen)
}

/// The frames from the first that shows the first of `slides` to the last
/// that shows the last one: feh opening and closing is not part of it.
/// Empty when either never showed whole.
fn slideshow(seen: &[Seen], slides: usize) -> &[Seen] {
    let first = seen.iter().position(|s| s.slide == Some(0));
    let last = seen.iter().rposition(|s| s.slide == Some(slides - 1));
    match (first, last) {
        (Some(first), Some(last)) => seen.get(first..=last).unwrap_or_default(),
        _ => &[],
    }
}

/// What is wrong with a [`slideshow`]: a frame that shows no
/// slide whole, or a slide that is neither the one before nor the next.
fn faults(shown: &[Seen]) -> Vec<String> {
    if shown.is_empty() {
        return vec!["the first or the last slide never showed whole".to_owned()];
    }
    let mut faults = Vec::new();
    let mut before = 0;
    for s in shown {
        match s.slide {
            None => faults.push(format!("vblank {}: {}", s.sequence, s.says)),
            Some(now) if now != before && now != before + 1 => faults.push(format!(
                "vblank {}: slide {now} after slide {before}",
                s.sequence
            )),
            Some(_) => {}
        }
        before = s.slide.unwrap_or(before);
    }
    faults
}

/// Slides of the screen's size.
fn whole(size: (u32, u32)) -> Vec<Slide> {
    COLOURS
        .iter()
        .map(|&colour| Slide { colour, size })
        .collect()
}

/// Slides smaller than the screen, each of another size: feh draws them
/// in the middle, black around them.
fn smaller((w, h): (u32, u32)) -> Vec<Slide> {
    COLOURS
        .iter()
        .enumerate()
        .map(|(i, &colour)| {
            let i = i as u32;
            // Wide and tall ones in turn, so each uncovers part of the last.
            let size = if i.is_multiple_of(2) {
                (w - 40 - 20 * i, h / 2 + 10 * i)
            } else {
                (w / 2 + 10 * i, h - 40 - 20 * i)
            };
            Slide { colour, size }
        })
        .collect()
}

fn check(name: &str, slides: &[Slide], display: Display, seat: &str) {
    let Some(seen) = play(slides, display, seat) else {
        return;
    };
    let shown = slideshow(&seen, slides.len());
    // Every frame, when there is no slideshow to show.
    for s in if shown.is_empty() { &seen } else { shown } {
        let whole = s.slide.map_or("no slide whole", |_| "whole");
        eprintln!(
            "{name}: vblank {:>4} {:?}: {whole}: {}",
            s.sequence, s.frame, s.says
        );
    }
    let faults = faults(shown);
    assert!(faults.is_empty(), "{name}: {faults:#?}");
}

/// T82 (A65): by default (composed, D105) each image of feh's slideshow
/// follows the one before it on the screen with nothing between them:
/// no background, no part of either, no earlier image.
#[test]
#[ignore = "a probe: needs a GPU, XWayland and feh"]
fn t82_a_composed_slideshow_shows_each_image_whole() {
    let display = Display::default();
    check("whole", &whole(display.size), display, "");
}

/// T82 with images smaller than the screen, of different sizes.
#[test]
#[ignore = "a probe: needs a GPU, XWayland and feh"]
fn t82_a_composed_slideshow_of_smaller_images() {
    let display = Display::default();
    check("smaller", &smaller(display.size), display, "");
}

/// T82 on a screen like the owner's: 2560x1440 at 165 Hz.
#[test]
#[ignore = "a probe: needs a GPU, XWayland and feh"]
fn t82_a_composed_slideshow_at_165_hz() {
    let display = Display {
        size: (2560, 1440),
        refresh_mhz: 165_000,
        ..Display::default()
    };
    check("165 Hz", &smaller(display.size), display, "");
}

/// T82's look at feh's own buffers: what each holds, shown as it is.
#[test]
#[ignore = "a probe: needs a GPU, XWayland and feh"]
fn t82_the_apps_own_buffers_show_each_image_whole() {
    let display = Display::default();
    let seat = "scanout = \"on\"\n";
    check("feh's own", &smaller(display.size), display, seat);
}

/// What T82 calls a fault, on pictures made by hand (no GPU): without
/// this, a probe that never fails would prove nothing.
mod verdict {
    use super::*;

    const SCREEN: (u32, u32) = (100, 50);

    /// Frames showing `pictures` in turn.
    fn faults_of(slides: &[Slide], pictures: &[Vec<Band>]) -> Vec<String> {
        let seen: Vec<Seen> = (1..)
            .zip(pictures)
            .map(|(n, bands)| Seen::of(n, Frame::Buffer(0), slides, bands, SCREEN))
            .collect();
        faults(slideshow(&seen, slides.len()))
    }

    /// The whole screen in `colour`.
    fn flat(colour: u32) -> Vec<Band> {
        vec![band(0, 50, &[(0, colour)])]
    }

    fn band(from: usize, to: usize, spans: &[(usize, u32)]) -> Band {
        Band {
            from,
            to,
            spans: spans.to_vec(),
        }
    }

    #[test]
    fn old_then_new_is_clean_however_often_each_shows() {
        let slides = &whole(SCREEN)[..3];
        let shown = [0, 0, 1, 2, 2].map(|i: usize| flat(COLOURS[i]));
        assert_eq!(faults_of(slides, &shown), Vec::<String>::new());
    }

    #[test]
    fn black_between_two_slides_is_a_fault() {
        let slides = &whole(SCREEN)[..2];
        let shown = [flat(COLOURS[0]), flat(0), flat(COLOURS[1])];
        assert_eq!(
            faults_of(slides, &shown),
            ["vblank 2: black 100.0% (1 colours, 1 bands)"]
        );
    }

    #[test]
    fn one_row_of_the_old_slide_in_the_new_is_a_fault() {
        let slides = &whole(SCREEN)[..2];
        let mixed = vec![
            band(0, 49, &[(0, COLOURS[1])]),
            band(49, 50, &[(0, COLOURS[0])]),
        ];
        let shown = [flat(COLOURS[0]), mixed, flat(COLOURS[1])];
        assert_eq!(
            faults_of(slides, &shown),
            ["vblank 2: slide 1 98.0%, slide 0 2.0% (2 colours, 2 bands)"]
        );
    }

    #[test]
    fn an_earlier_slide_again_is_a_fault() {
        let slides = &whole(SCREEN)[..3];
        let shown = [0, 1, 0, 1, 2].map(|i: usize| flat(COLOURS[i]));
        assert_eq!(
            faults_of(slides, &shown),
            ["vblank 3: slide 0 after slide 1"]
        );
    }

    #[test]
    fn a_smaller_slide_needs_its_size_and_black_around_it() {
        let slide = Slide {
            colour: COLOURS[0],
            size: (60, 30),
        };
        let shown = |to: usize, around: u32| {
            vec![
                band(0, 10, &[(0, around)]),
                band(10, to, &[(0, around), (20, COLOURS[0]), (80, around)]),
                band(to, 50, &[(0, around)]),
            ]
        };
        assert!(slide.fills(&shown(40, 0), SCREEN));
        assert!(!slide.fills(&shown(39, 0), SCREEN), "a row short");
        assert!(!slide.fills(&shown(40, COLOURS[1]), SCREEN), "not black");
    }
}
