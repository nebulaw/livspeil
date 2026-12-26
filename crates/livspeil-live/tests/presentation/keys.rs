// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Keys pressed in a real session, as on the seat: through the keyboard, to
//! the desktop's shortcuts (Super here, not Alt as in a window), to the pixels
//! of the frames the screen shows.

use std::sync::mpsc;
use std::time::{Duration, Instant};

use livspeil_floor::session::{FlipTap, FlippedFrame};

use super::pixels::{Band, Reader};
use super::{Display, chord, host_on, installed, seat_file};

const SUPER: u32 = 125;
const SHIFT: u32 = 42;
const LEFT: u32 = 105;
const F: u32 = 33;
/// The colour of the app's picture.
const RED: u32 = 0xe0_20_20;
const RATE: u32 = 165;

const N: u32 = 49;
const ONE: u32 = 2;

/// What `look` finds in each frame the screen shows, and when, while feh shows
/// a red picture in a window and `keys` are pressed, with `motion` as the
/// `motion.toml`. `None` (said) where that cannot run.
fn watch<T: Send + 'static>(
    keys: Vec<(Duration, u32, bool)>,
    motion: &str,
    look: impl Fn(&[Band], (u32, u32)) -> T + Send + Sync + 'static,
) -> Option<Vec<(Duration, T)>> {
    if !installed("feh") || !installed("Xwayland") {
        super::skip("feh or XWayland is not installed");
        return None;
    }
    let reader = Reader::new()?;
    let dir = tempfile::tempdir().expect("temporary directory");
    let picture = dir.path().join("red.ppm");
    let mut ppm = b"P6\n400 300\n255\n".to_vec();
    ppm.extend([0xe0, 0x20, 0x20].repeat(400 * 300));
    std::fs::write(&picture, ppm).expect("picture");
    std::fs::write(dir.path().join("motion.toml"), motion).expect("motion.toml");
    let (send, frames) = mpsc::channel();
    let tap = FlipTap::new(move |shown: FlippedFrame| {
        let pixels = shown.plane.map_err(|e| e.to_string());
        let pixels = pixels.and_then(|plane| reader.read(plane, shown.size));
        let found = pixels.map(|p| look(&p.bands(), shown.size));
        let _ = send.send((Instant::now(), found));
    });
    let display = Display {
        refresh_mhz: RATE * 1000,
        on_flip: Some(tap),
        keys,
        ..Display::default()
    };
    let home = dir.path().display();
    let command = format!(
        "env HOME={home} XDG_CONFIG_HOME={home} feh --hide-pointer --no-menus {}",
        picture.display()
    );
    let mut settings = seat_file(dir.path(), "");
    settings.files.ui = Some(dir.path().to_owned());
    host_on(display, &command, Vec::new(), settings)?;
    let frames: Vec<(Instant, T)> = frames
        .iter()
        .map(|(at, found)| (at, found.expect("the frame was read")))
        .collect();
    // By the clock: reading the frames slows the screen's.
    let start = frames.first().expect("frames").0;
    Some(frames.into_iter().map(|(at, t)| (at - start, t)).collect())
}

/// The spans of the row in the middle of the screen.
fn middle(bands: &[Band], size: (u32, u32)) -> Vec<(usize, u32)> {
    let row = size.1 as usize / 2;
    let band = bands.iter().find(|b| (b.from..b.to).contains(&row));
    band.map(|b| b.spans.clone()).unwrap_or_default()
}

/// T100 (A114): a filled window that a key cannot move is seen to answer: it
/// goes about 24 px that way and comes back, for long enough to be noticed.
#[test]
#[ignore = "needs a GPU and feh; see the module docs"]
fn t100_a_filled_window_is_seen_to_be_nudged() {
    let mut keys = chord(Duration::from_secs(5), &[SUPER, F]);
    keys.extend(chord(Duration::from_secs(7), &[SUPER, SHIFT, LEFT]));
    let seen = watch(keys, "", |bands, size| {
        let row = middle(bands, size);
        row.iter().find(|s| s.1 == RED).map(|s| s.0)
    });
    let Some(seen) = seen else { return };
    // The nudge is what is seen after its key; before it the window rests.
    let seen = seen.into_iter().filter_map(|(at, left)| Some((at, left?)));
    let (before, after): (Vec<_>, Vec<_>) =
        seen.partition(|(at, _)| *at < Duration::from_millis(5900));
    let rest = before.last().expect("at rest").1;
    let out: Vec<(Duration, usize)> = after
        .into_iter()
        .map(|(at, left)| (at, rest.saturating_sub(left)))
        .collect();
    let px: Vec<usize> = out.iter().map(|(_, by)| *by).collect();
    eprintln!("at rest {rest}; px to the left: {px:?}");
    let most = px.iter().max().expect("it moves");
    assert!((20..=25).contains(most), "about 24 px: {most}");
    let far: Vec<Duration> = out.iter().filter(|f| f.1 >= 8).map(|f| f.0).collect();
    let time = far[far.len() - 1] - far[0];
    assert!(time > Duration::from_millis(80), "long enough: {time:?}");
    assert_eq!(px.last(), Some(&0), "and back");
}

/// T101 (A114): under Reduce Motion a workspace fades away and back again
/// without a flicker: each frame is as dark as the last one or darker, then as
/// bright or brighter; and each is over soon.
#[test]
#[ignore = "needs a GPU and feh; see the module docs"]
fn t101_a_workspace_fades_without_a_flicker() {
    let mut keys = chord(Duration::from_secs(5), &[SUPER, N]);
    keys.extend(chord(Duration::from_secs(7), &[SUPER, ONE]));
    let seen = watch(keys, "reduce_motion = true\n", |bands, size| {
        // How red the middle of the screen is.
        let at = size.0 as usize / 2;
        let row = middle(bands, size);
        row.iter()
            .rfind(|s| s.0 <= at)
            .map_or(0, |s| s.1 >> 16 & 0xff)
    });
    let Some(seen) = seen else { return };
    let part = |from: u64, to: u64| -> Vec<(Duration, u32)> {
        let within = Duration::from_millis(from)..Duration::from_millis(to);
        let part = seen.iter().filter(|(at, _)| within.contains(at));
        part.copied().collect()
    };
    let (out, back) = (part(4300, 6300), part(6300, 9000));
    let reds = |part: &[(Duration, u32)]| part.iter().map(|f| f.1).collect::<Vec<u32>>();
    eprintln!("out {:?}\nback {:?}", reds(&out), reds(&back));
    assert!(reds(&out).is_sorted_by(|a, b| a >= b), "it flickers");
    assert!(reds(&back).is_sorted_by(|a, b| a <= b), "it flickers");
    for (part, from, to) in [(&out, 0xe0, 0), (&back, 0, 0xe0)] {
        assert_eq!(part.last().map(|f| f.1), Some(to));
        let on_the_way: Vec<Duration> = part
            .iter()
            .filter(|f| f.1 != from && f.1 != to)
            .map(|f| f.0)
            .collect();
        assert!(on_the_way.len() > 5, "it fades: {}", on_the_way.len());
        let took = on_the_way[on_the_way.len() - 1] - on_the_way[0];
        assert!(took < Duration::from_millis(400), "{took:?}");
    }
}
