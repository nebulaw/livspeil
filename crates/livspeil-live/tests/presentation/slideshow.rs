// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! T82 (A65): a fullscreen slideshow on the default path. Every image is
//! one flat colour of its own, so the pixels of each frame say which
//! image it shows, and whether all of it is that image.

use std::path::Path;
use std::sync::mpsc;

use livspeil_floor::session::{FlipTap, FlippedFrame, Frame, Vblank};

use super::pixels::{Band, Reader, coverage};
use super::{Display, host_on, installed, seat_file};

/// The colours of the images, in order; none is black, feh's background.
const COLOURS: [u32; 8] = [
    0xe0_20_20, 0x20_c0_30, 0x20_40_e0, 0xe0_c0_20, 0xc0_30_c0, 0x20_c0_c0, 0xf0_f0_f0, 0x80_60_40,
];

/// One image of the slideshow: `size` pixels of `colour`, no larger than
/// the screen.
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

    /// Whether `bands` show this slide and nothing else: all of it, in
    /// the middle of a `screen`, and black around it. An odd margin may
    /// have its spare pixel on either side.
    fn fills(self, bands: &[Band], screen: (u32, u32)) -> bool {
        let across = margins(self.size.0, screen.0);
        let down = margins(self.size.1, screen.1);
        across.iter().any(|&left| {
            down.iter()
                .any(|&top| bands == self.at((left, top), screen))
        })
    }

    /// The bands of a black `screen` with this slide at `left`, `top`.
    fn at(self, (left, top): (u32, u32), screen: (u32, u32)) -> Vec<Band> {
        let (right, bottom) = (left + self.size.0, top + self.size.1);
        let spans = [
            (0, left, 0),
            (left, right, self.colour),
            (right, screen.0, 0),
        ];
        let slide: Vec<(u32, u32, u32)> = spans.into_iter().filter(|(x, end, _)| x < end).collect();
        let black = vec![(0, screen.0, 0)];
        [
            (0, top, &black),
            (top, bottom, &slide),
            (bottom, screen.1, &black),
        ]
        .into_iter()
        .filter(|(from, to, _)| from < to)
        .map(|(from, to, spans)| Band {
            from: from as usize,
            to: to as usize,
            spans: spans.iter().map(|&(x, _, c)| (x as usize, c)).collect(),
        })
        .collect()
    }
}

/// Where `size` pixels may start to be in the middle of `screen`.
fn margins(size: u32, screen: u32) -> [u32; 2] {
    let spare = screen.saturating_sub(size);
    [spare / 2, spare.div_ceil(2)]
}

/// How an app's picture reaches the screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Route {
    /// Live draws it into a buffer of the screen's (the default, D105).
    Composed,
    /// The app's own buffer is shown as it is.
    Direct,
}

impl Route {
    /// The `seat.toml` that asks for it.
    fn seat(self) -> &'static str {
        match self {
            Route::Composed => "",
            Route::Direct => "scanout = \"on\"\n",
        }
    }

    fn of(frame: Frame) -> Route {
        match frame {
            Frame::Buffer(_) => Route::Composed,
            Frame::Client(_) => Route::Direct,
        }
    }
}

/// What a frame's pixels are.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Shows {
    /// This slide, whole, and nothing else.
    Slide(usize),
    /// Anything else.
    NoSlide,
    /// Unknown: the frame could not be read.
    Unread,
}

/// What one frame that reached the screen showed.
#[derive(Debug)]
struct Seen {
    sequence: u32,
    frame: Frame,
    shows: Shows,
    /// The same in words: the colours and where they are, or why it could
    /// not be read.
    says: String,
}

impl Seen {
    fn of(
        sequence: u32,
        frame: Frame,
        slides: &[Slide],
        picture: Result<Vec<Band>, String>,
        screen: (u32, u32),
    ) -> Seen {
        let (shows, says) = match picture {
            Ok(bands) => (
                slides
                    .iter()
                    .position(|s| s.fills(&bands, screen))
                    .map_or(Shows::NoSlide, Shows::Slide),
                describe(slides, &bands, screen),
            ),
            Err(why) => (Shows::Unread, format!("not read: {why}")),
        };
        Seen {
            sequence,
            frame,
            shows,
            says,
        }
    }
}

fn describe(slides: &[Slide], bands: &[Band], screen: (u32, u32)) -> String {
    let total = (screen.0 * screen.1) as f64;
    let covered = coverage(bands, screen.0 as usize);
    let parts: Vec<String> = covered
        .iter()
        .take(4)
        .map(|c| {
            let name = match slides.iter().position(|s| s.colour == c.colour) {
                Some(slide) => format!("slide {slide}"),
                None if c.colour == 0 => "black".to_owned(),
                None => format!("#{:06x}", c.colour),
            };
            let share = c.pixels as f64 * 100.0 / total;
            format!("{name} {share:.1}% in x {:?} y {:?}", c.columns, c.rows)
        })
        .collect();
    format!(
        "{} ({} colours, {} bands)",
        parts.join(", "),
        covered.len(),
        bands.len()
    )
}

/// Play `slides` in feh, fullscreen on `display`, by `route`: every frame
/// that reached the screen, described.
fn play(slides: &[Slide], display: Display, route: Route) -> Option<Vec<Seen>> {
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
        let pixels = shown
            .plane
            .map_err(|e| e.to_string())
            .and_then(|plane| reader.read(plane, shown.size));
        let _ = send.send((shown.sequence, shown.frame, pixels));
    });
    let described = {
        let slides = slides.to_vec();
        std::thread::spawn(move || {
            frames
                .into_iter()
                .map(|(sequence, frame, pixels)| {
                    let picture = pixels.map(|p| p.bands());
                    Seen::of(sequence, frame, &slides, picture, screen)
                })
                .collect::<Vec<Seen>>()
        })
    };
    let display = Display {
        on_flip: Some(tap),
        ..display
    };
    let settings = seat_file(dir.path(), route.seat());
    let vblanks = host_on(display, &command, Vec::new(), settings);
    let seen = described.join().expect("every frame described");
    let vblanks = vblanks?;
    assert_eq!(
        seen.iter()
            .map(|s| (s.sequence, s.frame))
            .collect::<Vec<_>>(),
        flips(&vblanks),
        "the frames read are the flips the screen recorded"
    );
    Some(seen)
}

/// The flips of `vblanks`: each one's vblank and frame.
fn flips(vblanks: &[Vblank]) -> Vec<(u32, Frame)> {
    vblanks
        .iter()
        .filter_map(|v| v.flipped.map(|frame| (v.sequence, frame)))
        .collect()
}

/// The frames from the first that shows the first of `slides` to the last
/// that shows the last one: feh opening and closing is not part of it.
/// Empty when either never showed whole.
fn slideshow(seen: &[Seen], slides: usize) -> &[Seen] {
    let first = seen.iter().position(|s| s.shows == Shows::Slide(0));
    let last = seen
        .iter()
        .rposition(|s| s.shows == Shows::Slide(slides - 1));
    match (first, last) {
        (Some(first), Some(last)) => seen.get(first..=last).unwrap_or_default(),
        _ => &[],
    }
}

/// What is wrong with what was `seen` of `slides` by `route`: in the
/// [`slideshow`], a frame that shows no slide whole, a slide that is
/// neither the one before nor the next, or a frame that came another way;
/// and anywhere, a frame that could not be read.
fn faults(seen: &[Seen], slides: usize, route: Route) -> Vec<String> {
    let mut faults: Vec<String> = seen
        .iter()
        .filter(|s| s.shows == Shows::Unread)
        .map(|s| format!("vblank {}: {}", s.sequence, s.says))
        .collect();
    let shown = slideshow(seen, slides);
    if shown.is_empty() {
        faults.push("the first or the last slide never showed whole".to_owned());
    }
    let mut before = 0;
    for s in shown {
        let at = s.sequence;
        match s.shows {
            Shows::Slide(now) => {
                if now != before && now != before + 1 {
                    faults.push(format!("vblank {at}: slide {now} after slide {before}"));
                }
                before = now;
            }
            Shows::NoSlide => faults.push(format!("vblank {at}: {}", s.says)),
            Shows::Unread => {}
        }
        if Route::of(s.frame) != route {
            faults.push(format!("vblank {at}: {:?} is not {route:?}", s.frame));
        }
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

fn check(name: &str, slides: &[Slide], display: Display, route: Route) {
    let Some(seen) = play(slides, display, route) else {
        return;
    };
    let shown = slideshow(&seen, slides.len());
    // Every frame, when there is no slideshow to show.
    for s in if shown.is_empty() { &seen } else { shown } {
        eprintln!(
            "{name}: vblank {:>4} {:?}: {:?}: {}",
            s.sequence, s.frame, s.shows, s.says
        );
    }
    let faults = faults(&seen, slides.len(), route);
    assert!(faults.is_empty(), "{name}: {faults:#?}");
}

/// T82 (A65): by default (composed, D105) each image of feh's slideshow
/// follows the one before it on the screen with nothing between them:
/// no background, no part of either, no earlier image.
#[test]
#[ignore = "a probe: needs a GPU, XWayland and feh"]
fn t82_a_composed_slideshow_shows_each_image_whole() {
    let display = Display::default();
    check("whole", &whole(display.size), display, Route::Composed);
}

/// T82 with images smaller than the screen, of different sizes.
#[test]
#[ignore = "a probe: needs a GPU, XWayland and feh"]
fn t82_a_composed_slideshow_of_smaller_images() {
    let display = Display::default();
    check("smaller", &smaller(display.size), display, Route::Composed);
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
    check("165 Hz", &smaller(display.size), display, Route::Composed);
}

/// T82's look at feh's own buffers: what each holds, shown as it is.
#[test]
#[ignore = "a probe: needs a GPU, XWayland and feh"]
fn t82_the_apps_own_buffers_show_each_image_whole() {
    let display = Display::default();
    check("feh's own", &smaller(display.size), display, Route::Direct);
}

/// What T82 calls a fault, on pictures made by hand (no GPU): without
/// this, a probe that never fails would prove nothing.
mod verdict {
    use super::*;

    const SCREEN: (u32, u32) = (100, 50);

    /// What is wrong with frames of Live's showing `pictures` in turn.
    fn faults_of(slides: &[Slide], pictures: &[Vec<Band>]) -> Vec<String> {
        let pictures = pictures.iter().cloned().map(Ok);
        faults(&seen_of(slides, pictures), slides.len(), Route::Composed)
    }

    fn seen_of(
        slides: &[Slide],
        pictures: impl IntoIterator<Item = Result<Vec<Band>, String>>,
    ) -> Vec<Seen> {
        (1..)
            .zip(pictures)
            .map(|(n, picture)| Seen::of(n, Frame::Buffer(0), slides, picture, SCREEN))
            .collect()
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
            ["vblank 2: black 100.0% in x 0..100 y 0..50 (1 colours, 1 bands)"]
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
            ["vblank 2: slide 1 98.0% in x 0..100 y 0..49, \
                 slide 0 2.0% in x 0..100 y 49..50 (2 colours, 2 bands)"]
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
    fn an_unread_frame_is_a_fault_wherever_it_is() {
        let slides = &whole(SCREEN)[..2];
        let lost = || Err("lost".to_owned());
        let first = || Ok(flat(COLOURS[0]));
        let last = || Ok(flat(COLOURS[1]));
        for (n, pictures) in [
            (1, [lost(), first(), last()]),
            (2, [first(), lost(), last()]),
            (3, [first(), last(), lost()]),
        ] {
            assert_eq!(
                faults(&seen_of(slides, pictures), 2, Route::Composed),
                [format!("vblank {n}: not read: lost")]
            );
        }
    }

    #[test]
    fn a_frame_that_came_the_other_way_is_a_fault() {
        let slides = &whole(SCREEN)[..1];
        let seen = seen_of(slides, [Ok(flat(COLOURS[0]))]);
        assert_eq!(faults(&seen, 1, Route::Composed), Vec::<String>::new());
        assert_eq!(
            faults(&seen, 1, Route::Direct),
            ["vblank 1: Buffer(0) is not Direct"]
        );
    }

    /// Rows `rows` of the screen showing `colour` in columns `columns`,
    /// `around` elsewhere.
    fn framed(
        columns: (usize, usize),
        rows: (usize, usize),
        colour: u32,
        around: u32,
    ) -> Vec<Band> {
        vec![
            band(0, rows.0, &[(0, around)]),
            band(
                rows.0,
                rows.1,
                &[(0, around), (columns.0, colour), (columns.1, around)],
            ),
            band(rows.1, 50, &[(0, around)]),
        ]
    }

    #[test]
    fn a_smaller_slide_needs_its_size_its_place_and_black_around_it() {
        let colour = COLOURS[0];
        let slide = Slide {
            colour,
            size: (60, 30),
        };
        let shown =
            |columns, rows, around| slide.fills(&framed(columns, rows, colour, around), SCREEN);
        assert!(shown((20, 80), (10, 40), 0));
        assert!(!shown((20, 80), (10, 39), 0), "a row short");
        assert!(!shown((21, 81), (10, 40), 0), "a pixel to the right");
        assert!(!shown((20, 80), (9, 39), 0), "a row up");
        assert!(!shown((20, 80), (10, 40), COLOURS[1]), "not black");
    }

    #[test]
    fn a_slide_with_as_many_pixels_but_broken_is_not_whole() {
        let colour = COLOURS[0];
        let slide = Slide {
            colour,
            size: (60, 30),
        };
        // Its last rows slid ten pixels to the right.
        let mut broken = framed((20, 80), (10, 40), colour, 0);
        broken[1].to = 35;
        broken.insert(2, band(35, 40, &[(0, 0), (30, colour), (90, 0)]));
        assert_eq!(
            coverage(&broken, 100).iter().map(|c| c.pixels).min(),
            Some(60 * 30),
            "as many pixels as the slide has"
        );
        assert!(!slide.fills(&broken, SCREEN));
    }

    #[test]
    fn an_odd_margin_may_be_on_either_side() {
        let colour = COLOURS[0];
        let slide = Slide {
            colour,
            size: (59, 29),
        };
        let shown = |columns, rows| slide.fills(&framed(columns, rows, colour, 0), SCREEN);
        assert!(shown((20, 79), (10, 39)));
        assert!(shown((21, 80), (11, 40)));
        assert!(!shown((22, 81), (10, 39)), "two to the right");
    }
}
