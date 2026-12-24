// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The host's state and its screen against the Floor's own rules, message by
//! message and with no GPU: the screen is the one the headless session runs
//! on ([`VirtualScreen`]).

use std::sync::mpsc::Receiver;

use livspeil_floor::session::{PointerInput, SessionSender, ToSession, VirtualScreen};
use livspeil_ui_core::Model;

use super::*;

/// The size of the screen's buffers, and of an app's that covers it.
const SIZE: (u32, u32) = (1, 1);

/// The Floor's side of one screen, and the host's.
pub(super) struct Seat {
    pub(super) state: State,
    pub(super) app: App,
    pub(super) floor: VirtualScreen,
    live: Model<Live>,
    sender: SessionSender,
    /// What the Floor sent and the host has not read yet.
    pub(super) to_host: Receiver<FromSession>,
    /// What the host sent and the Floor has not read yet.
    to_floor: Box<dyn Fn() -> Option<ToSession>>,
    pub(super) now: u64,
    /// The other ends, so that sends succeed.
    _ends: Box<dyn std::any::Any>,
}

impl Seat {
    pub(super) fn new() -> Self {
        let (floor, floor_end) = FloorSender::detached();
        let (sender, sent) = SessionSender::detached();
        let mut app = App::new();
        let live = app.new_model(Live::new(livspeil_desk::Rect::new(0.0, 0.0, 800.0, 600.0)));
        let state = State::new(
            floor,
            MouseMove::default(),
            Size::new(100.0, 100.0),
            SeatOptions::default(),
            7,
        );
        let (screen, to_host) = VirtualScreen::scripted(3);
        let mut seat = Seat {
            state,
            app,
            floor: screen,
            live,
            sender,
            to_host,
            to_floor: Box::new(move || sent.try_recv().ok()),
            now: 0,
            _ends: Box::new(floor_end),
        };
        seat.host_connects(1);
        seat.host_takes(FromSession::CursorRestored { size: (64, 64) });
        seat
    }

    /// The pointer moved by `dx`: the host tells the Floor, when the cursor
    /// plane shows it.
    pub(super) fn pointer_moves(&mut self, dx: f64) {
        let time = self.tick();
        self.host_takes(FromSession::Pointer(PointerInput::Motion {
            dx,
            dy: 0.0,
            unaccelerated: (dx, 0.0),
            time,
        }));
        let (grab, scale) = (self.app.pointer_grab(), self.state.scale);
        self.state.input.move_cursor(grab, scale, &self.sender);
    }

    /// Whether the desktop draws no pointer, as the cursor plane has it.
    pub(super) fn pointer_left_to_the_plane(&self) -> bool {
        self.live.read(&self.app).hardware_pointer()
    }

    fn host_connects(&mut self, serial: u64) {
        let sender = self.sender.clone();
        let screen = SessionScreen::without_a_gpu(serial, 3, move |message| {
            sender.send(message);
        });
        self.tick();
        self.state.take_screen(screen);
    }

    pub(super) fn tick(&mut self) -> Duration {
        self.now += 1;
        Duration::from_millis(self.now)
    }

    /// The host puts a frame in flight, as it draws or scans out; its message
    /// waits for the Floor.
    pub(super) fn host_submits(&mut self, client: Option<u64>) -> Frame {
        let at = self.tick();
        let decision = decide_compose(&mut self.state, at);
        assert!(decision.route().is_some(), "{decision:?}");
        let pointer = pointer_in(self.state.input.cursor);
        let screen = self.state.output.screen.as_mut().expect("a screen");
        let frame = match client {
            Some(id) => {
                let plane = livspeil_floor::session::DmabufPlane {
                    fd: std::fs::File::open("/dev/null").expect("a file").into(),
                    format: 0,
                    modifier: 0,
                    offset: 0,
                    stride: 0,
                };
                assert!(screen.scanout(id, plane, SIZE));
                Frame::Client(id)
            }
            None => {
                let buffer = screen.submit_a_frame(pointer).expect("a free buffer");
                if let Some(drawn) = self.state.output.drawn_at.get_mut(buffer) {
                    *drawn = Some(self.state.output.frames);
                }
                Frame::Buffer(buffer)
            }
        };
        self.state
            .output
            .frame_submitted(draft(&[window(1, 1)]), frame, at);
        assert!(self.in_flight());
        frame
    }

    /// The Floor reads everything the host sent.
    pub(super) fn floor_reads(&mut self) {
        while let Some(message) = (self.to_floor)() {
            self.floor.message(message);
        }
    }

    /// The host reads one message.
    pub(super) fn host_takes(&mut self, message: FromSession) {
        let now = self.tick();
        self.state
            .handle(message, &self.sender, &mut self.app, now, (self.live, None))
            .expect("no message here ends the session");
    }

    /// The host reads everything waiting, as a turn of its loop does.
    pub(super) fn host_reads(&mut self) {
        while let Ok(message) = self.to_host.try_recv() {
            self.host_takes(message);
        }
    }

    /// A newer screen, once its buffers are imported.
    pub(super) fn connect_screen(&mut self, serial: u64) {
        self.floor.lend(serial, 3);
        self.host_connects(serial);
    }

    pub(super) fn in_flight(&self) -> bool {
        self.state.output.presenter.in_flight()
    }
}
