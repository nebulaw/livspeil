// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

mod submit;

use super::*;
use livspeil_floor::session::{Frame, FromSession};
use livspeil_ui_compositor::{
    DropReason, FrameTrace, NodeId, OutputError, OutputPlan, PresentDecision, PresenterInput,
    Terminal, TraceFrameId, WaitReason,
};

use crate::Live;
use crate::nested::server::{PresentedWindow, WindowId};

fn window(id: u64, generation: u64) -> PresentedWindow {
    PresentedWindow {
        window: WindowId(id),
        generation,
        zero_copy: false,
    }
}

fn degraded_state() -> (State, impl Sized) {
    let (floor, receiver) = FloorSender::detached();
    let state = State::new(floor, Size::new(100.0, 100.0), SeatOptions::default(), 7);
    (state, receiver)
}

/// One frame through begin, submit and shown on `state`, in `stack`
/// order; true when the frame's identity came back.
fn presents(state: &mut State, buffer: usize, stack: &[PresentedWindow], at: u64) -> bool {
    let at = Duration::from_millis(at);
    let trace = state.begin_presentation(stack, at).unwrap();
    state
        .submit_presentation(Frame::Buffer(buffer), trace, at)
        .unwrap();
    state
        .pending_presentations
        .take(Frame::Buffer(buffer), None, None, at)
        .ok()
        .flatten()
        .is_some_and(|shown| shown.len() == stack.len())
}

#[test]
fn a_bookkeeping_error_in_submit_degrades_and_later_frames_present() {
    let (mut state, _floor) = degraded_state();
    let stack = [window(2, 1), window(1, 1)];
    // A frame whose trace the books do not know.
    let at = Duration::from_millis(1);
    state.begin_presentation(&stack, at).unwrap();
    state
        .submit_presentation(Frame::Buffer(0), Some(TraceFrameId(99)), at)
        .expect("an unknown trace must not be fatal");
    assert_eq!(state.degraded, 1);
    assert_eq!(state.pending_presentations.pending_len(), 0);
    assert_eq!(state.pending_presentations.trace.open_len(), 0);

    assert!(presents(&mut state, 0, &stack, 2));
    assert_eq!(state.degraded, 1);
}

#[test]
fn a_bookkeeping_error_in_drop_or_shown_degrades_and_pending_identities_are_discarded_once() {
    let (mut state, _floor) = degraded_state();
    let stack = [window(2, 1), window(1, 1)];
    let at = Duration::from_millis(1);
    // A pending frame, then a drop of a frame the books never saw.
    let trace = state.begin_presentation(&stack, at).unwrap();
    state
        .submit_presentation(Frame::Buffer(0), trace, at)
        .unwrap();
    state
        .drop_presentation(Some(TraceFrameId(99)), DropReason::NoBuffer, at)
        .expect("an unknown frame must not be fatal");
    assert_eq!(state.degraded, 1);
    assert_eq!(state.pending_presentations.pending_len(), 0);

    // The books lose a submission's trace: shown fails, then recovers.
    let trace = state.begin_presentation(&stack, at).unwrap();
    state
        .submit_presentation(Frame::Buffer(1), trace, at)
        .unwrap();
    state.pending_presentations.trace = FrameTrace::new();
    let error = state
        .pending_presentations
        .take(Frame::Buffer(1), None, None, at)
        .unwrap_err();
    state.degrade_presentations("test", &error, at).unwrap();
    assert_eq!(state.degraded, 2);
    assert_eq!(state.pending_presentations.pending_len(), 0);
    assert!(presents(&mut state, 1, &stack, 3));
}

fn plan_compose(state: &State, at: Duration) -> OutputPlan {
    state
        .presenter
        .decide(PresenterInput {
            now: at,
            screen_ready: true,
            needs_frame: true,
            buffer_available: true,
            covering: None,
            scanout_allowed: false,
            no_scanout: false,
        })
        .unwrap()
}

#[test]
fn a_degraded_frame_is_still_acknowledged_by_the_screen_event() {
    for lost_books in [false, true] {
        let (mut state, _floor) = degraded_state();
        let stack = [window(2, 1), window(1, 1)];
        let at = Duration::from_millis(1);
        let plan = plan_compose(&state, at);
        assert!(plan.decision.route().is_some());
        // The frame is drawn and reaches the output, whatever the books say.
        let trace = state.begin_presentation(&stack, at).unwrap();
        state
            .submit_presentation(Frame::Buffer(0), trace, at)
            .unwrap();
        state
            .submitted_to("test", Some(plan), Frame::Buffer(0))
            .unwrap();
        if lost_books {
            state.pending_presentations.trace = FrameTrace::new();
        }
        assert!(state.presenter.in_flight().unwrap());

        state
            .apply_screen_event(shown(Frame::Buffer(0)), Duration::from_millis(2))
            .unwrap();
        assert!(
            !state.presenter.in_flight().unwrap(),
            "lost_books={lost_books}"
        );
        let plan = plan_compose(&state, Duration::from_millis(20));
        assert!(plan.decision.route().is_some());
    }
}

#[test]
fn an_unanswerable_in_flight_query_is_not_idle() {
    assert!(idle(Ok(false)));
    assert!(!idle(Ok(true)));
    assert!(!idle(Err(OutputError::Busy)));
    assert!(!idle(Err(OutputError::Poisoned)));
}

#[test]
fn only_a_composing_plan_is_used_for_a_composed_frame() {
    let (state, _floor) = degraded_state();
    let compose = plan_compose(&state, Duration::from_millis(1));
    assert_eq!(composed_plan(compose), Some(compose));
    let scanout = OutputPlan {
        decision: PresentDecision::Scanout {
            surface: NodeId(3),
            variable_refresh: false,
        },
        ..compose
    };
    let wait = OutputPlan {
        decision: PresentDecision::Wait {
            reason: WaitReason::NoWork,
            retry_at: None,
            variable_refresh: false,
        },
        ..compose
    };
    assert_eq!(composed_plan(scanout), None);
    assert_eq!(composed_plan(wait), None);
}

#[test]
fn a_frame_is_booked_and_then_submitted_and_a_missing_plan_degrades_once() {
    let (mut state, _floor) = degraded_state();
    let stack = [window(1, 1)];
    let at = Duration::from_millis(1);
    let plan = plan_compose(&state, at);
    let trace = state.begin_presentation(&stack, at).unwrap();
    state
        .frame_submitted("test", Frame::Buffer(0), trace, Some(plan), at)
        .unwrap();
    assert_eq!(state.pending_presentations.pending_len(), 1);
    assert_eq!(state.presenter.in_flight(), Ok(true));
    assert_eq!(state.degraded, 0);

    // No plan for the route: the controller degrades once (a fresh
    // epoch) and the session goes on.
    state
        .apply_screen_event(shown(Frame::Buffer(0)), at)
        .unwrap();
    let trace = state.begin_presentation(&stack, at).unwrap();
    state
        .frame_submitted("test", Frame::Buffer(0), trace, None, at)
        .unwrap();
    assert_eq!(state.presenter.in_flight(), Ok(false));
    assert_eq!(state.degraded, 1);
}

#[test]
fn keeping_waits_for_idle_and_pause_or_resume_restarts_the_output() {
    let (mut state, _floor) = degraded_state();
    let plan = plan_compose(&state, Duration::from_millis(1));
    state
        .submitted_to("test", Some(plan), Frame::Buffer(0))
        .unwrap();
    // In flight: nothing is kept, nothing degrades.
    state.keep_if_idle(Duration::from_millis(2)).unwrap();
    assert_eq!((state.degraded, state.presenter.in_flight()), (0, Ok(true)));
    // A pause or resume ends the flight and starts a new epoch.
    let epoch = state.presenter.epoch().unwrap();
    state.restart_output("test").unwrap();
    assert_ne!(state.presenter.epoch().unwrap(), epoch);
    assert_eq!(state.presenter.in_flight(), Ok(false));
    // Idle: the refresh rests.
    state.keep_if_idle(Duration::from_millis(3)).unwrap();
    let waiting = plan_compose(&state, Duration::from_millis(4));
    assert!(waiting.decision.route().is_none(), "{waiting:?}");
    assert_eq!(state.degraded, 0);
}

#[test]
fn a_presenter_error_degrades_and_the_next_frame_is_planned() {
    let (mut state, _floor) = degraded_state();
    // No plan to submit under is refused.
    state
        .submitted_to("test", None, Frame::Buffer(0))
        .expect("a presenter error must not be fatal");
    // A plan submitted twice is a bookkeeping error too.
    let plan = plan_compose(&state, Duration::from_millis(1));
    state
        .submitted_to("test", Some(plan), Frame::Buffer(0))
        .unwrap();
    state
        .submitted_to("test", Some(plan), Frame::Buffer(0))
        .expect("a presenter error must not be fatal");
    assert_eq!(state.degraded, 2);
    let plan = plan_compose(&state, Duration::from_millis(1));
    assert!(plan.decision.route().is_some());
    // A stale acknowledgement with nothing in flight is not an error.
    state
        .acknowledge_output(Frame::Buffer(0), Terminal::Shown)
        .unwrap();
    assert_eq!(state.degraded, 2);
}

fn shown(frame: Frame) -> ScreenEvent {
    ScreenEvent::Shown {
        frame,
        time: None,
        sequence: 1,
        refresh_mhz: 60_000,
    }
}

/// A frame is in flight on `frame`, planned and submitted as the host does.
fn in_flight_on(state: &mut State, frame: Frame, at: u64) {
    let plan = plan_compose(state, Duration::from_millis(at));
    state.submitted_to("test", Some(plan), frame).unwrap();
    assert!(state.presenter.in_flight().unwrap());
}

#[test]
fn a_late_answer_about_an_earlier_frame_does_not_acknowledge_the_next() {
    // Direct-scanout frame A is queued in the output; a degrade resets
    // the controller; composed frame B is submitted; then A's Shown, its
    // Refused and its Free arrive late, through the one path a screen
    // answer takes.
    let (mut state, _floor) = degraded_state();
    let at = Duration::from_millis(5);
    in_flight_on(&mut state, Frame::Client(5), 1);
    state
        .presenter_step("test", |p| p.reset().map(|_| ()))
        .unwrap();
    in_flight_on(&mut state, Frame::Buffer(0), 2);

    for late in [
        shown(Frame::Client(5)),
        ScreenEvent::Refused { id: 5 },
        ScreenEvent::Released {
            frame: Frame::Client(5),
        },
    ] {
        state.apply_screen_event(late, at).unwrap();
        assert!(
            state.presenter.in_flight().unwrap(),
            "{late:?} acked B early"
        );
    }
    state
        .apply_screen_event(shown(Frame::Buffer(0)), at)
        .unwrap();
    assert!(!state.presenter.in_flight().unwrap());
    assert_eq!(state.degraded, 0, "a late answer is not an error");
    // A duplicate of the answer that did match changes nothing either.
    state
        .apply_screen_event(shown(Frame::Buffer(0)), at)
        .unwrap();
    assert_eq!(state.degraded, 0);
}

#[test]
fn a_refusal_or_release_ends_the_flight_whatever_the_books_know() {
    for event in [
        ScreenEvent::Refused { id: 9 },
        ScreenEvent::Released {
            frame: Frame::Client(9),
        },
    ] {
        let (mut state, _floor) = degraded_state();
        in_flight_on(&mut state, Frame::Client(9), 1);
        // The books never saw this frame.
        state
            .apply_screen_event(event, Duration::from_millis(2))
            .unwrap();
        assert!(!state.presenter.in_flight().unwrap(), "{event:?}");
        assert_eq!(state.degraded, 0);
    }
}

#[test]
fn messages_without_a_current_screen_do_not_acknowledge_the_output() {
    // Through the real handler: no screen is connected, so a Shown, a
    // Refused and a Free are not for the current screen (a stale screen's
    // answers are filtered the same way).
    let (mut state, _floor) = degraded_state();
    let (sender, _session) = livspeil_floor::session::SessionSender::detached();
    let mut app = App::new();
    let live = app.new_model(Live::new(livspeil_desk::Rect::new(0.0, 0.0, 800.0, 600.0)));
    in_flight_on(&mut state, Frame::Buffer(0), 1);
    let messages = [
        FromSession::Shown {
            screen: 3,
            frame: Frame::Buffer(0),
            sequence: 1,
            time: None,
        },
        FromSession::Refused { screen: 3, id: 0 },
        FromSession::Free {
            screen: 3,
            frame: Frame::Buffer(0),
        },
    ];
    for message in messages {
        state
            .handle(
                message,
                &sender,
                &mut app,
                Duration::from_millis(2),
                (live, None),
            )
            .unwrap();
        assert!(state.presenter.in_flight().unwrap());
    }
    assert_eq!(state.degraded, 0);
}

#[test]
fn seat_refresh_modes_map_without_changing_fullscreen_policy() {
    assert_eq!(refresh_mode(Vrr::Off), RefreshMode::Off);
    assert_eq!(refresh_mode(Vrr::Auto), RefreshMode::Auto);
    assert_eq!(refresh_mode(Vrr::Fullscreen), RefreshMode::Fullscreen);
}

#[test]
fn resume_rearms_only_a_real_hardware_cursor() {
    // Keep this invariant at the host/Floor boundary: software cursors
    // must not send CursorAt messages, while hardware cursors must send
    // one fresh position after the kernel plane was reset.
    assert_eq!(
        State::cursor_state_after_resume(true),
        Some(None),
        "hardware cursor must be sent again after resume"
    );
    assert_eq!(
        State::cursor_state_after_resume(false),
        None,
        "software cursor must remain host-rendered"
    );
}

#[test]
fn retired_hardware_cursor_switches_to_software_rendering() {
    assert_eq!(State::cursor_state_after_disable(), None);
}
