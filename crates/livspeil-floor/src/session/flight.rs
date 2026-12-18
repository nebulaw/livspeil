// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The time limit of a commit in flight (A74).
//!
//! A commit ends at its vblank, and only one is in flight at a time
//! ([`Flips`](super::Flips)), so a vblank that never comes (a driver that
//! lost the event, a CRTC that stalled) would freeze the screen for good. A
//! commit that is not over by [`FLIGHT_LIMIT`] is taken as lost, once.

use std::time::{Duration, Instant};

/// How long a commit may wait for its vblank. A refresh lasts at most some
/// tens of milliseconds, even at the lowest variable refresh; a second is
/// far beyond any of them, and short enough that a screen that froze comes
/// back by itself.
pub(super) const FLIGHT_LIMIT: Duration = Duration::from_secs(1);

/// The commit in flight's deadline.
#[derive(Debug, Default)]
pub(super) struct Flight {
    until: Option<Instant>,
}

impl Flight {
    /// The driver took a commit at `now`: its vblank is awaited.
    pub(super) fn started(&mut self, now: Instant) {
        self.until = Some(now + FLIGHT_LIMIT);
    }

    /// Its vblank came, or nothing is in flight any more (a pause, a new
    /// screen).
    pub(super) fn ended(&mut self) {
        self.until = None;
    }

    /// When the commit in flight is taken as lost.
    pub(super) fn ends_at(&self) -> Option<Instant> {
        self.until
    }

    /// Whether the commit in flight outlived its limit by `now`; true once.
    pub(super) fn lost(&mut self, now: Instant) -> bool {
        self.until.take_if(|at| *at <= now).is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_commit_without_its_vblank_is_lost_once_at_the_limit() {
        let now = Instant::now();
        let mut flight = Flight::default();
        assert!(!flight.lost(now + FLIGHT_LIMIT * 10), "nothing in flight");
        flight.started(now);
        assert_eq!(flight.ends_at(), Some(now + FLIGHT_LIMIT));
        assert!(!flight.lost(now + FLIGHT_LIMIT - Duration::from_nanos(1)));
        assert!(flight.lost(now + FLIGHT_LIMIT));
        assert!(!flight.lost(now + FLIGHT_LIMIT * 2), "once");
        assert_eq!(flight.ends_at(), None, "the loop may sleep");
    }

    #[test]
    fn a_vblank_in_time_ends_the_wait() {
        let now = Instant::now();
        let mut flight = Flight::default();
        for turn in 0..1000u32 {
            let at = now + Duration::from_millis(u64::from(turn) * 16);
            flight.started(at);
            flight.ended();
            assert!(!flight.lost(at + FLIGHT_LIMIT * 2));
        }
    }
}
