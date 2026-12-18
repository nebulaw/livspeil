// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! What a screen does after the driver refused a commit, and at each moment
//! it set for itself. Pure: [`ScreenDriver`](super::driver::ScreenDriver)
//! carries it out, on the seat's screen and on the virtual one alike.
//!
//! - Access denied: the seat is being taken away. Every frame goes back and
//!   the seat's pause is awaited ([`SeatLoss`]); without it, frames go out
//!   once more, the first setting the mode, before the session ends.
//! - An app's buffer refused: only that buffer is, and Live draws it. It says
//!   nothing about the screen and is never counted against it.
//! - A frame of the screen's own refused: it goes back, Live draws again, and
//!   that frame is tried after a pause, a bounded number of times
//!   ([`Refusals`]). Only then does the session end.
//! - Refused with the pointer on the cursor plane, the plane may be the
//!   reason: it is put aside for a while ([`CursorPlane`]).
//!
//! - A commit whose vblank never comes ([`Flight`], A74): it is taken as
//!   refused when its time is up, and its frame goes back.
//! - The monitor came or went ([`Monitor`], A74): a look at the connectors
//!   is due.
//!
//! Each of these is one deadline of [`Recovery::timeout`] and
//! [`Recovery::due`].

use std::time::{Duration, Instant};

use super::cursor_plane::CursorPlane;
use super::driver::Refusal;
use super::flight::{FLIGHT_LIMIT, Flight};
use super::monitor::{Monitor, Settled};
use super::refusals::{After, Refusals, TRIES};
use super::seat_epoch::SeatEpoch;
use super::seat_loss::{ErrorClass, Grace, SeatLoss};
use super::{Flips, Step};

/// What a refused commit leads to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Reaction {
    /// The seat is going: the frames go back, and commits still queued
    /// cannot succeed.
    SeatLost(Vec<Step>),
    /// Go on with these steps, without the cursor plane when `cursor_aside`:
    /// Live must be told before them.
    GoOn {
        steps: Vec<Step>,
        cursor_aside: bool,
    },
    /// Do these steps, then end the screen for this reason.
    GiveUp(Vec<Step>, String),
}

/// What the time brought.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Due {
    Nothing,
    /// The pause after a refusal is over.
    TryAgain,
    /// Access was denied and the seat stayed active: frames go out again,
    /// the next one setting the mode, once ([`SeatLoss`]). When the denial
    /// came on the seat's return, the return is done again first.
    TrySeat {
        on_return: bool,
    },
    /// The commit in flight had no vblank in time ([`Recovery::lost`]).
    FlipLost,
    /// Look at the connectors ([`Monitor`]), and whether the changes
    /// settled.
    Look(Settled),
    /// The cursor plane may be used again.
    CursorRestored,
    /// The screen cannot go on, for this reason.
    GiveUp(String),
}

/// See the module.
#[derive(Debug, Default)]
pub(super) struct Recovery {
    pub(super) seat: SeatEpoch,
    seat_loss: SeatLoss,
    refusals: Refusals,
    flight: Flight,
    pub(super) monitor: Monitor,
    pub(super) cursor: CursorPlane,
}

impl Recovery {
    /// The driver took a commit at `now`: access is not denied, and its
    /// vblank is awaited.
    pub(super) fn accepted(&mut self, now: Instant) {
        self.seat_loss.clear();
        self.flight.started(now);
    }

    /// The vblank of the commit in flight came; it showed a frame when
    /// `shown`, which ends a row of refusals. A commit of the state alone
    /// does not: the pointer moving would keep a screen alive that shows no
    /// frame. Nor does a commit the driver took whose vblank never came.
    pub(super) fn vblank(&mut self, shown: bool) {
        self.flight.ended();
        if shown {
            self.refusals.clear();
        }
    }

    /// The commit in flight had no vblank in time: it is taken as refused.
    /// Its frame goes back, the next commit waits out a pause and sets the
    /// mode (what the screen does is not known), and it counts in the row
    /// of refusals, so a screen that never ends a commit ends the session.
    pub(super) fn lost(&mut self, flips: &mut Flips, now: Instant) -> Reaction {
        if !flips.in_flight() || flips.dark() {
            // Nothing in flight, or no monitor to blame.
            return Reaction::GoOn {
                steps: flips.lost(),
                cursor_aside: false,
            };
        }
        flips.hold();
        match self.refusals.refused(now) {
            After::Pause { .. } => Reaction::GoOn {
                steps: flips.lost(),
                cursor_aside: false,
            },
            After::GiveUp => Reaction::GiveUp(
                flips.lost(),
                format!(
                    "the screen refused or never showed {TRIES} frames in a row, \
                     the last one with no vblank within {FLIGHT_LIMIT:?}"
                ),
            ),
        }
    }

    /// The driver refused `commit`, which had the pointer on the cursor plane
    /// when `with_cursor`.
    pub(super) fn refused(
        &mut self,
        commit: &Step,
        with_cursor: bool,
        refusal: &Refusal,
        flips: &mut Flips,
        now: Instant,
    ) -> Reaction {
        if refusal.class == ErrorClass::Permission {
            return Reaction::SeatLost(self.access_denied(&refusal.why, Some(flips), now));
        }
        match commit {
            Step::Flip {
                buffer, modeset, ..
            } => {
                flips.hold();
                match self.refusals.refused(now) {
                    After::Pause { modeset: set } => Reaction::GoOn {
                        steps: flips.failed(*buffer, *modeset || set),
                        cursor_aside: with_cursor && self.cursor.refused(now),
                    },
                    After::GiveUp => {
                        let how = if *modeset {
                            "with the mode"
                        } else {
                            "as a page flip"
                        };
                        Reaction::GiveUp(
                            flips.failed(*buffer, *modeset),
                            format!(
                                "the screen refused {TRIES} frames in a row, the last one {how}: {}",
                                refusal.why
                            ),
                        )
                    }
                }
            }
            Step::FlipClient { id, modeset } => Reaction::GoOn {
                steps: flips.failed_client(*id, *modeset),
                cursor_aside: false,
            },
            // The state alone is the cursor plane's: the pointer's place, or
            // the plane going off.
            _ => Reaction::GoOn {
                steps: flips.state_failed(),
                cursor_aside: self.cursor.refused(now),
            },
        }
    }

    /// The monitor is gone: what it refused says nothing of the next.
    pub(super) fn monitor_gone(&mut self) {
        self.refusals.clear();
    }

    /// A new screen is lent, with its ledger `flips`: what the old one
    /// refused says nothing of it, nothing of it is in flight, and it is dark
    /// while the monitor is ([`Flips::go_dark`]).
    pub(super) fn screen_lent(&mut self, flips: &mut Flips) {
        self.refusals.clear();
        self.flight.ended();
        if !self.monitor.lit() {
            flips.go_dark();
        }
    }

    /// The driver denied access: the seat may be going. `flips` gives every
    /// frame back, and the next flip after the seat's return sets the mode.
    pub(super) fn access_denied(
        &mut self,
        why: &str,
        flips: Option<&mut Flips>,
        now: Instant,
    ) -> Vec<Step> {
        self.seat_loss.suspect(now, why, false);
        self.refusals.clear();
        self.flight.ended();
        flips.map(Flips::pause).unwrap_or_default()
    }

    /// The driver denied access to the reset on the seat's return: as
    /// [`Self::access_denied`], and the grace's try returns again.
    pub(super) fn access_denied_on_return(
        &mut self,
        why: &str,
        flips: Option<&mut Flips>,
        now: Instant,
    ) -> Vec<Step> {
        let freed = self.access_denied(why, flips, now);
        self.seat_loss.suspect(now, why, true);
        freed
    }

    /// The seat's return was done again and its reset taken
    /// ([`SeatLoss::returned`]).
    pub(super) fn returned(&mut self) {
        self.seat_loss.returned();
    }

    /// The seat went (`active` false) or came back: what was suspected or
    /// refused before is over. False for a repeated callback, which changes
    /// nothing.
    pub(super) fn seat_changed(&mut self, active: bool) -> bool {
        if !self.seat.transition(active) {
            return false;
        }
        self.seat_loss.clear();
        self.refusals.clear();
        self.flight.ended();
        true
    }

    /// How long the event loop may sleep before [`Self::due`] must be asked
    /// again; `None` while there is nothing to wait for.
    pub(super) fn timeout(&self, now: Instant) -> Option<Duration> {
        [
            self.seat_loss.ends_at(self.monitor.lit()),
            self.refusals.again_at(),
            self.flight.ends_at(),
            self.monitor.look_at(),
            self.cursor.again_at(),
        ]
        .into_iter()
        .flatten()
        .min()
        .map(|at| at.saturating_duration_since(now))
    }

    /// What `now` brings.
    pub(super) fn due(&mut self, now: Instant, seat_active: bool) -> Due {
        match self.seat_loss.check(now, seat_active, self.monitor.lit()) {
            Grace::Wait => {}
            Grace::Try { on_return } => return Due::TrySeat { on_return },
            Grace::GiveUp(why) => {
                return Due::GiveUp(format!("access denied and the seat stayed active: {why}"));
            }
        }
        if self.refusals.pause_over(now) {
            return Due::TryAgain;
        }
        if self.flight.lost(now) {
            return Due::FlipLost;
        }
        if let Some(settled) = self.monitor.due(now, seat_active) {
            return Due::Look(settled);
        }
        if self.cursor.pause_over(now, seat_active) {
            return Due::CursorRestored;
        }
        Due::Nothing
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn refusal(class: ErrorClass) -> Refusal {
        Refusal {
            class,
            why: "no".into(),
        }
    }

    #[test]
    fn a_commit_that_succeeds_clears_the_suspicion() {
        let now = Instant::now();
        for shown in [false, true] {
            let mut recovery = Recovery::default();
            recovery.access_denied("no", None, now);
            assert!(recovery.timeout(now).is_some());
            recovery.accepted(now);
            recovery.vblank(shown);
            assert_eq!(recovery.timeout(now), None);
            assert_eq!(
                recovery.due(now + Duration::from_secs(60), true),
                Due::Nothing
            );
        }
    }

    #[test]
    fn the_loop_sleeps_unless_a_pause_or_a_grace_runs() {
        let now = Instant::now();
        let mut recovery = Recovery::default();
        assert_eq!(recovery.timeout(now), None);
        let mut flips = Flips::new(3);
        let steps = flips.present(0).expect("live");
        recovery.refused(
            &steps[0],
            false,
            &refusal(ErrorClass::Other),
            &mut flips,
            now,
        );
        let pause = recovery.timeout(now).expect("a pause runs");
        assert_eq!(recovery.due(now + pause, true), Due::TryAgain);
        assert_eq!(recovery.timeout(now + pause), None, "nothing spins");
        assert!(recovery.seat_changed(false));
        assert!(!recovery.seat_changed(false), "a repeat changes nothing");
    }
}
