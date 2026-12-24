// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! A frame that left the output without being shown is drawn again.

use livspeil_floor::session::{CommitKind, Fault};
use livspeil_ui_compositor::WaitReason;

use super::seat::Seat;
use super::*;

/// Nothing new to draw: only an unshown frame can ask for one.
fn at_rest(seat: &mut Seat) {
    let _ = seat.app.draw_frame(0.0);
    assert!(!seat.app.needs_frame());
}

fn refuse(commit: CommitKind, commits: u32) -> Fault {
    Fault::Refuse { commit, commits }
}

#[test]
fn a_frame_released_unshown_is_drawn_again_after_one_refresh() {
    let mut seat = Seat::new();
    seat.floor.fault(refuse(CommitKind::Composed, 1));
    let Frame::Buffer(buffer) = seat.host_submits(None) else {
        panic!("a composed frame");
    };
    at_rest(&mut seat);
    seat.floor_reads();
    seat.host_reads();
    assert!(!seat.in_flight());
    assert!(seat.app.needs_frame(), "nothing else would draw it");
    assert_eq!(
        seat.state.output.drawn_at[buffer], None,
        "its age is forgotten"
    );

    let now = seat.tick();
    let resting = decide_compose(&mut seat.state, now);
    assert!(
        matches!(
            resting,
            PresentDecision::Wait {
                reason: WaitReason::Rest,
                ..
            }
        ),
        "{resting:?}"
    );
    let next = decide_compose(&mut seat.state, now + Duration::from_millis(17));
    assert!(next.route().is_some(), "{next:?}");
}

#[test]
fn access_denied_pauses_the_drawing_until_the_try() {
    let mut seat = Seat::new();
    // Access denied, and no pause ever comes: the Floor pauses Live until
    // the try, so the frames it gives back are not drawn again meanwhile.
    seat.floor.fault(Fault::DenyAccess { commits: 1 });
    let mut drawn = 0;
    for step in 0..5_000 {
        let now = Duration::from_millis(step);
        seat.now = step;
        if seat.app.needs_frame() || step == 0 {
            let decision = decide_compose(&mut seat.state, now);
            if decision.route().is_some() {
                at_rest(&mut seat);
                seat.host_submits(None);
                drawn += 1;
            }
        }
        seat.floor_reads();
        seat.host_reads();
    }
    assert_eq!(drawn, 1, "nothing is drawn while the seat may be going");
    seat.floor.pass(Duration::from_secs(1));
    seat.host_reads();
    let now = seat.tick();
    let decision = decide_compose(&mut seat.state, now);
    assert!(
        decision.route().is_some(),
        "the try resumes it: {decision:?}"
    );
}

#[test]
fn an_unshown_answer_after_the_watchdog_still_draws_again() {
    // The Floor keeps a frame through its pause after a refusal, longer than
    // the host waits, then the driver refuses that one too.
    let mut seat = Seat::new();
    seat.floor.fault(refuse(CommitKind::Composed, 2));
    seat.host_submits(None);
    seat.floor_reads();
    seat.host_reads();
    seat.now += 20;
    seat.host_submits(None);
    seat.floor_reads();
    at_rest(&mut seat);
    seat.now += 2_000;
    let now = seat.tick();
    decide_compose(&mut seat.state, now);
    assert!(!seat.in_flight(), "the watchdog gave it up");
    seat.floor.pass(Duration::from_secs(1));
    seat.host_reads();
    assert!(seat.app.needs_frame(), "it never reached the screen");
}

/// N230 (A64): an app's buffer given to the screen as it is, whose answer comes
/// late and says that it was never shown: Live composes a frame.
#[test]
fn n230_an_apps_buffer_that_comes_back_unshown_and_late_is_composed() {
    let mut seat = Seat::new();
    let frame = seat.host_submits(Some(5));
    at_rest(&mut seat);
    seat.now += 2_000;
    let now = seat.tick();
    decide_compose(&mut seat.state, now);
    assert!(!seat.in_flight(), "nothing waits for it");
    let screen = 1;
    seat.host_takes(FromSession::Free { screen, frame });
    assert!(seat.app.needs_frame() && seat.state.output.compose_next);
    // The ordinary end of a frame that was shown draws nothing.
    let mut seat = Seat::new();
    let frame = seat.host_submits(Some(5));
    at_rest(&mut seat);
    let now = seat.tick();
    seat.state.output.apply_screen_event(shown(frame), now);
    seat.host_takes(FromSession::Free { screen, frame });
    assert!(!seat.app.needs_frame());
}

#[test]
fn an_unshown_frame_is_not_drawn_again_when_a_newer_one_is_on_its_way() {
    let mut seat = Seat::new();
    let first = seat.host_submits(None);
    seat.now += 2_000;
    seat.host_submits(None);
    at_rest(&mut seat);
    seat.host_takes(FromSession::Free {
        screen: 1,
        frame: first,
    });
    assert!(seat.in_flight(), "the newer one is untouched");
    assert!(!seat.app.needs_frame());
}

#[test]
fn an_apps_buffer_that_did_not_reach_the_screen_is_composed_until_a_frame_shows() {
    // Access denied pauses Live instead (`access_denied_pauses_the_drawing_until_the_try`).
    for fault in [refuse(CommitKind::Client, 1)] {
        let mut seat = Seat::new();
        seat.host_submits(Some(9));
        at_rest(&mut seat);
        seat.floor.fault(fault);
        seat.floor_reads();
        let answers: Vec<_> = seat.to_host.try_iter().collect();
        let about_it = answers.iter().filter(|m| {
            matches!(
                m,
                FromSession::Refused { id: 9, .. }
                    | FromSession::Free {
                        frame: Frame::Client(9),
                        ..
                    }
            )
        });
        assert_eq!(about_it.count(), 1, "{fault:?}: released once");
        for message in answers {
            seat.host_takes(message);
        }
        assert!(seat.state.output.compose_next, "{fault:?}");
        assert!(seat.app.needs_frame(), "{fault:?}");
        let now = seat.tick();
        seat.state
            .output
            .apply_screen_event(shown(Frame::Buffer(0)), now);
        assert!(!seat.state.output.compose_next, "{fault:?}");
    }
}
