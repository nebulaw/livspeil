// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The pointer is seen once, whatever the cursor plane does.

use livspeil_floor::session::{CommitKind, Fault, PointerIn};

use super::seat::Seat;
use super::*;

/// One turn of the host's loop and one refresh of the screen.
fn turn(seat: &mut Seat) {
    seat.now += 17;
    let now = seat.tick();
    if seat.app.needs_frame() && decide_compose(&mut seat.state, now).route().is_some() {
        let _ = seat.app.draw_frame(0.0);
        seat.host_submits(None);
    }
    seat.floor_reads();
    seat.floor.pass(Duration::from_millis(17));
    seat.floor.vblank();
    seat.host_reads();
}

#[test]
fn the_pointer_moves_to_the_frame_and_back_and_is_seen_once_at_every_refresh() {
    let mut seat = Seat::new();
    seat.pointer_moves(1.0);
    turn(&mut seat);
    assert!(seat.floor.pointer().plane);
    let mut drawn = 0;
    for step in 0..2_000 {
        // The plane fails twice, while the pointer moves.
        if step == 100 || step == 1_000 {
            seat.floor.fault(Fault::Refuse {
                commit: CommitKind::WithCursor,
                commits: 1,
            });
        }
        seat.pointer_moves(if step % 2 == 0 { 1.0 } else { -1.0 });
        turn(&mut seat);
        let seen = seat.floor.pointer();
        assert!(seen.plane != seen.frame, "step {step}: {seen:?}");
        assert_eq!(
            seat.pointer_left_to_the_plane(),
            pointer_in(seat.state.input.cursor) == PointerIn::Plane
        );
        drawn += usize::from(seen.frame);
    }
    assert!(!seat.floor.stopped());
    // Two seconds, then four, at 17 ms a refresh.
    assert!((350..370).contains(&drawn), "drawn at {drawn} refreshes");
}

/// A game has the pointer locked as the plane comes back: the host counts it
/// as hidden and sends no place, so the Floor must not show the old one.
#[test]
fn a_locked_pointer_stays_hidden_when_the_plane_comes_back() {
    let mut seat = Seat::new();
    seat.pointer_moves(1.0);
    turn(&mut seat);
    assert!(seat.floor.pointer().plane);
    seat.floor.fault(Fault::Refuse {
        commit: CommitKind::WithCursor,
        commits: 1,
    });
    seat.pointer_moves(1.0);
    turn(&mut seat);
    turn(&mut seat);
    assert_eq!(
        pointer_in(seat.state.input.cursor),
        PointerIn::Frame,
        "aside"
    );
    seat.app.grab_pointer(livspeil_ui_core::PointerGrab::Locked);
    for _ in 0..200 {
        seat.pointer_moves(1.0);
        turn(&mut seat);
    }
    assert_eq!(seat.state.input.cursor, Some(None), "back, and hidden");
    assert!(!seat.floor.pointer().plane, "{:?}", seat.floor.pointer());
}

#[test]
fn a_new_scale_does_not_take_back_a_plane_that_is_aside() {
    let mut seat = Seat::new();
    seat.state.monitor = Some(super::super::super::settings::Monitor {
        size: (100, 100),
        size_mm: None,
        cursor_plane: Some((64, 64)),
    });
    seat.host_takes(FromSession::CursorDisabled);
    let monitor = seat.state.monitor.expect("a monitor");
    assert_eq!(monitor.cursor_plane, None);
    assert_eq!(pointer_in(seat.state.input.cursor), PointerIn::Frame);
    seat.host_takes(FromSession::CursorRestored { size: (64, 64) });
    assert_eq!(pointer_in(seat.state.input.cursor), PointerIn::Plane);
}
