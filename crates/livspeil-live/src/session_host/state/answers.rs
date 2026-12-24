// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! What a screen says became of a frame, and what follows from it for the
//! output.

use std::time::Duration;

use livspeil_floor::session::{Frame, FromSession};
use livspeil_ui_compositor::Terminal;

use super::super::presentations::{target, windows};
use super::OutputState;
use crate::nested::server::{PresentationDiscardReason, ToFloor};

/// What a session message says about a frame of the current screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ScreenEvent {
    /// The screen showed `frame`.
    Shown {
        frame: Frame,
        time: Option<Duration>,
        sequence: u32,
        refresh_mhz: u32,
    },
    /// The screen let go of `frame`: it no longer scans it out, or, when
    /// `unshown`, never did.
    Released { frame: Frame, unshown: bool },
    /// The screen refused the client buffer `id` given to it.
    Refused { id: u64 },
}

fn screen_event_is_current(current_screen: Option<u64>, event_screen: u64) -> bool {
    current_screen == Some(event_screen)
}

impl OutputState {
    /// What `message` says about a frame of the current screen, if anything.
    /// The screen filters it: a message of another screen, a buffer it does
    /// not hold, or a `Shown` it did not expect is no event.
    pub(super) fn screen_event(&mut self, message: &FromSession) -> Option<ScreenEvent> {
        let screen = self.screen.as_mut()?;
        let unshown = screen.gives_back_unshown(message);
        let shown = screen.message(message);
        let refresh_mhz = screen.refresh_mhz();
        let current = Some(screen.serial());
        match message {
            FromSession::Shown { .. } => shown.map(|shown| ScreenEvent::Shown {
                frame: shown.frame,
                time: shown.time,
                sequence: shown.sequence,
                refresh_mhz,
            }),
            FromSession::Free { screen, frame } if screen_event_is_current(current, *screen) => {
                Some(ScreenEvent::Released {
                    frame: *frame,
                    unshown,
                })
            }
            FromSession::Refused { screen, id } if screen_event_is_current(current, *screen) => {
                Some(ScreenEvent::Refused { id: *id })
            }
            _ => None,
        }
    }

    /// The one path from a screen's answer about a frame to the output
    /// controller, and from what that ended to the Floor. True when the frame
    /// never reached the screen and nothing newer is on its way: it must be
    /// drawn again.
    pub(super) fn apply_screen_event(&mut self, event: ScreenEvent, now: Duration) -> bool {
        match event {
            ScreenEvent::Shown {
                frame,
                time,
                sequence,
                refresh_mhz,
            } => {
                self.shown(frame, time, sequence, refresh_mhz);
                self.compose_next = false;
                false
            }
            ScreenEvent::Released { frame, unshown } => {
                // Nothing may be awaited any more (the frame was overdue); the
                // buffer then still says that it was never shown.
                let unshown = self.not_shown(frame, Terminal::Released) || unshown;
                let lost = unshown && !self.presenter.in_flight();
                if lost {
                    self.frame_lost(frame, now);
                }
                lost
            }
            ScreenEvent::Refused { id } => {
                self.not_shown(Frame::Client(id), Terminal::Refused);
                self.compose_next = true;
                self.forget_drawn();
                !self.presenter.in_flight()
            }
        }
    }

    /// `frame` left the output without being shown and nothing newer is on
    /// its way: the next one is drawn whole, so that it cannot be taken for a
    /// picture the screen has already, after one refresh, so that an output
    /// that frees every frame costs one draw a refresh.
    fn frame_lost(&mut self, frame: Frame, now: Duration) {
        match frame {
            Frame::Buffer(buffer) => {
                if let Some(drawn) = self.drawn_at.get_mut(buffer) {
                    *drawn = None;
                }
            }
            Frame::Client(_) => {
                self.forget_drawn();
                self.compose_next = true;
            }
        }
        self.presenter.kept(now);
    }

    /// `frame` left the output without being shown (`how`): true when it was the
    /// frame awaited. A late answer about an earlier frame changes nothing of
    /// the newer one.
    fn not_shown(&mut self, frame: Frame, how: Terminal) -> bool {
        let Some(answered) = self.presenter.answered(target(frame), how) else {
            return false;
        };
        self.identities
            .note(self.session_id, frame, &answered.content, "not shown");
        self.discard_presentations(&answered.content, PresentationDiscardReason::OutputEnded);
        answered.awaited
    }

    /// `frame` was shown: tell the Floor which windows were presented. Nothing
    /// is reported for a frame nobody asks about any more.
    fn shown(&mut self, frame: Frame, time: Option<Duration>, sequence: u32, refresh_mhz: u32) {
        let answered = self.presenter.answered(target(frame), Terminal::Shown);
        let content = answered
            .map(|answered| answered.content)
            .unwrap_or_default();
        self.identities
            .note(self.session_id, frame, &content, "shown");
        let windows = windows(&content);
        if !windows.is_empty() {
            self.floor.send(ToFloor::Presented {
                windows,
                time,
                sequence: u64::from(sequence),
                refresh_mhz,
            });
        }
    }
}
