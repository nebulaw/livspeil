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
    let state = State::new(floor, Size::new(100.0, 100.0), SeatOptions::default(), 7);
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

/// Put a frame of `stack` through the sequence at `at`, under `plan`.
fn submit(
    state: &mut State,
    stack: &[PresentedWindow],
    at: u64,
    plan: OutputPlan,
    put: Result<Option<Frame>, GpuFailure>,
) -> Result<bool, GpuFailure> {
    state.submit_frame(
        Outgoing {
            visible: stack,
            begun: ms(at),
            context: "test",
            plan: Some(plan),
        },
        || ms(at),
        |_| put,
    )
}

fn render_failure() -> GpuFailure {
    GpuFailure::Frame(RenderError::Draw("out of memory".into()))
}

/// Nothing awaits the screen, the books are empty, and no error was absorbed.
fn assert_nothing_in_flight(state: &State) {
    assert_eq!(state.presenter.in_flight(), Ok(false));
    assert_eq!(state.pending_presentations.pending_len(), 0);
    assert_eq!(state.pending_presentations.trace.open_len(), 0);
    assert_eq!(state.degraded, 0);
}

#[test]
fn no_buffer_leaves_nothing_in_flight_and_the_next_frame_is_planned() {
    let (mut state, floor) = state_and_floor();
    let plan = plan_compose(&state, ms(1));
    assert_eq!(
        submit(&mut state, &[window(1, 4)], 1, plan, Ok(None)),
        Ok(false)
    );
    assert_nothing_in_flight(&state);
    let dropped = PresentationDiscardReason::Dropped;
    assert_eq!(told(&floor), (vec![], vec![(4, dropped)]));
    assert!(plan_compose(&state, ms(1)).decision.route().is_some());
}

#[test]
fn a_render_failure_is_returned_and_leaves_nothing_in_flight() {
    let (mut state, floor) = state_and_floor();
    let plan = plan_compose(&state, ms(1));
    let failed = submit(&mut state, &[window(1, 4)], 1, plan, Err(render_failure()));
    assert_eq!(failed, Err(render_failure()));
    assert_nothing_in_flight(&state);
    let dropped = PresentationDiscardReason::Dropped;
    assert_eq!(told(&floor), (vec![], vec![(4, dropped)]));
}

#[test]
fn a_transfer_the_screen_did_not_take_composes_in_the_same_turn() {
    let (mut state, floor) = state_and_floor();
    let stack = [window(3, 8)];
    let covered = PresenterInput {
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
    };
    let direct = state.presenter.decide(covered).unwrap();
    assert!(matches!(direct.decision, PresentDecision::Scanout { .. }));
    // The screen does not take the app's buffer.
    assert_eq!(submit(&mut state, &stack, 1, direct, Ok(None)), Ok(false));
    assert_nothing_in_flight(&state);

    // The same turn composes the same content.
    let compose = state
        .presenter
        .decide(PresenterInput {
            scanout_allowed: false,
            ..covered
        })
        .ok()
        .and_then(composed_plan)
        .expect("composition is allowed at once");
    let put = Ok(Some(Frame::Buffer(0)));
    assert_eq!(submit(&mut state, &stack, 1, compose, put), Ok(true));
    assert_eq!(state.presenter.in_flight(), Ok(true));
    assert_eq!(state.pending_presentations.pending_len(), 1);
    assert_eq!(state.degraded, 0);

    // Known gap, pinned as it is ("A64 plan", finding c): the generation
    // was reported discarded by the transfer, then is presented.
    state.apply_screen_event(shown(Frame::Buffer(0)), ms(2));
    let dropped = PresentationDiscardReason::Dropped;
    assert_eq!(told(&floor), (vec![8], vec![(8, dropped)]));
}

#[test]
fn a_late_shown_after_the_watchdog_reports_its_windows_and_keeps_the_new_flight() {
    let (mut state, floor) = state_and_floor();
    let first = plan_compose(&state, ms(1));
    let put = Ok(Some(Frame::Buffer(0)));
    submit(&mut state, &[window(1, 4)], 1, first, put).unwrap();

    // No answer for longer than a frame may take: the output goes on.
    let second = plan_compose(&state, ms(2_000));
    assert!(second.decision.route().is_some());
    let put = Ok(Some(Frame::Buffer(1)));
    submit(&mut state, &[window(1, 5)], 2_000, second, put).unwrap();

    // The first frame was shown after all.
    state.apply_screen_event(shown(Frame::Buffer(0)), ms(2_001));
    assert_eq!(told(&floor), (vec![4], vec![]));
    assert_eq!(state.presenter.in_flight(), Ok(true));
    state.apply_screen_event(shown(Frame::Buffer(1)), ms(2_010));
    assert_eq!(told(&floor), (vec![5], vec![]));
    assert_nothing_in_flight(&state);
}

#[test]
fn a_dead_floor_does_not_hide_a_render_failure() {
    let (mut state, floor) = state_and_floor();
    drop(floor);
    let plan = plan_compose(&state, ms(1));
    let failed = submit(&mut state, &[window(1, 4)], 1, plan, Err(render_failure()));
    assert_eq!(failed, Err(render_failure()));
    assert_nothing_in_flight(&state);
}
