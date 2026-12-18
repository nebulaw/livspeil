// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! What a screen does when the driver refuses, through its messages.

use std::sync::mpsc::Receiver;
use std::time::Duration;

use super::*;
use crate::session::DmabufPlane;
use crate::session::flight::FLIGHT_LIMIT;
use crate::session::refusals::TRIES;

struct Rig {
    screen: VirtualScreen,
    messages: Receiver<FromSession>,
    /// The seat's epoch, as Live read it last.
    epoch: u64,
}

impl Rig {
    fn new() -> Self {
        let (screen, messages) = VirtualScreen::scripted(3);
        Rig {
            screen,
            messages,
            epoch: 0,
        }
    }

    fn present(&mut self, buffer: usize) {
        self.present_with(buffer, PointerIn::Plane);
    }

    fn present_with(&mut self, buffer: usize, pointer: PointerIn) {
        self.present_on(1, buffer, pointer);
    }

    fn present_on(&mut self, screen: u64, buffer: usize, pointer: PointerIn) {
        self.screen.message(ToSession::Present {
            screen,
            epoch: self.epoch,
            buffer,
            damage: None,
            pointer,
        });
    }

    /// Live puts the pointer on the cursor plane, at `x`.
    fn point(&mut self, x: i32) {
        self.screen.message(ToSession::CursorImage {
            pixels: Vec::new(),
            size: CURSOR_PLANE,
            hotspot: (0, 0),
        });
        self.screen.message(ToSession::CursorAt(Some((x, 0))));
    }

    fn scanout(&mut self, id: u64) {
        self.screen.message(ToSession::Scanout {
            screen: 1,
            epoch: self.epoch,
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
    fn said(&mut self) -> Vec<String> {
        let frame = |frame| match frame {
            Frame::Buffer(b) => format!("{b}"),
            Frame::Client(id) => format!("app {id}"),
        };
        let epoch = &mut self.epoch;
        self.messages
            .try_iter()
            .map(|message| match message {
                FromSession::Shown { frame: f, .. } => format!("shown {}", frame(f)),
                FromSession::Free { frame: f, .. } => format!("free {}", frame(f)),
                FromSession::Refused { id, .. } => format!("refused app {id}"),
                FromSession::Stopped(why) => format!("stopped: {why}"),
                FromSession::Paused => "paused".into(),
                FromSession::Resumed { epoch: now } => {
                    *epoch = now;
                    "resumed".into()
                }
                FromSession::CursorDisabled => "cursor aside".into(),
                FromSession::CursorRestored { .. } => "cursor back".into(),
                other => format!("{other:?}"),
            })
            .collect()
    }
}

const SECOND: Duration = Duration::from_secs(1);

const ON_PLANE: PointerSeen = PointerSeen {
    plane: true,
    frame: false,
};
const IN_FRAME: PointerSeen = PointerSeen {
    plane: false,
    frame: true,
};

#[test]
fn a_refused_modeset_then_a_good_one_goes_on() {
    let mut rig = Rig::new();
    rig.refuse(CommitKind::Composed, 1);
    rig.present(0);
    assert_eq!(rig.said(), ["free 0"]);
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
/// `step` each, a vblank ending each; what was said.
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
        rig.screen.vblank();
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
    assert_eq!(said.last().map(String::as_str), Some("shown 0"));
}

#[test]
fn the_newest_frame_waits_out_the_pause_after_a_refusal() {
    let mut rig = Rig::new();
    rig.refuse(CommitKind::Composed, 1);
    rig.present(0);
    rig.present(1);
    rig.present(2);
    assert_eq!(rig.screen.tries(), 1, "none is tried at once");
    assert_eq!(rig.said(), ["free 0", "free 1"]);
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
    for freed in [
        &["paused", "free 0", "free 1"][..],
        &["paused", "free 1"][..],
    ] {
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
fn access_denied_on_a_seat_that_stays_ends_once_after_one_try() {
    let mut rig = Rig::new();
    rig.screen.fault(Fault::DenyAccess { commits: u32::MAX });
    rig.present(0);
    for _ in 0..10 {
        rig.screen.pass(SECOND);
        rig.present(0);
    }
    assert_eq!(rig.screen.tries(), 2, "the first and the try");
    let said = rig.said();
    let stops: Vec<_> = said.iter().filter(|s| s.starts_with("stopped")).collect();
    assert_eq!(
        stops,
        ["stopped: access denied and the seat stayed active: scripted: permission denied"]
    );
}

#[test]
fn a_reset_denied_on_the_seats_return_is_done_again_at_the_try() {
    let mut rig = Rig::new();
    rig.present(0);
    rig.screen.vblank();
    rig.screen.fault(Fault::Pause);
    rig.screen.fault(Fault::DenyResets { resets: 1 });
    rig.screen.fault(Fault::Resume);
    assert_eq!(
        rig.said(),
        ["shown 0", "free 0", "paused"],
        "Live stays paused"
    );
    rig.screen.pass(SECOND);
    assert_eq!(rig.said(), ["resumed"], "the return is done again");
    rig.present(1);
    rig.screen.vblank();
    assert_eq!(rig.said(), ["shown 1"]);
    rig.screen.pass(SECOND * 60);
    assert!(!rig.screen.stopped(), "{:?}", rig.said());
}

#[test]
fn a_reset_denied_again_at_the_try_ends_the_session_once() {
    let mut rig = Rig::new();
    rig.screen.fault(Fault::Pause);
    rig.screen.fault(Fault::DenyResets { resets: 2 });
    rig.screen.fault(Fault::Resume);
    for _ in 0..5 {
        rig.screen.pass(SECOND);
    }
    let said = rig.said();
    let stops: Vec<_> = said.iter().filter(|s| s.starts_with("stopped")).collect();
    assert_eq!(
        stops,
        ["stopped: access denied and the seat stayed active: scripted: reset denied"]
    );
}

#[test]
fn access_denied_for_a_moment_on_a_seat_that_stays_is_tried_again_with_the_mode() {
    let mut rig = Rig::new();
    rig.present(0);
    rig.screen.vblank();
    rig.screen.fault(Fault::DenyAccess { commits: 1 });
    rig.present(1);
    assert_eq!(rig.said(), ["shown 0", "paused", "free 0", "free 1"]);
    rig.present(1);
    assert_eq!(rig.said(), ["free 1"], "nothing goes out during the grace");
    rig.screen.pass(SECOND);
    assert_eq!(
        rig.said(),
        ["resumed"],
        "the try tells Live, which draws whole"
    );
    assert!(sets_the_mode(&rig.screen), "the next frame sets the mode");
    rig.present(1);
    assert_eq!(rig.screen.tries(), 3, "it is tried");
    rig.screen.vblank();
    assert_eq!(rig.said(), ["shown 1"]);
    rig.screen.pass(SECOND * 60);
    assert!(!rig.screen.stopped(), "{:?}", rig.said());
}

#[test]
fn a_denied_pointer_commit_on_an_idle_desktop_gets_a_frame_at_the_try() {
    let mut rig = with_a_pointer();
    rig.screen.fault(Fault::DenyAccess { commits: 1 });
    rig.point(2);
    assert_eq!(
        rig.said(),
        ["paused", "free 0"],
        "Live draws nothing while the seat may be going"
    );
    rig.screen.pass(SECOND);
    assert_eq!(rig.said(), ["resumed"], "Live redraws whole at the try");
    let tries = rig.screen.tries();
    rig.present(1);
    assert_eq!(rig.screen.tries(), tries + 1);
    rig.screen.vblank();
    assert_eq!(rig.said(), ["shown 1"]);
    rig.screen.pass(SECOND * 60);
    assert!(!rig.screen.stopped(), "{:?}", rig.said());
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

/// A frame on the screen with the pointer on the plane.
fn with_a_pointer() -> Rig {
    let mut rig = Rig::new();
    rig.point(1);
    rig.present(0);
    rig.screen.vblank();
    assert_eq!(rig.said(), ["shown 0"]);
    assert_eq!(rig.screen.pointer(), ON_PLANE);
    rig
}

#[test]
fn a_refused_plane_gives_way_to_a_drawn_pointer_in_one_commit_and_comes_back() {
    let mut rig = with_a_pointer();
    rig.refuse(CommitKind::WithCursor, 1);
    rig.point(2);
    assert_eq!(rig.said(), ["cursor aside"]);
    rig.screen.vblank();
    assert_eq!(rig.screen.pointer(), ON_PLANE, "where it was, not gone");

    // A frame drawn before Live heard of it has no pointer: it goes back.
    rig.present(1);
    assert_eq!(rig.said(), ["free 1"]);
    rig.scanout(9);
    assert_eq!(rig.said(), ["free app 9"]);
    rig.screen.vblank();
    assert_eq!(rig.screen.pointer(), ON_PLANE);

    rig.present_with(1, PointerIn::Frame);
    rig.screen.vblank();
    assert_eq!(rig.said(), ["free 0", "shown 1"]);
    assert_eq!(rig.screen.pointer(), IN_FRAME, "one took the other's place");

    rig.screen.pass(SECOND * 2);
    assert_eq!(rig.said(), ["cursor back"]);
    rig.point(3);
    for _ in 0..2 {
        rig.screen.vblank();
        assert_eq!(rig.screen.pointer(), IN_FRAME, "the frame still has it");
    }
    rig.present(0);
    rig.screen.vblank();
    assert_eq!(rig.screen.pointer(), ON_PLANE);
}

#[test]
fn a_frame_refused_with_the_pointer_is_tried_without_the_plane() {
    let mut rig = with_a_pointer();
    rig.refuse(CommitKind::WithCursor, u32::MAX);
    rig.present(1);
    assert_eq!(rig.said(), ["cursor aside", "free 1"]);
    rig.present_with(1, PointerIn::Frame);
    rig.screen.pass(SECOND / 10);
    rig.screen.vblank();
    assert_eq!(rig.said(), ["free 0", "shown 1"]);

    // It never works again: each try costs one refused commit, ever rarer.
    let mut tries = 0;
    for _ in 0..3600 {
        rig.screen.pass(SECOND);
        if rig.said().iter().any(|s| s == "cursor back") {
            tries += 1;
            rig.point(4);
            rig.screen.vblank();
            rig.screen.vblank();
            rig.present(0);
            assert_eq!(rig.said(), ["cursor aside", "free 0"]);
            rig.present_with(0, PointerIn::Frame);
            rig.screen.pass(SECOND);
            rig.screen.vblank();
            rig.present_with(1, PointerIn::Frame);
            rig.screen.vblank();
            rig.said();
        }
        assert_eq!(rig.screen.pointer(), IN_FRAME);
    }
    assert!(!rig.screen.stopped());
    assert!((10..20).contains(&tries), "{tries} tries in an hour");
}

#[test]
fn an_apps_refused_buffer_leaves_the_cursor_plane_alone() {
    let mut rig = with_a_pointer();
    rig.refuse(CommitKind::Client, 1);
    rig.scanout(9);
    assert_eq!(rig.said(), ["refused app 9"]);
    rig.present(1);
    rig.screen.vblank();
    assert_eq!(rig.screen.pointer(), ON_PLANE);
}

#[test]
fn a_console_switch_tries_the_plane_again_at_once() {
    let mut rig = with_a_pointer();
    rig.refuse(CommitKind::WithCursor, 1);
    rig.point(2);
    rig.said();
    rig.screen.fault(Fault::Pause);
    rig.screen.pass(SECOND * 600);
    rig.said();
    rig.screen.fault(Fault::Resume);
    assert_eq!(rig.said(), ["resumed", "cursor back"]);
    rig.screen.pass(SECOND * 600);
    assert_eq!(rig.said(), [""; 0], "told once");
}

#[test]
fn a_frame_of_an_older_epoch_is_dropped_without_an_answer() {
    let mut rig = Rig::new();
    rig.screen.fault(Fault::Pause);
    rig.present(0);
    rig.screen.fault(Fault::Resume);
    // Live has not read of it: what it sends is of the epoch before.
    rig.present(0);
    rig.scanout(9);
    assert_eq!(rig.screen.tries(), 0);
    assert_eq!(rig.said(), ["paused", "resumed"]);

    // Read: the same buffer again, and a late frame of the old epoch behind.
    rig.present(0);
    let now = std::mem::replace(&mut rig.epoch, 0);
    rig.present(0);
    rig.epoch = now;
    rig.screen.vblank();
    assert_eq!(rig.said(), ["shown 0"], "once");
    // Away and back again, quickly, with a frame on the screen.
    for fault in [Fault::Pause, Fault::Resume, Fault::Pause, Fault::Resume] {
        rig.screen.fault(fault);
    }
    rig.present(1);
    assert_eq!(
        rig.said(),
        ["free 0", "paused", "resumed", "paused", "resumed"]
    );
}

#[test]
fn a_frame_of_an_epoch_that_never_was_goes_back() {
    let mut rig = Rig::new();
    rig.present(1);
    rig.epoch = 7;
    rig.present(0);
    rig.scanout(9);
    rig.present(1);
    assert_eq!(rig.said(), ["free 0", "free app 9"], "1 is in a flip");
    assert_eq!(rig.screen.tries(), 1);
    rig.screen.vblank();
    assert_eq!(rig.said(), ["shown 1"]);
}

#[test]
fn a_repeated_resume_is_said_once() {
    let mut rig = Rig::new();
    rig.screen.fault(Fault::Pause);
    rig.screen.fault(Fault::Resume);
    rig.screen.fault(Fault::Resume);
    assert_eq!(rig.said(), ["paused", "resumed"]);
}

#[test]
fn a_present_of_a_buffer_the_floor_still_has_is_answered() {
    let mut rig = Rig::new();
    rig.present(0);
    rig.present(1);
    rig.present(0);
    rig.present(1);
    rig.screen.vblank();
    rig.screen.vblank();
    assert_eq!(rig.said(), ["shown 0", "free 0", "shown 1"], "once each");
    rig.present(1);
    assert_eq!(rig.said(), ["shown 1"], "it is on the screen");
    rig.scanout(9);
    rig.scanout(9);
    rig.screen.vblank();
    rig.scanout(9);
    assert_eq!(rig.said(), ["free 1", "shown app 9", "shown app 9"]);
    rig.present(8);
    assert_eq!(rig.said(), [""; 0], "no such buffer");
}

fn sets_the_mode(rig: &VirtualScreen) -> bool {
    format!("{rig:?}").contains("modeset: true")
}

#[test]
fn a_commit_whose_vblank_never_comes_gives_its_frame_back_and_the_next_sets_the_mode() {
    let mut rig = Rig::new();
    rig.present(0);
    rig.screen.vblank();
    rig.screen.fault(Fault::LoseVblanks { commits: 1 });
    rig.present(1);
    for _ in 0..10 {
        rig.screen.vblank();
    }
    assert_eq!(rig.said(), ["shown 0"], "its vblank never came");
    rig.screen.pass(FLIGHT_LIMIT);
    assert_eq!(rig.said(), ["free 1"], "taken as lost");
    rig.present(1);
    assert_eq!(rig.screen.tries(), 2, "the next one waits out a pause");
    assert!(sets_the_mode(&rig.screen));
    rig.screen.pass(SECOND / 10);
    rig.screen.vblank();
    assert_eq!(rig.said(), ["free 0", "shown 1"]);
    rig.screen.pass(SECOND * 60);
    assert_eq!(rig.said(), [""; 0], "the session goes on");
}

#[test]
fn a_cursor_commit_whose_vblank_never_comes_does_not_hold_back_the_frames() {
    let mut rig = with_a_pointer();
    rig.screen.fault(Fault::LoseVblanks { commits: 1 });
    rig.point(2);
    rig.present(1);
    rig.screen.vblank();
    assert_eq!(rig.said(), [""; 0], "the frame waits behind the cursor");
    rig.screen.pass(FLIGHT_LIMIT);
    rig.screen.pass(SECOND / 10);
    rig.screen.vblank();
    assert_eq!(rig.said(), ["free 0", "shown 1"]);
    rig.point(3);
    assert!(rig.screen.vblank().state, "the pointer moves on");
}

#[test]
fn a_lost_cursor_commit_on_a_still_screen_lets_the_pointer_move_on() {
    let mut rig = with_a_pointer();
    rig.screen.fault(Fault::LoseVblanks { commits: 1 });
    rig.point(2);
    assert!(!rig.screen.vblank().state, "its vblank never came");
    rig.screen.pass(FLIGHT_LIMIT);
    rig.point(3);
    rig.screen.pass(SECOND / 10);
    assert!(rig.screen.vblank().state, "the pointer moves on");
    assert_eq!(rig.said(), [""; 0], "no frame was asked for");
}

#[test]
fn a_vblank_late_but_in_time_is_not_lost() {
    let mut rig = Rig::new();
    rig.present(0);
    rig.screen.pass(FLIGHT_LIMIT - Duration::from_millis(1));
    rig.screen.vblank();
    rig.screen.pass(SECOND * 60);
    assert_eq!(rig.said(), ["shown 0"]);
    assert_eq!(rig.screen.tries(), 1);
}

#[test]
fn a_screen_that_never_ends_a_commit_ends_the_session_once() {
    let mut rig = Rig::new();
    rig.screen.fault(Fault::LoseVblanks { commits: u32::MAX });
    let said = keep_presenting(&mut rig, 3000, SECOND / 60);
    assert_eq!(rig.screen.tries(), 7, "{said:?}");
    let stops: Vec<_> = said.iter().filter(|s| s.starts_with("stopped")).collect();
    assert_eq!(
        stops,
        [
            "stopped: the screen refused or never showed 7 frames in a row, the last one with no vblank within 1s"
        ]
    );
}

/// Long enough for a look at the connectors to be due and made: at once for
/// the first event of a burst, when it settles for the others.
const A_LOOK: Duration = crate::session::monitor::SETTLE;

/// Buffer 0 on the screen, then the monitor gone and the screen dark.
fn unplugged() -> Rig {
    let mut rig = Rig::new();
    rig.present(0);
    rig.screen.vblank();
    assert_eq!(rig.said(), ["shown 0"]);
    rig.screen.fault(Fault::Unplug);
    rig.screen.pass(A_LOOK);
    rig
}

#[test]
fn without_its_monitor_the_screen_commits_nothing_and_the_session_goes_on() {
    let mut rig = unplugged();
    let tries = rig.screen.tries();
    rig.present(1);
    rig.present(2);
    rig.point(3);
    for _ in 0..600 {
        rig.screen.pass(SECOND / 60);
        rig.screen.vblank();
    }
    assert_eq!(rig.screen.tries(), tries, "nothing is committed");
    assert_eq!(rig.said(), ["free 1"], "the newest frame waits");
    assert!(!rig.screen.stopped());
}

#[test]
fn a_monitor_switched_on_again_gets_the_last_picture_with_no_frame_of_lives() {
    let mut rig = unplugged();
    rig.screen.pass(SECOND * 10);
    rig.screen.fault(Fault::Plug { size: (1, 1) });
    rig.screen.pass(A_LOOK);
    assert_eq!(rig.screen.tries(), 2, "the mode is set at once");
    assert!(!sets_the_mode(&rig.screen), "with the frame shown before");
    assert_eq!(rig.screen.vblank().flipped, Some(Frame::Buffer(0)));
    assert_eq!(rig.said(), [""; 0], "Live hears nothing of it");
    rig.present(1);
    rig.screen.vblank();
    assert_eq!(rig.said(), ["free 0", "shown 1"]);
}

#[test]
fn a_frame_drawn_while_dark_is_the_one_shown_when_the_monitor_is_back() {
    let mut rig = unplugged();
    rig.present(1);
    rig.screen.fault(Fault::Plug { size: (1, 1) });
    rig.screen.pass(A_LOOK);
    rig.screen.vblank();
    assert_eq!(rig.said(), ["free 0", "shown 1"]);
}

#[test]
fn a_monitor_gone_during_a_flip_lets_it_end_and_shows_it_when_back() {
    let mut rig = Rig::new();
    rig.present(0);
    rig.screen.fault(Fault::Unplug);
    rig.screen.pass(A_LOOK);
    rig.screen.vblank();
    assert_eq!(rig.said(), ["shown 0"]);
    rig.screen.fault(Fault::Plug { size: (1, 1) });
    rig.screen.pass(A_LOOK);
    assert_eq!(rig.screen.vblank().flipped, Some(Frame::Buffer(0)));
}

#[test]
fn a_flip_lost_without_a_monitor_does_not_count_against_the_screen() {
    let mut rig = Rig::new();
    rig.screen.fault(Fault::LoseVblanks { commits: 1 });
    rig.present(0);
    rig.screen.fault(Fault::Unplug);
    rig.screen.pass(A_LOOK);
    rig.screen.pass(FLIGHT_LIMIT);
    assert_eq!(rig.said(), ["free 0"]);
    rig.refuse(CommitKind::Any, 6);
    rig.screen.fault(Fault::Plug { size: (1, 1) });
    rig.screen.pass(A_LOOK);
    let said = keep_presenting(&mut rig, 600, SECOND / 60);
    assert!(
        !rig.screen.stopped(),
        "six refusals are not seven: {said:?}"
    );
}

#[test]
fn a_monitor_unplugged_during_a_console_switch_is_seen_on_return() {
    let mut rig = Rig::new();
    rig.present(0);
    rig.screen.vblank();
    rig.screen.fault(Fault::Pause);
    rig.screen.fault(Fault::Unplug);
    rig.screen.pass(SECOND);
    rig.screen.fault(Fault::Resume);
    assert_eq!(rig.said(), ["shown 0", "free 0", "paused", "resumed"]);
    rig.screen.pass(A_LOOK);
    let tries = rig.screen.tries();
    rig.present(1);
    assert_eq!(rig.screen.tries(), tries, "dark: the frame waits");
    rig.screen.fault(Fault::Plug { size: (1, 1) });
    rig.screen.pass(A_LOOK);
    rig.screen.vblank();
    assert_eq!(rig.said(), ["shown 1"]);
}

#[test]
fn a_storm_of_plugs_sets_the_mode_a_bounded_number_of_times() {
    let mut rig = unplugged();
    let tries = rig.screen.tries();
    for turn in 0..1000u32 {
        let fault = if turn % 2 == 0 {
            Fault::Plug { size: (1, 1) }
        } else {
            Fault::Unplug
        };
        rig.screen.fault(fault);
        rig.screen.pass(Duration::from_millis(1));
        rig.screen.vblank();
    }
    let modesets = rig.screen.tries() - tries;
    assert!(modesets <= 4, "{modesets} commits in a second of events");
    rig.screen.fault(Fault::Plug { size: (1, 1) });
    rig.screen.pass(SECOND);
    rig.screen.vblank();
    rig.present(1);
    rig.screen.vblank();
    assert!(rig.said().ends_with(&["shown 1".into()]), "it settles lit");
}

#[test]
fn another_monitor_after_an_unplug_gets_a_screen_of_its_own_that_shows() {
    let mut rig = unplugged();
    let tries = rig.screen.tries();
    rig.screen.fault(Fault::Plug { size: (2, 2) });
    rig.screen.pass(A_LOOK);
    assert_eq!(rig.screen.serial(), Some(2), "lent as the seat lends it");
    assert_eq!(rig.screen.take_remade(), Some((2, 2)));
    assert_eq!(rig.screen.take_remade(), None, "once");
    rig.present(1);
    assert_eq!(
        rig.screen.tries(),
        tries,
        "a frame of the old screen is dropped"
    );
    rig.present_on(2, 0, PointerIn::Plane);
    assert_eq!(rig.screen.tries(), tries + 1, "the new one is lit");
    rig.screen.vblank();
    assert!(rig.said().contains(&"shown 0".to_owned()));
    rig.screen.fault(Fault::Plug { size: (2, 2) });
    rig.screen.pass(SECOND);
    assert_eq!(rig.screen.take_remade(), None, "it is the monitor's now");
}

#[test]
fn a_refusal_pause_running_when_the_monitor_goes_ends_with_the_dark() {
    let mut rig = Rig::new();
    rig.present(0);
    rig.screen.vblank();
    rig.refuse(CommitKind::Any, 1);
    rig.present(1);
    rig.said();
    rig.screen.fault(Fault::Unplug);
    rig.screen.pass(Duration::from_millis(1));
    rig.screen.fault(Fault::Plug { size: (1, 1) });
    rig.screen.pass(SECOND);
    rig.screen.pass(SECOND);
    rig.screen.vblank();
    let tries = rig.screen.tries();
    rig.present(1);
    rig.screen.pass(SECOND * 10);
    rig.screen.vblank();
    assert!(
        rig.screen.tries() > tries,
        "nothing was committed after the monitor came back"
    );
    assert!(rig.said().contains(&"shown 1".to_owned()));
}

#[test]
fn a_screen_that_cannot_be_made_during_a_refusal_pause_leaves_the_old_one_to_its_monitor() {
    let mut rig = Rig::new();
    rig.present(0);
    rig.screen.vblank();
    rig.refuse(CommitKind::Any, 3);
    let ms = Duration::from_millis;
    rig.present(1);
    rig.screen.pass(ms(20));
    rig.present(2);
    rig.screen.pass(ms(200));
    rig.present(1);
    // The third refusal in a row: a pause of half a second, longer than a
    // look.
    rig.screen.fault(Fault::CannotMake { screens: 1 });
    rig.screen.fault(Fault::Plug { size: (2, 2) });
    rig.screen.pass(A_LOOK);
    assert_eq!(rig.screen.take_remade(), None, "it could not be made");
    rig.screen.fault(Fault::Plug { size: (1, 1) });
    rig.screen.pass(ms(1));
    rig.screen.vblank();
    rig.said();
    let tries = rig.screen.tries();
    rig.present(1);
    rig.screen.vblank();
    assert_eq!(rig.screen.tries(), tries + 1, "the first monitor is back");
    assert!(rig.said().contains(&"shown 1".to_owned()));
}

#[test]
fn access_denied_without_a_monitor_waits_for_it_to_try() {
    let mut rig = Rig::new();
    rig.present(0);
    rig.screen.vblank();
    rig.screen.fault(Fault::DenyAccess { commits: 1 });
    rig.present(1);
    rig.screen.fault(Fault::Unplug);
    rig.screen.pass(A_LOOK);
    for _ in 0..30 {
        rig.screen.pass(SECOND);
    }
    assert!(!rig.screen.stopped(), "a monitor off ends nothing");
    assert_eq!(
        rig.said(),
        ["shown 0", "paused", "free 0", "free 1"],
        "Live stays paused, drawing nothing, while the try waits"
    );
    rig.screen.fault(Fault::Plug { size: (1, 1) });
    rig.screen.pass(A_LOOK);
    rig.screen.pass(SECOND);
    assert_eq!(rig.said(), ["resumed"], "the try at the monitor's return");
    let tries = rig.screen.tries();
    assert!(sets_the_mode(&rig.screen), "the try sets the mode");
    rig.present(2);
    rig.screen.vblank();
    assert_eq!(rig.screen.tries(), tries + 1);
    assert_eq!(rig.said(), ["shown 2"]);
    rig.screen.pass(SECOND * 30);
    assert!(!rig.screen.stopped());
}

#[test]
fn a_reset_denied_on_return_while_dark_is_done_again_without_waiting_for_the_monitor() {
    let mut rig = unplugged();
    rig.screen.fault(Fault::Pause);
    rig.screen.fault(Fault::DenyResets { resets: 1 });
    rig.screen.fault(Fault::Resume);
    rig.said();
    rig.screen.pass(SECOND);
    assert_eq!(rig.said(), ["resumed"], "Live is not left paused");
    for _ in 0..30 {
        rig.screen.pass(SECOND);
    }
    assert!(!rig.screen.stopped(), "{:?}", rig.said());
    rig.screen.fault(Fault::Plug { size: (1, 1) });
    rig.screen.pass(A_LOOK);
    rig.screen.pass(SECOND);
    rig.present(1);
    rig.screen.vblank();
    assert!(rig.said().contains(&"shown 1".to_owned()));
    rig.screen.pass(SECOND * 30);
    assert!(!rig.screen.stopped());
}

#[test]
fn a_screen_lent_without_a_monitor_is_dark_until_it_is_back() {
    let mut rig = unplugged();
    let tries = rig.screen.tries();
    rig.screen.lend(2, 3);
    rig.present_on(2, 0, PointerIn::Plane);
    assert_eq!(rig.screen.tries(), tries, "nothing commits while dark");
    rig.screen.fault(Fault::Plug { size: (1, 1) });
    rig.screen.pass(A_LOOK);
    assert_eq!(rig.screen.tries(), tries + 1, "the frame waiting is shown");
}

#[test]
fn a_monitor_seen_before_its_description_is_readable_waits_for_the_burst_to_settle() {
    let mut rig = unplugged();
    rig.screen.fault(Fault::Plug { size: (2, 2) });
    rig.screen.pass(Duration::from_millis(1));
    assert_eq!(rig.screen.take_remade(), None, "not at once");
    rig.screen.fault(Fault::Plug { size: (3, 3) });
    rig.screen.pass(A_LOOK);
    assert_eq!(
        rig.screen.take_remade(),
        Some((3, 3)),
        "its real mode, once settled"
    );
}
