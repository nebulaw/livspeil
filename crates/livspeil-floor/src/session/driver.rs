// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The one loop that does what [`Flips`] says: commits to a screen, tells
//! Live about its frames, and reacts when the driver refuses.
//!
//! The seat's screen (`backend`, real DRM) and the screen with no monitor
//! (`virtual_screen`) are both a [`ScreenDriver`]: each says how a commit is
//! made, and the loop around it is the same, so what a test sees on the one
//! is what the other does. So is the monitor: each driver looks at its
//! connectors, and the loop does what the look means
//! ([`Monitor`](super::monitor::Monitor)).

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use super::monitor::{Change, Look, Output, Settled};
use super::recovery::{Due, Reaction, Recovery};
use super::seat_epoch::Admission;
use super::seat_loss::ErrorClass;
use super::{DamageRect, Flips, Frame, FromSession, Held, PointerIn, Step};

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
    /// What only the driver needs to show on a monitor a look found.
    type Found;

    /// Reset what the driver holds when the seat comes back, before frames
    /// go out again.
    fn reset(&mut self) -> Result<(), Refusal>;

    /// Look at the connectors; `None` when nothing can look now.
    fn look(&mut self) -> Option<Look<Self::Found>>;

    /// What the driver does before the mode is set again on the monitor the
    /// screen was made for, which came back or whose link failed.
    fn relink(&mut self, _found: &Self::Found) {}

    /// Make the screen anew for `output`, another monitor or mode, and lend
    /// it: Live hears of it as of any new screen. `Err` says why it cannot.
    fn new_output(&mut self, output: &Output, found: Self::Found) -> Result<(), String>;

    /// The current screen: its number and the ledger of its frames, with
    /// what to do when the driver refuses.
    fn parts(&mut self) -> Option<(u64, &mut Flips, &mut Recovery)>;

    /// What to do when the driver refuses, with or without a screen.
    fn recovery(&mut self) -> &mut Recovery;

    /// Whether the seat grants commits now.
    fn seat_active(&self) -> bool;

    /// The cursor plane's size, when there is one.
    fn cursor_size(&self) -> Option<(u32, u32)>;

    /// Whether Live put the pointer on the cursor plane: it has a picture and
    /// a place.
    fn cursor_visible(&self) -> bool;

    /// Forget where the pointer is: the cursor plane shows none until Live
    /// says a place.
    fn forget_cursor_place(&mut self);

    /// Make the commit `step` asks for. The cursor plane goes with it, as
    /// Live set it or off, as `pointer` says.
    fn commit(&mut self, step: &Step, pointer: PointerIn) -> Result<(), Refusal>;

    /// Send `message` to Live.
    fn tell(&mut self, message: FromSession);

    /// Live was told of `step`: what only the driver holds may go.
    fn told(&mut self, _step: &Step) {}

    /// The screen cannot go on: give every frame back, say `why`, stop.
    fn give_up(&mut self, why: String);

    /// The time now.
    fn now(&self) -> Instant {
        Instant::now()
    }

    /// Do what the time brought.
    fn due(&mut self) {
        let (now, seat_active) = (self.now(), self.seat_active());
        match self.recovery().due(now, seat_active) {
            Due::Nothing => {}
            Due::TryAgain => {
                let steps = self.parts().map(|(_, flips, _)| flips.try_again());
                self.steps(steps.unwrap_or_default(), VblankAt::default());
            }
            Due::FlipLost => self.flip_lost(),
            Due::Look(settled) => self.look_again(settled),
            Due::TrySeat { on_return } => {
                tracing::warn!(
                    on_return,
                    "access was denied and the seat stayed active: frames go out once more, the first setting the mode"
                );
                if on_return {
                    self.come_back();
                } else {
                    self.resumed();
                }
            }
            Due::CursorRestored => self.cursor_restored(),
            Due::GiveUp(why) => self.give_up(why),
        }
    }

    /// The vblank of the commit in flight came: it ended. The frame it put on
    /// the screen, if it showed one.
    fn ended(&mut self, vblank: VblankAt) -> Option<Frame> {
        let (_, flips, recovery) = self.parts()?;
        let flipped = flips.flipping();
        let steps = flips.flipped();
        recovery.vblank(flipped.is_some());
        self.steps(steps, vblank);
        flipped
    }

    /// The commit in flight had no vblank in time: it is taken as refused
    /// ([`Recovery::lost`]).
    fn flip_lost(&mut self) {
        let now = self.now();
        let Some((_, flips, recovery)) = self.parts() else {
            return;
        };
        let reaction = recovery.lost(flips, now);
        tracing::warn!(
            "the commit in flight had no vblank in time; its frame goes back and the next one sets the mode"
        );
        let mut queue = VecDeque::new();
        if self.react(reaction, &mut queue) {
            self.steps(queue.into(), VblankAt::default());
        }
    }

    /// Look at the connectors and do what the look means.
    fn look_again(&mut self, settled: Settled) {
        let Some(look) = self.look() else {
            return;
        };
        match self.recovery().monitor.looked(look, settled) {
            Change::Nothing => {}
            Change::Gone => {
                tracing::warn!("the monitor is gone: the screen is dark until it is back");
                self.go_dark();
            }
            Change::Back(found) => {
                tracing::info!("the monitor is back: the mode is set again");
                self.relink(&found);
                let steps = self.parts().map(|(_, flips, _)| flips.lit());
                self.steps(steps.unwrap_or_default(), VblankAt::default());
            }
            Change::New(output, found) => {
                tracing::info!(
                    connector = output.connector,
                    size = ?output.size,
                    refresh_mhz = output.refresh_mhz,
                    "another monitor or mode: the screen is made anew"
                );
                // The old screen goes dark; the monitor is driven before the
                // new screen is lent, so the lend finds it lit
                // ([`Recovery::screen_lent`]), on every driver.
                self.go_dark();
                let previous = self.recovery().monitor.drives(output.clone());
                if let Err(why) = self.new_output(&output, found) {
                    tracing::warn!(why, "the screen cannot show on it and stays dark");
                    self.recovery().monitor.not_driven(previous);
                }
            }
        }
    }

    /// The screen shows on no monitor: nothing is committed until it is back.
    fn go_dark(&mut self) {
        if let Some((_, flips, recovery)) = self.parts() {
            flips.go_dark();
            recovery.monitor_gone();
        }
    }

    /// Live may put the pointer on the cursor plane again. The plane goes on
    /// with the first frame that leaves the pointer to it, where Live says
    /// from now on: the place from before is old, and Live says none while an
    /// app has the pointer locked.
    fn cursor_restored(&mut self) {
        if let Some(size) = self.cursor_size() {
            self.forget_cursor_place();
            tracing::info!("the cursor plane is tried again");
            self.tell(FromSession::CursorRestored { size });
        }
    }

    /// The pointer cannot be on the cursor plane for now.
    fn cursor_aside(&mut self, why: &str) {
        let now = self.now();
        if self.recovery().cursor.refused(now) {
            tracing::warn!(why, "the cursor plane is put aside; Live draws the pointer");
            self.tell(FromSession::CursorDisabled);
        }
    }

    /// The seat came back: what the driver holds is reset, then frames go
    /// out again. A reset with access denied means the seat went again before
    /// its pause was heard of: its pause is awaited, and Live, told nothing,
    /// stays paused; if the pause never comes, the grace's try comes back
    /// here.
    fn come_back(&mut self) {
        match self.reset() {
            Ok(()) => {
                self.recovery().returned();
                self.resumed();
            }
            Err(refusal) if refusal.class == ErrorClass::Permission => {
                tracing::warn!(
                    why = refusal.why,
                    "the reset on the seat's return was denied; waiting for its pause"
                );
                let now = self.now();
                let freed = match self.parts() {
                    Some((_, flips, recovery)) => {
                        recovery.access_denied_on_return(&refusal.why, Some(flips), now)
                    }
                    None => self
                        .recovery()
                        .access_denied_on_return(&refusal.why, None, now),
                };
                self.steps(freed, VblankAt::default());
            }
            Err(refusal) => self.give_up(format!("surface reset: {}", refusal.why)),
        }
    }

    /// Access was denied: the seat may be going. Live pauses as for a console
    /// switch, so it draws nothing while the seat's pause or the grace's try
    /// is awaited; the try says `Resumed` ([`Self::resumed`]).
    fn seat_suspected(&mut self) {
        tracing::warn!("the seat may be going; Live pauses until its pause or the try");
        self.tell(FromSession::Paused);
    }

    /// The seat came back and commits work again: Live may present.
    fn resumed(&mut self) {
        if let Some((_, flips, _)) = self.parts() {
            flips.resume();
        }
        let epoch = self.recovery().seat.epoch;
        self.tell(FromSession::Resumed { epoch });
        let now = self.now();
        self.recovery().monitor.seat_back(now);
        if self.recovery().cursor.seat_back(now) {
            self.cursor_restored();
        }
    }

    /// Whether `frame`, sent for screen `screen` in seat epoch `epoch`, is for
    /// the screen as it is now. One for an older screen or epoch is dropped
    /// without an answer: Live got its buffer back with the new screen or the
    /// pause.
    fn admits(&mut self, screen: u64, epoch: u64, frame: Frame) -> bool {
        let Some((serial, flips, recovery)) = self.parts() else {
            return false;
        };
        let admission = recovery.seat.admission(epoch);
        if serial == screen && admission == Admission::Current {
            return true;
        }
        tracing::debug!(screen, epoch, ?frame, ?admission, "a frame is dropped");
        let held_by_live = match frame {
            Frame::Buffer(buffer) => flips.held(buffer) == Some(Held::Live),
            Frame::Client(id) => !flips.uses_client(id),
        };
        if serial == screen && admission == Admission::Unknown && held_by_live {
            self.tell(FromSession::Free { screen, frame });
        }
        false
    }

    /// Live presents `buffer`, of this screen and epoch ([`Self::admits`]).
    fn present(&mut self, buffer: usize, damage: Option<Vec<DamageRect>>, pointer: PointerIn) {
        let Some((_, flips, recovery)) = self.parts() else {
            return;
        };
        // Drawn before Live heard that the plane is aside: shown, it would
        // have no pointer. It goes back, and the next one has it.
        let no_pointer = pointer == PointerIn::Plane && !recovery.cursor.usable();
        let steps = if no_pointer && flips.held(buffer) == Some(Held::Live) {
            vec![Step::Free(buffer)]
        } else {
            match flips.present_with_damage(buffer, damage, pointer) {
                Ok(steps) => steps,
                Err(e) => {
                    tracing::warn!("Live presented buffer {}, which is none", e.0);
                    return;
                }
            }
        };
        self.steps(steps, VblankAt::default());
    }

    /// Live presents client buffer `id`, which can be shown as it is.
    fn present_client(&mut self, id: u64) {
        let Some((_, flips, recovery)) = self.parts() else {
            return;
        };
        let steps = if recovery.cursor.usable() || flips.uses_client(id) {
            flips.present_client(id)
        } else {
            // As in `present`: an app's buffer has no pointer in it.
            vec![Step::FreeClient(id)]
        };
        self.steps(steps, VblankAt::default());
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
        let has_plane = self.cursor_size().is_some();
        let Some((_, flips, recovery)) = self.parts() else {
            return false;
        };
        if *step == Step::State && !(has_plane && recovery.cursor.usable()) {
            // Nothing to commit the state with: it rides the next flip, and
            // the commit is not in flight.
            queue.extend(flips.state_failed());
            return true;
        }
        let pointer = flips.pointer_with(step);
        let with_cursor = pointer == PointerIn::Plane && self.cursor_visible();
        let refused = self.commit(step, pointer).err();
        let now = self.now();
        let Some((_, flips, recovery)) = self.parts() else {
            return false;
        };
        let Some(refusal) = refused else {
            recovery.accepted(now);
            return true;
        };
        tracing::warn!(?step, why = refusal.why, "the screen refused a commit");
        let reaction = recovery.refused(step, with_cursor, &refusal, flips, now);
        self.react(reaction, queue)
    }

    /// Carry out what a refused or lost commit leads to; what follows goes
    /// into `queue`. False when the screen stopped.
    fn react(&mut self, reaction: Reaction, queue: &mut VecDeque<Step>) -> bool {
        match reaction {
            Reaction::SeatLost(freed) => {
                self.seat_suspected();
                queue.retain(|s| !s.is_commit());
                queue.extend(freed);
                true
            }
            Reaction::GoOn {
                steps,
                cursor_aside,
            } => {
                if cursor_aside {
                    tracing::warn!("the cursor plane is put aside; Live draws the pointer");
                    self.tell(FromSession::CursorDisabled);
                }
                queue.extend(steps);
                true
            }
            Reaction::GiveUp(last, why) => {
                self.steps(last, VblankAt::default());
                self.give_up(why);
                false
            }
        }
    }
}
