// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The one loop that does what [`Flips`] says: commits to a screen, tells
//! Live about its frames, and reacts when the driver refuses.
//!
//! The seat's screen (`backend`, real DRM) and the screen with no monitor
//! (`virtual_screen`) are both a [`ScreenDriver`]: each says how a commit is
//! made, and the loop around it is the same, so what a test sees on the one
//! is what the other does.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use super::seat_loss::{ErrorClass, SeatLoss, Verdict};
use super::{Flips, Frame, FromSession, Step};

/// Why the driver refused a commit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Refusal {
    /// What it says about the seat.
    pub(super) class: ErrorClass,
    /// The driver's words, for the log and the reason a session ends on.
    pub(super) why: String,
}

impl Refusal {
    /// A refusal that says nothing about the seat.
    pub(super) fn other(why: impl Into<String>) -> Self {
        Refusal {
            class: ErrorClass::Other,
            why: why.into(),
        }
    }
}

/// The vblank that ended a commit: its number (0 when there was none) and
/// its time on the monotonic clock, when the driver gives it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct VblankAt {
    pub(super) sequence: u32,
    pub(super) time: Option<Duration>,
}

/// What `step` tells Live about a frame of screen `screen`; `None` for a
/// commit.
fn message_of(step: &Step, screen: u64, vblank: VblankAt) -> Option<FromSession> {
    let shown = |frame| FromSession::Shown {
        screen,
        frame,
        sequence: vblank.sequence,
        time: vblank.time,
    };
    let free = |frame| FromSession::Free { screen, frame };
    match step {
        Step::Free(buffer) => Some(free(Frame::Buffer(*buffer))),
        Step::FreeClient(id) => Some(free(Frame::Client(*id))),
        Step::Shown(buffer) => Some(shown(Frame::Buffer(*buffer))),
        Step::ShownClient(id) => Some(shown(Frame::Client(*id))),
        Step::Refused(id) => Some(FromSession::Refused { screen, id: *id }),
        Step::Flip { .. } | Step::FlipClient { .. } | Step::State => None,
    }
}

/// A screen that can be committed to.
pub(super) trait ScreenDriver {
    /// The current screen: its number and the ledger of its frames, with the
    /// suspicion that the seat is being taken away.
    fn parts(&mut self) -> Option<(u64, &mut Flips, &mut SeatLoss)>;

    /// Whether the seat grants commits now.
    fn seat_active(&self) -> bool;

    /// Whether there is a cursor plane to commit a state change with.
    fn has_cursor_plane(&self) -> bool;

    /// Make the commit `step` asks for.
    fn commit(&mut self, step: &Step) -> Result<(), Refusal>;

    /// A commit with the cursor plane was refused; false when the screen
    /// stopped over it.
    fn cursor_refused(&mut self, what: &str) -> bool;

    /// Send `message` to Live.
    fn tell(&mut self, message: FromSession);

    /// Live was told of `step`: what only the driver holds may go.
    fn told(&mut self, _step: &Step) {}

    /// What a suspected seat loss has come to.
    fn seat_check(&mut self) -> Verdict;

    /// The screen cannot go on: give every frame back, say `why`, stop.
    fn give_up(&mut self, why: String);

    /// The time now.
    fn now(&self) -> Instant {
        Instant::now()
    }

    /// Do what time brought about. A seat still active after the grace of a
    /// suspected loss is a real permission fault, and fails closed.
    fn due(&mut self) {
        if self.seat_check() == Verdict::Fail {
            self.give_up("DRM refused access and the seat stayed active".into());
        }
    }

    /// Do `steps` of the current screen, and those they lead to.
    fn steps(&mut self, steps: Vec<Step>, vblank: VblankAt) {
        let mut queue: VecDeque<Step> = steps.into();
        while let Some(step) = queue.pop_front() {
            let Some((screen, _, _)) = self.parts() else {
                return;
            };
            if let Some(message) = message_of(&step, screen, vblank) {
                self.tell(message);
                self.told(&step);
                continue;
            }
            if !self.seat_active() {
                return;
            }
            if !self.try_commit(&step, &mut queue) {
                return;
            }
        }
    }

    /// Commit `step`; what a refusal leads to goes into `queue`. False when
    /// the screen stopped.
    fn try_commit(&mut self, step: &Step, queue: &mut VecDeque<Step>) -> bool {
        if *step == Step::State && !self.has_cursor_plane() {
            // Nothing to commit the state with: it rides the next flip, and
            // the commit is not in flight.
            if let Some((_, flips, _)) = self.parts() {
                queue.extend(flips.state_failed());
            }
            return true;
        }
        let Err(refusal) = self.commit(step) else {
            return true;
        };
        let now = self.now();
        let Some((_, flips, seat_loss)) = self.parts() else {
            return false;
        };
        let modeset = match step {
            Step::Flip { modeset, .. } | Step::FlipClient { modeset, .. } => *modeset,
            _ => false,
        };
        tracing::warn!(?step, why = refusal.why, "the screen refused a commit");
        if let Some(freed) = seat_loss.commit_failed(refusal.class, modeset, now, Some(flips)) {
            queue.retain(|s| !s.is_commit());
            queue.extend(freed);
            return true;
        }
        let next = match step {
            Step::Flip { buffer, .. } => flips.failed(*buffer, modeset),
            Step::FlipClient { id, .. } => flips.failed_client(*id, modeset),
            _ => flips.state_failed(),
        };
        if !self.cursor_refused("a commit with it was refused") {
            return false;
        }
        queue.extend(next);
        true
    }
}
