// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Whether an answer about an earlier frame can end the flight of a newer
//! one on the same target, across a pause and a new screen: the host's state
//! and its screen against the Floor's own flip rules ([`Flips`]).

use std::collections::VecDeque;

use livspeil_floor::session::{Flips, SessionSender, Step};
use livspeil_ui_core::Model;

use super::*;

/// The Floor's side of one screen, and the host's behind its queue.
struct Seat {
    state: State,
    app: App,
    live: Model<Live>,
    sender: SessionSender,
    flips: Flips,
    serial: u64,
    /// What the Floor sent and the host has not read yet.
    queue: VecDeque<FromSession>,
    now: u64,
    /// The other ends, so that sends succeed.
    _ends: Box<dyn std::any::Any>,
}

impl Seat {
    fn new() -> Self {
        let (floor, floor_end) = FloorSender::detached();
        let (sender, session_end) = SessionSender::detached();
        let mut app = App::new();
        let live = app.new_model(Live::new(livspeil_desk::Rect::new(0.0, 0.0, 800.0, 600.0)));
        let mut state = State::new(
            floor,
            MouseMove::default(),
            Size::new(100.0, 100.0),
            SeatOptions::default(),
            7,
        );
        state.screen = Some(SessionScreen::without_a_gpu(1, 3));
        Seat {
            state,
            app,
            live,
            sender,
            flips: Flips::new(3),
            serial: 1,
            queue: VecDeque::new(),
            now: 0,
            _ends: Box::new((floor_end, session_end)),
        }
    }

    fn tick(&mut self) -> Duration {
        self.now += 1;
        Duration::from_millis(self.now)
    }

    /// The host puts a frame in flight, as it draws or scans out.
    fn host_submits(&mut self, client: Option<u64>) -> Frame {
        let at = self.tick();
        let decision = decide_compose(&mut self.state, at);
        assert!(decision.route().is_some(), "{decision:?}");
        let frame = match client {
            Some(id) => Frame::Client(id),
            None => Frame::Buffer(
                self.state
                    .screen
                    .as_mut()
                    .and_then(SessionScreen::lease_for_a_frame)
                    .expect("a free buffer"),
            ),
        };
        self.state.submitted_to("test", decision, frame);
        assert!(self.in_flight());
        frame
    }

    /// The host's message for `frame` reaches the Floor.
    fn floor_presents(&mut self, frame: Frame) {
        let steps = match frame {
            Frame::Buffer(buffer) => self.flips.present(buffer).expect("Live holds it"),
            Frame::Client(id) => self.flips.present_client(id),
        };
        self.floor_says(steps);
    }

    fn vblank(&mut self) {
        let steps = self.flips.flipped();
        self.floor_says(steps);
    }

    fn floor_pauses(&mut self) {
        let steps = self.flips.pause();
        self.floor_says(steps);
        self.queue.push_back(FromSession::Paused);
    }

    fn floor_resumes(&mut self) {
        self.flips.resume();
        self.queue.push_back(FromSession::Resumed);
    }

    fn floor_says(&mut self, steps: Vec<Step>) {
        let screen = self.serial;
        self.queue
            .extend(steps.into_iter().filter_map(|step| match step {
                Step::Shown(buffer) => Some(shown_on(screen, Frame::Buffer(buffer))),
                Step::ShownClient(id) => Some(shown_on(screen, Frame::Client(id))),
                Step::Free(buffer) => Some(FromSession::Free {
                    screen,
                    frame: Frame::Buffer(buffer),
                }),
                Step::FreeClient(id) => Some(FromSession::Free {
                    screen,
                    frame: Frame::Client(id),
                }),
                Step::Refused(id) => Some(FromSession::Refused { screen, id }),
                Step::Flip { .. } | Step::FlipClient { .. } | Step::State => None,
            }));
    }

    /// The host reads everything waiting, as a turn of its loop does.
    fn host_reads(&mut self) {
        while let Some(message) = self.queue.pop_front() {
            let now = self.tick();
            self.state
                .handle(message, &self.sender, &mut self.app, now, (self.live, None))
                .expect("no message here ends the session");
        }
    }

    /// A newer screen, once its buffers are imported.
    fn connect_screen(&mut self, serial: u64) {
        self.serial = serial;
        self.flips = Flips::new(3);
        let now = self.tick();
        self.state
            .take_screen(SessionScreen::without_a_gpu(serial, 3), now);
    }

    fn in_flight(&self) -> bool {
        self.state.presenter.in_flight()
    }
}

fn shown_on(screen: u64, frame: Frame) -> FromSession {
    FromSession::Shown {
        screen,
        frame,
        sequence: 1,
        time: None,
    }
}

#[test]
fn a_pause_and_a_resume_each_end_the_flight_and_its_books() {
    for message in [FromSession::Paused, FromSession::Resumed] {
        let mut seat = Seat::new();
        let frame = seat.host_submits(None);
        let at = seat.tick();
        let trace = seat.state.begin_presentation(&[window(1, 1)], at);
        seat.state.submit_presentation(frame, trace, at);
        let case = format!("{message:?}");
        seat.queue.push_back(message);
        seat.host_reads();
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
                seat.floor_presents(old);
            }
            if flipped {
                seat.vblank();
            }
            seat.floor_pauses();
            seat.floor_resumes();
            seat.host_reads();

            let new = seat.host_submits(client);
            assert_eq!(new, old, "{case}: the same target again");
            seat.host_reads();
            assert!(seat.in_flight(), "{case}: an old answer ended it");
            seat.floor_presents(new);
            seat.vblank();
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
        seat.floor_presents(old);
        seat.vblank();
        let late: Vec<_> = std::mem::take(&mut seat.queue).into();
        seat.connect_screen(2);

        let new = seat.host_submits(client);
        assert_eq!(new, old, "the same target on the new screen");
        seat.queue.extend(late);
        seat.queue.push_back(FromSession::Free {
            screen: 1,
            frame: old,
        });
        seat.queue
            .push_back(FromSession::Refused { screen: 1, id: 5 });
        seat.host_reads();
        assert!(seat.in_flight(), "an old screen's answer ended {new:?}");
        seat.floor_presents(new);
        seat.vblank();
        seat.host_reads();
        assert!(!seat.in_flight());
    }
}

/// A known gap, pinned as it is: the Floor does not know that a frame was
/// sent before the host read of a pause. If the seat goes and comes back
/// while the host is busy, the Floor flips such a frame, and that vblank ends
/// the next flight on the same target. The seat's epoch in `Resumed`,
/// `Present` and `Scanout` closes it (board A64): the Floor drops the old
/// frame.
#[test]
fn a_frame_the_floor_took_after_its_resume_still_ends_a_newer_flight() {
    for client in [None, Some(5)] {
        let mut seat = Seat::new();
        let old = seat.host_submits(client);
        seat.floor_pauses();
        seat.floor_resumes();
        seat.floor_presents(old);
        seat.host_reads();

        let new = seat.host_submits(client);
        assert_eq!(new, old, "the same target again");
        seat.vblank();
        seat.host_reads();
        assert!(!seat.in_flight(), "the gap is closed for {new:?}");
    }
}
