// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

mod cursor;
mod seat;
mod stale_answers;
mod submit;
mod unshown;

use super::*;
use livspeil_floor::session::{Frame, FromSession};
use livspeil_ui_compositor::{NodeId, PresentDecision, PresenterInput};
use livspeil_ui_core::App;

use crate::Live;
use crate::nested::server::{PresentationDiscardReason, PresentedWindow, WindowId};
use crate::session::SessionScreen;
use crate::session_host::presentations::draft;

fn window(id: u64, generation: u64) -> PresentedWindow {
    PresentedWindow {
        window: WindowId(id),
        generation,
        zero_copy: false,
    }
}

/// What the output's thread and the input's will own can go to them (stage 3).
#[test]
fn the_output_and_the_input_can_move_to_threads_of_their_own() {
    fn assert_send<T: Send>() {}
    assert_send::<OutputState>();
    assert_send::<SeatInput>();
}

fn state_alone() -> (State, impl Sized) {
    let (floor, receiver) = FloorSender::detached();
    let state = State::new(
        floor,
        MouseMove::default(),
        Size::new(100.0, 100.0),
        SeatOptions::default(),
        7,
    );
    (state, receiver)
}

fn decide_compose(state: &mut State, at: Duration) -> PresentDecision {
    state.output.presenter.decide(PresenterInput {
        now: at,
        screen_ready: true,
        needs_frame: true,
        buffer_available: true,
        covering: None,
        scanout_allowed: false,
        no_scanout: false,
    })
}

#[test]
fn a_kept_turn_rests_only_when_nothing_is_in_flight() {
    let (mut state, _floor) = state_alone();
    in_flight_on(&mut state, Frame::Buffer(0), 1);
    state.output.presenter.kept(Duration::from_millis(2));
    assert!(state.output.presenter.in_flight());
    // Idle: the refresh rests.
    state.output.presenter.reset();
    state.output.presenter.kept(Duration::from_millis(3));
    let waiting = decide_compose(&mut state, Duration::from_millis(4));
    assert!(waiting.route().is_none(), "{waiting:?}");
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
    let at = Duration::from_millis(at);
    assert!(decide_compose(state, at).route().is_some());
    state
        .output
        .frame_submitted(draft(&[window(1, 1)]), frame, at);
    assert!(state.output.presenter.in_flight());
}

#[test]
fn a_late_answer_about_an_earlier_frame_does_not_acknowledge_the_next() {
    // Direct-scanout frame A is queued in the output; a pause resets
    // the controller; composed frame B is submitted; then A's Shown, its
    // Refused and its Free arrive late, through the one path a screen
    // answer takes.
    let (mut state, _floor) = state_alone();
    let at = Duration::from_millis(5);
    in_flight_on(&mut state, Frame::Client(5), 1);
    state.output.presenter.reset();
    in_flight_on(&mut state, Frame::Buffer(0), 2);

    for late in [
        shown(Frame::Client(5)),
        ScreenEvent::Refused { id: 5 },
        ScreenEvent::Released {
            frame: Frame::Client(5),
            unshown: false,
        },
    ] {
        state.output.apply_screen_event(late, at);
        assert!(state.output.presenter.in_flight(), "{late:?} acked B early");
    }
    state.output.apply_screen_event(shown(Frame::Buffer(0)), at);
    assert!(!state.output.presenter.in_flight());
    // A duplicate of the answer that did match changes nothing either.
    state.output.apply_screen_event(shown(Frame::Buffer(0)), at);
}

#[test]
fn a_refusal_or_release_ends_the_flight() {
    for event in [
        ScreenEvent::Refused { id: 9 },
        ScreenEvent::Released {
            frame: Frame::Client(9),
            unshown: false,
        },
    ] {
        let (mut state, _floor) = state_alone();
        in_flight_on(&mut state, Frame::Client(9), 1);
        state
            .output
            .apply_screen_event(event, Duration::from_millis(2));
        assert!(!state.output.presenter.in_flight(), "{event:?}");
    }
}

#[test]
fn messages_without_a_current_screen_do_not_acknowledge_the_output() {
    // Through the real handler: no screen is connected, so a Shown, a
    // Refused and a Free are not for the current screen (a stale screen's
    // answers are filtered the same way).
    let (mut state, _floor) = state_alone();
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
        assert!(state.output.presenter.in_flight());
    }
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
        SeatInput::cursor_after_resume(true),
        Some(None),
        "hardware cursor must be sent again after resume"
    );
    assert_eq!(
        SeatInput::cursor_after_resume(false),
        None,
        "software cursor must remain host-rendered"
    );
}
