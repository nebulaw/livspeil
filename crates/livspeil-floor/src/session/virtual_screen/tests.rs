// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! What a screen does when the driver refuses, through its messages.

use std::sync::mpsc::Receiver;
use std::time::Duration;

use super::*;
use crate::session::DmabufPlane;
use crate::session::refusals::TRIES;

struct Rig {
    screen: VirtualScreen,
    messages: Receiver<FromSession>,
}

impl Rig {
    fn new() -> Self {
        let (screen, messages) = VirtualScreen::scripted(3);
        Rig { screen, messages }
    }

    fn present(&mut self, buffer: usize) {
        self.screen.message(ToSession::Present {
            screen: 1,
            buffer,
            damage: None,
        });
    }

    fn scanout(&mut self, id: u64) {
        self.screen.message(ToSession::Scanout {
            screen: 1,
            id,
            plane: DmabufPlane {
                fd: std::fs::File::open("/dev/null").expect("a file").into(),
                format: 0,
                modifier: 0,
                offset: 0,
                stride: 0,
            },
            size: (1, 1),
        });
    }

    fn refuse(&mut self, commit: CommitKind, commits: u32) {
        self.screen.fault(Fault::Refuse { commit, commits });
    }

    /// What was said since the last look, in short.
    fn said(&self) -> Vec<String> {
        let frame = |frame| match frame {
            Frame::Buffer(b) => format!("{b}"),
            Frame::Client(id) => format!("app {id}"),
        };
        self.messages
            .try_iter()
            .map(|message| match message {
                FromSession::Shown { frame: f, .. } => format!("shown {}", frame(f)),
                FromSession::Free { frame: f, .. } => format!("free {}", frame(f)),
                FromSession::Refused { id, .. } => format!("refused app {id}"),
                FromSession::Stopped(why) => format!("stopped: {why}"),
                FromSession::Paused => "paused".into(),
                FromSession::Resumed => "resumed".into(),
                FromSession::CursorDisabled => "cursor aside".into(),
                other => format!("{other:?}"),
            })
            .collect()
    }
}

const SECOND: Duration = Duration::from_secs(1);

#[test]
fn a_refused_modeset_then_a_good_one_goes_on() {
    let mut rig = Rig::new();
    rig.refuse(CommitKind::Composed, 1);
    rig.present(0);
    assert_eq!(rig.said(), ["cursor aside", "free 0"]);
    rig.present(0);
    rig.screen.pass(SECOND / 10);
    rig.screen.vblank();
    assert_eq!(rig.said(), ["shown 0"]);
    for _ in 0..10 {
        rig.screen.pass(SECOND);
    }
    assert_eq!(rig.said(), [""; 0], "the session goes on");
}

#[test]
fn a_client_buffer_refused_with_the_mode_does_not_end_the_session() {
    let mut rig = Rig::new();
    rig.refuse(CommitKind::Client, 1);
    rig.scanout(7);
    assert_eq!(rig.said(), ["refused app 7"]);
    rig.present(0);
    rig.screen.vblank();
    assert_eq!(rig.said(), ["shown 0"]);
    for _ in 0..10 {
        rig.screen.pass(SECOND);
    }
    assert_eq!(rig.said(), [""; 0], "the session goes on");
}

/// Present buffer 0 whenever Live has it, as a host does, for `turns` of
/// `step` each; what was said.
fn keep_presenting(rig: &mut Rig, turns: usize, step: Duration) -> Vec<String> {
    let mut all = Vec::new();
    let mut held = true;
    for _ in 0..turns {
        if rig.screen.stopped() {
            break;
        }
        if std::mem::take(&mut held) {
            rig.present(0);
        }
        rig.screen.pass(step);
        let said = rig.said();
        held = said.iter().any(|s| s == "free 0");
        all.extend(said);
    }
    all
}

#[test]
fn a_screen_that_refuses_for_ever_ends_once_and_says_what_was_refused() {
    let mut rig = Rig::new();
    rig.refuse(CommitKind::Any, u32::MAX);
    let said = keep_presenting(&mut rig, 1000, SECOND / 60);
    let freed = said.iter().filter(|s| *s == "free 0").count();
    assert_eq!((rig.screen.tries(), freed), (7, 7), "{said:?}");
    let stops: Vec<_> = said.iter().filter(|s| s.starts_with("stopped")).collect();
    assert_eq!(
        stops,
        [
            "stopped: the screen refused 7 frames in a row, the last one with the mode: scripted: refused"
        ]
    );
    assert!(rig.screen.stopped());
}

#[test]
fn a_monitor_that_wakes_late_gets_its_picture() {
    let mut rig = Rig::new();
    rig.refuse(CommitKind::Any, 6);
    let said = keep_presenting(&mut rig, 300, SECOND / 60);
    assert!(!rig.screen.stopped(), "{said:?}");
    rig.screen.vblank();
    assert_eq!(rig.said(), ["shown 0"]);
}

#[test]
fn the_newest_frame_waits_out_the_pause_after_a_refusal() {
    let mut rig = Rig::new();
    rig.refuse(CommitKind::Composed, 1);
    rig.present(0);
    rig.present(1);
    rig.present(2);
    assert_eq!(rig.screen.tries(), 1, "none is tried at once");
    assert_eq!(rig.said(), ["cursor aside", "free 0", "free 1"]);
    rig.screen.pass(SECOND / 10);
    rig.screen.vblank();
    assert_eq!(rig.said(), ["shown 2"]);
}

#[test]
fn a_refused_page_flip_is_tried_again_with_the_mode_from_the_second_on() {
    let mut rig = Rig::new();
    rig.present(0);
    rig.screen.vblank();
    rig.refuse(CommitKind::Composed, 2);
    for _ in 0..2 {
        rig.present(1);
        rig.screen.pass(SECOND);
    }
    let modeset = |rig: &Rig| format!("{:?}", rig.screen).contains("modeset: true");
    assert!(modeset(&rig), "the third try sets the mode");
    rig.present(1);
    assert!(!modeset(&rig));
    rig.screen.vblank();
    assert!(rig.said().ends_with(&["free 0".into(), "shown 1".into()]));
}

#[test]
fn a_pause_during_a_retry_ends_it_and_the_resume_starts_anew() {
    let mut rig = Rig::new();
    rig.refuse(CommitKind::Any, 4);
    keep_presenting(&mut rig, 100, SECOND / 60);
    rig.present(0);
    rig.said();
    let tries = rig.screen.tries();
    rig.screen.fault(Fault::Pause);
    let said = rig.said();
    assert!(said.ends_with(&["paused".into()]), "{said:?}");
    rig.screen.pass(SECOND * 60);
    assert_eq!(
        rig.screen.tries(),
        tries,
        "nothing is tried without the seat"
    );
    assert_eq!(rig.said(), [""; 0]);
    rig.screen.fault(Fault::Resume);
    rig.refuse(CommitKind::Any, 6);
    let said = keep_presenting(&mut rig, 600, SECOND / 60);
    assert!(!rig.screen.stopped(), "the count began anew: {said:?}");
}

#[test]
fn a_new_screen_starts_with_every_try() {
    let mut rig = Rig::new();
    rig.refuse(CommitKind::Any, u32::MAX);
    for _ in 0..TRIES - 1 {
        rig.present(0);
        rig.screen.pass(SECOND);
    }
    rig.screen.lend(1, 3);
    rig.present(0);
    assert!(!rig.screen.stopped(), "{:?}", rig.said());
}

#[test]
fn access_denied_before_the_pause_is_the_pause_and_not_a_failure() {
    let mut rig = Rig::new();
    rig.present(0);
    rig.screen.vblank();
    assert_eq!(rig.said(), ["shown 0"]);
    // Twice: the second switch comes right after the first one's return.
    for freed in [&["free 0", "free 1"][..], &["free 1"][..]] {
        rig.screen.fault(Fault::DenyAccess { commits: 1 });
        rig.present(1);
        assert_eq!(rig.said(), freed, "every frame goes back");
        rig.screen.pass(SECOND / 1000);
        rig.screen.fault(Fault::Pause);
        rig.screen.fault(Fault::Resume);
        assert_eq!(rig.said(), ["paused", "resumed"]);
    }
    rig.present(1);
    rig.screen.vblank();
    rig.screen.pass(SECOND * 60);
    assert_eq!(rig.said(), ["shown 1"]);
}

#[test]
fn access_denied_on_a_seat_that_stays_ends_once_with_what_was_denied() {
    let mut rig = Rig::new();
    rig.screen.fault(Fault::DenyAccess { commits: u32::MAX });
    rig.present(0);
    for _ in 0..10 {
        rig.screen.pass(SECOND);
        rig.present(0);
    }
    let said = rig.said();
    let stops: Vec<_> = said.iter().filter(|s| s.starts_with("stopped")).collect();
    assert_eq!(
        stops,
        ["stopped: access denied and the seat stayed active: scripted: permission denied"]
    );
}

#[test]
fn an_app_whose_buffers_are_all_refused_cannot_end_the_session() {
    let mut rig = Rig::new();
    rig.refuse(CommitKind::Client, u32::MAX);
    for id in 0..1000 {
        rig.scanout(id);
        assert!(rig.said().ends_with(&[format!("refused app {id}")]));
    }
    rig.present(0);
    rig.screen.vblank();
    assert_eq!(rig.said(), ["shown 0"]);
}

#[test]
fn a_moving_pointer_does_not_keep_alive_a_screen_that_shows_no_frame() {
    let mut rig = Rig::new();
    rig.present(0);
    rig.screen.vblank();
    rig.refuse(CommitKind::Composed, u32::MAX);
    for turn in 0..1000 {
        rig.present(1);
        rig.screen.message(ToSession::CursorAt(Some((turn, 0))));
        rig.screen.vblank();
        rig.screen.pass(SECOND / 60);
    }
    assert!(rig.screen.stopped());
}
