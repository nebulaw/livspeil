// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Whether an answer about an earlier frame can end the flight of a newer
//! one on the same target, across a pause and a new screen.

use livspeil_floor::session::Fault;

use super::seat::Seat;
use super::*;

#[test]
fn a_pause_and_a_resume_each_end_the_flight_and_its_books() {
    for message in [FromSession::Paused, FromSession::Resumed { epoch: 2 }] {
        let mut seat = Seat::new();
        let frame = seat.host_submits(None);
        let at = seat.tick();
        let trace = seat.state.begin_presentation(&[window(1, 1)], at);
        seat.state.submit_presentation(frame, trace, at);
        let case = format!("{message:?}");
        seat.host_takes(message);
        assert!(!seat.in_flight(), "{case}");
        assert_eq!(seat.state.pending_presentations.pending_len(), 0, "{case}");
    }
}

#[test]
fn answers_from_before_a_pause_do_not_end_a_newer_flight() {
    for client in [None, Some(5)] {
        // The frame is flipping, or only waits for the GPU, when the seat
        // goes; or its vblank came just before.
        for (presented, flipped) in [(true, false), (false, false), (true, true)] {
            let case = format!("client {client:?}, presented {presented}, flipped {flipped}");
            let mut seat = Seat::new();
            let old = seat.host_submits(client);
            if presented {
                seat.floor_reads();
            }
            if flipped {
                seat.floor.vblank();
            }
            seat.floor.fault(Fault::Pause);
            seat.floor.fault(Fault::Resume);
            seat.host_reads();

            let new = seat.host_submits(client);
            assert_eq!(new, old, "{case}: the same target again");
            seat.host_reads();
            assert!(seat.in_flight(), "{case}: an old answer ended it");
            seat.floor_reads();
            seat.floor.vblank();
            seat.host_reads();
            assert!(!seat.in_flight(), "{case}: its own answer ends it");
        }
    }
}

#[test]
fn answers_from_an_old_screen_do_not_end_a_newer_flight() {
    for client in [None, Some(5)] {
        let mut seat = Seat::new();
        let old = seat.host_submits(client);
        seat.floor_reads();
        seat.floor.vblank();
        let late: Vec<_> = seat.to_host.try_iter().collect();
        seat.connect_screen(2);

        let new = seat.host_submits(client);
        assert_eq!(new, old, "the same target on the new screen");
        let free = FromSession::Free {
            screen: 1,
            frame: old,
        };
        let refused = FromSession::Refused { screen: 1, id: 5 };
        for message in late.into_iter().chain([free, refused]) {
            seat.host_takes(message);
        }
        assert!(seat.in_flight(), "an old screen's answer ended {new:?}");
        seat.floor_reads();
        seat.floor.vblank();
        seat.host_reads();
        assert!(!seat.in_flight());
    }
}

/// The host sends a frame before it reads of a pause and of the resume after
/// it. The Floor drops it by its epoch, so it cannot end the next flight on
/// the same target; whether the Floor reads it before the host goes on or
/// after.
#[test]
fn a_frame_sent_before_a_pause_does_not_end_a_newer_flight() {
    for client in [None, Some(5)] {
        for (late, switches) in [(false, 1), (true, 1), (true, 3)] {
            let case = format!("client {client:?}, late {late}, switches {switches}");
            let mut seat = Seat::new();
            let old = seat.host_submits(client);
            for _ in 0..switches {
                seat.floor.fault(Fault::Pause);
                seat.floor.fault(Fault::Resume);
            }
            if !late {
                seat.floor_reads();
            }
            seat.host_reads();

            let new = seat.host_submits(client);
            assert_eq!(new, old, "{case}: the same target again");
            // The old one is still on its way, ahead of the new one.
            seat.floor_reads();
            seat.host_reads();
            assert!(seat.in_flight(), "{case}: an old answer ended it");
            assert_eq!(seat.floor.tries(), 1, "{case}: only the new one");
            seat.floor.vblank();
            seat.host_reads();
            assert!(!seat.in_flight(), "{case}: its own answer ends it");
        }
    }
}
