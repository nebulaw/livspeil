// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The ways a frame's one sequence ([`State::submit_frame`]) can end.

use super::*;
use crate::nested::server::ToFloor;
use crate::session::RenderError;
use crate::session_host::end::GpuFailure;
use livspeil_ui_compositor::{ContentKind, Covering};

/// The Floor's end: its next message. Dropped, the Floor is gone.
type Floor = Box<dyn Fn() -> Option<ToFloor>>;

fn state_and_floor() -> (State, Floor) {
    let (floor, receiver) = FloorSender::detached();
    let state = State::new(
        floor,
        MouseMove::default(),
        Size::new(100.0, 100.0),
        SeatOptions::default(),
        7,
    );
    (state, Box::new(move || receiver.try_recv().ok()))
}

fn ms(at: u64) -> Duration {
    Duration::from_millis(at)
}

/// The generations the Floor was told were presented, then those discarded.
fn told(floor: &Floor) -> (Vec<u64>, Vec<(u64, PresentationDiscardReason)>) {
    let (mut presented, mut discarded) = (Vec::new(), Vec::new());
    while let Some(message) = floor() {
        match message {
            ToFloor::Presented { windows, .. } => {
                presented.extend(windows.iter().map(|w| w.generation));
            }
            ToFloor::PresentationDiscarded { content, reason } => {
                discarded.push((content.generation, reason));
            }
            _ => {}
        }
    }
    (presented, discarded)
}

/// Put a frame of `stack` through the sequence at `at`; one the screen does
/// not take is composed instead for a `direct` one.
fn submit(
    state: &mut State,
    stack: &[PresentedWindow],
    at: u64,
    direct: bool,
    put: Result<Option<Frame>, GpuFailure>,
) -> Result<bool, GpuFailure> {
    state.output.submit_frame(
        Outgoing {
            visible: stack,
            or_composed: direct,
        },
        || ms(at),
        |_| put,
    )
}

fn render_failure() -> GpuFailure {
    GpuFailure::Frame(RenderError::Draw("out of memory".into()))
}

/// Nothing awaits the screen, and every frame has its answer.
fn assert_nothing_in_flight(state: &State) {
    assert!(!state.output.presenter.in_flight());
    assert_eq!(state.output.presenter.unanswered(), 0);
}

#[test]
fn no_buffer_leaves_nothing_in_flight_and_the_next_frame_is_planned() {
    let (mut state, floor) = state_and_floor();
    decide_compose(&mut state, ms(1));
    assert_eq!(
        submit(&mut state, &[window(1, 4)], 1, false, Ok(None)),
        Ok(false)
    );
    assert_nothing_in_flight(&state);
    let dropped = PresentationDiscardReason::Dropped;
    assert_eq!(told(&floor), (vec![], vec![(4, dropped)]));
    assert!(decide_compose(&mut state, ms(1)).route().is_some());
}

#[test]
fn a_render_failure_is_returned_and_leaves_nothing_in_flight() {
    let (mut state, floor) = state_and_floor();
    decide_compose(&mut state, ms(1));
    let failed = submit(&mut state, &[window(1, 4)], 1, false, Err(render_failure()));
    assert_eq!(failed, Err(render_failure()));
    assert_nothing_in_flight(&state);
    let dropped = PresentationDiscardReason::Dropped;
    assert_eq!(told(&floor), (vec![], vec![(4, dropped)]));
}

#[test]
fn a_transfer_the_screen_did_not_take_composes_in_the_same_turn() {
    let (mut state, floor) = state_and_floor();
    let stack = [window(3, 8)];
    let direct = state.output.presenter.decide(PresenterInput {
        now: ms(1),
        screen_ready: true,
        needs_frame: true,
        buffer_available: true,
        covering: Some(Covering {
            surface: NodeId(3),
            content: ContentKind::Game,
            new_frame: true,
        }),
        scanout_allowed: true,
        no_scanout: false,
    });
    assert!(matches!(direct, PresentDecision::Scanout { .. }));
    // The screen does not take the app's buffer.
    assert_eq!(submit(&mut state, &stack, 1, true, Ok(None)), Ok(false));
    assert_nothing_in_flight(&state);

    // The same turn composes the same content, under the same decision.
    let put = Ok(Some(Frame::Buffer(0)));
    assert_eq!(submit(&mut state, &stack, 1, false, put), Ok(true));
    assert!(state.output.presenter.in_flight());
    assert_eq!(state.output.presenter.unanswered(), 1);

    // One frame of it: presented, and never said to be lost (A64, finding c).
    state
        .output
        .apply_screen_event(shown(Frame::Buffer(0)), ms(2));
    assert_eq!(told(&floor), (vec![8], vec![]));
}

#[test]
fn a_late_shown_after_the_watchdog_reports_its_windows_and_keeps_the_new_flight() {
    let (mut state, floor) = state_and_floor();
    decide_compose(&mut state, ms(1));
    let put = Ok(Some(Frame::Buffer(0)));
    submit(&mut state, &[window(1, 4)], 1, false, put).unwrap();

    // No answer for longer than a frame may take: the output goes on.
    let second = decide_compose(&mut state, ms(2_000));
    assert!(second.route().is_some());
    let put = Ok(Some(Frame::Buffer(1)));
    submit(&mut state, &[window(1, 5)], 2_000, false, put).unwrap();

    // The first frame was shown after all.
    state
        .output
        .apply_screen_event(shown(Frame::Buffer(0)), ms(2_001));
    assert_eq!(told(&floor), (vec![4], vec![]));
    assert!(state.output.presenter.in_flight());
    state
        .output
        .apply_screen_event(shown(Frame::Buffer(1)), ms(2_010));
    assert_eq!(told(&floor), (vec![5], vec![]));
    assert_nothing_in_flight(&state);
}

/// N229 (A64): two frames without an answer, the older overdue, as the output
/// starts afresh: the Floor hears of each window's content once, what both
/// carried too, and the answers that come later say nothing to it.
#[test]
fn n229_one_reset_ends_every_flight_and_the_floor_hears_of_each_content_once() {
    let (mut state, floor) = state_and_floor();
    let both = window(2, 7);
    for (buffer, own, at) in [(0, window(1, 4), 1), (1, window(1, 5), 2_000)] {
        assert!(decide_compose(&mut state, ms(at)).route().is_some());
        let put = Ok(Some(Frame::Buffer(buffer)));
        submit(&mut state, &[both, own], at, false, put).unwrap();
    }
    assert_eq!(state.output.presenter.unanswered(), 2);
    state.output.restart();
    assert_nothing_in_flight(&state);
    let reset = PresentationDiscardReason::Reset;
    let told_once = vec![(4, reset), (5, reset), (7, reset)];
    assert_eq!(told(&floor), (vec![], told_once));
    for buffer in [0, 1] {
        state
            .output
            .apply_screen_event(shown(Frame::Buffer(buffer)), ms(2_001));
    }
    assert_eq!(told(&floor), (vec![], vec![]));
}

#[test]
fn a_dead_floor_does_not_hide_a_render_failure() {
    let (mut state, floor) = state_and_floor();
    drop(floor);
    decide_compose(&mut state, ms(1));
    let failed = submit(&mut state, &[window(1, 4)], 1, false, Err(render_failure()));
    assert_eq!(failed, Err(render_failure()));
    assert_nothing_in_flight(&state);
}
