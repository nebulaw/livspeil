// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The whole session on a screen whose driver refuses and whose seat goes
//! (A73, A64): the picture comes back with no input, with one pointer, and a
//! session that must end ends once, with its reason.

use std::time::Duration;

use livspeil_floor::session::{CommitKind, Fault, Frame, PointerInput, Vblank};
use livspeil_live::session_host::SessionEnd;

use super::{Display, RUN_FOR, images, installed, seat_file, session_on, skip};

const SECOND: Duration = Duration::from_secs(1);

/// Nothing but the desktop.
const NO_APP: &str = "sleep 60";

fn refuse(commit: CommitKind, commits: u32) -> Fault {
    Fault::Refuse { commit, commits }
}

/// The pointer comes onto the screen two seconds after the start.
fn a_pointer() -> Vec<(Duration, PointerInput)> {
    let at = PointerInput::Absolute {
        x: 0.5,
        y: 0.5,
        time: 2 * SECOND,
    };
    vec![(2 * SECOND, at)]
}

/// Run `command` with `faults`, apps' buffers going to the screen as they are.
fn run(
    command: &str,
    faults: Vec<(Duration, Fault)>,
    input: Vec<(Duration, PointerInput)>,
) -> Option<(Result<(), SessionEnd>, Vec<Vblank>)> {
    let dir = tempfile::tempdir().expect("temporary directory");
    let settings = seat_file(dir.path(), "scanout = \"on\"\n");
    let display = Display {
        faults,
        ..Display::default()
    };
    session_on(display, command, input, settings)
}

fn went_on(ended: &Result<(), SessionEnd>) {
    let time = matches!(ended, Err(SessionEnd::Screen(why)) if why.contains("ran its time"));
    assert!(time, "{ended:?}");
}

/// The vblanks from `from` to `to` after the start, of a session that ran
/// its time (its timer is a little slower than 60 Hz).
fn between(vblanks: &[Vblank], from: Duration, to: Duration) -> &[Vblank] {
    let at = |t: Duration| {
        let index = vblanks.len() as u128 * t.as_millis() / RUN_FOR.as_millis();
        usize::try_from(index).map_or(vblanks.len(), |i| i.min(vblanks.len()))
    };
    &vblanks[at(from)..at(to)]
}

/// T85: the desktop at rest, with no input after the pointer came. Away and
/// back, with the first two commits after it refused; away and back twice,
/// quickly; then access denied just before the seat goes.
#[test]
#[ignore = "a probe: needs a GPU"]
fn t85_the_desktop_comes_back_after_refusals_with_no_input() {
    let half = SECOND / 2;
    let faults = vec![
        (4 * SECOND, Fault::Pause),
        (4 * SECOND + half / 2, refuse(CommitKind::Any, 2)),
        (4 * SECOND + half, Fault::Resume),
        (7 * SECOND, Fault::Pause),
        (7 * SECOND + SECOND / 100, Fault::Resume),
        (7 * SECOND + SECOND / 50, Fault::Pause),
        (7 * SECOND + SECOND / 30, Fault::Resume),
        (10 * SECOND, Fault::Pause),
        (10 * SECOND + half / 2, Fault::DenyAccess { commits: 1 }),
        (10 * SECOND + half, Fault::Resume),
        (10 * SECOND + half + SECOND / 10, Fault::Pause),
        (11 * SECOND, Fault::Resume),
    ];
    let Some((ended, vblanks)) = run(NO_APP, faults, a_pointer()) else {
        return;
    };
    went_on(&ended);
    for (from, what) in [
        (4 * SECOND + half, "after two refusals"),
        (7 * SECOND, "after two quick switches"),
        (11 * SECOND, "after access was denied"),
    ] {
        let after = between(&vblanks, from, from + SECOND);
        let back = after
            .iter()
            .position(|v| matches!(v.flipped, Some(Frame::Buffer(_))));
        eprintln!("{what}: the picture is back after {back:?} refreshes");
        assert!(back.is_some(), "{what}: the screen stays blank");
        let end = between(&vblanks, from + SECOND, from + 2 * SECOND);
        assert!(
            end.iter().all(|v| v.pointer.plane != v.pointer.frame),
            "{what}: not one pointer"
        );
    }
}

/// T86: a driver that refuses for ever ends the session once, with what it
/// refused, after about four seconds.
#[test]
#[ignore = "a probe: needs a GPU"]
fn t86_a_driver_that_refuses_for_ever_ends_the_session_with_its_reason() {
    let faults = vec![
        (4 * SECOND, refuse(CommitKind::Any, u32::MAX)),
        (4 * SECOND, Fault::Pause),
        (4 * SECOND + SECOND / 10, Fault::Resume),
    ];
    let Some((ended, vblanks)) = run(NO_APP, faults, a_pointer()) else {
        return;
    };
    eprintln!("{} vblanks, then {ended:?}", vblanks.len());
    let Err(SessionEnd::Screen(why)) = ended else {
        panic!("{ended:?}");
    };
    assert!(why.contains("refused 7 frames in a row"), "{why}");
    assert!((60 * 7..60 * 10).contains(&vblanks.len()));
}

/// T87: feh's buffers go to the screen as they are. One refused right after
/// a console switch, and one in the middle of the slideshow: each is composed
/// instead, and later ones go there directly again.
#[test]
#[ignore = "a probe: needs a GPU, XWayland and feh"]
fn t87_an_apps_refused_buffer_is_composed_and_the_next_goes_direct() {
    if !installed("feh") || !installed("Xwayland") {
        skip("feh or XWayland is not installed");
        return;
    }
    let dir = tempfile::tempdir().expect("temporary directory");
    let home = dir.path().join("home");
    std::fs::create_dir_all(&home).expect("home");
    let list: Vec<String> = images(dir.path(), 12)
        .iter()
        .map(|p| p.display().to_string())
        .collect();
    let command = format!(
        "env HOME={home} XDG_CONFIG_HOME={home} feh --fullscreen --hide-pointer \
         --no-menus --slideshow-delay 0.4 {images}",
        home = home.display(),
        images = list.join(" "),
    );
    let faults = vec![
        (6 * SECOND, Fault::Pause),
        (6 * SECOND + SECOND / 4, refuse(CommitKind::Client, 1)),
        (6 * SECOND + SECOND / 2, Fault::Resume),
        (9 * SECOND, refuse(CommitKind::Client, 1)),
    ];
    let Some((ended, vblanks)) = run(&command, faults, Vec::new()) else {
        return;
    };
    went_on(&ended);
    let shown = |from, to| {
        between(&vblanks, from, to)
            .iter()
            .filter_map(|v| v.flipped)
            .fold((0, 0), |(direct, composed), frame| match frame {
                Frame::Client(_) => (direct + 1, composed),
                Frame::Buffer(_) => (direct, composed + 1),
            })
    };
    for from in [6 * SECOND + SECOND / 2, 9 * SECOND] {
        let (direct, composed) = shown(from, from + 2 * SECOND);
        eprintln!("after {from:?}: {direct} of feh's buffers, {composed} of Live's");
        assert!(composed > 0, "the refused one is composed");
        assert!(direct > 0, "the others are shown as they are");
    }
}
