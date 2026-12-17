// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Whether the pointer may be on the cursor plane (A73).
//!
//! A commit refused with the plane puts it aside for a while: Live draws the
//! pointer, and the plane goes off with the first frame that has it, in one
//! commit, so there is never a moment with two pointers or with none. Later
//! it is tried again, after a pause that grows with each failure, and at once
//! when the seat comes back.

use std::time::{Duration, Instant};

/// The pause before the first new try, doubled by each failure after it.
const FIRST_PAUSE: Duration = Duration::from_secs(2);

/// The longest pause: one refused commit in five minutes is not seen.
const LONGEST_PAUSE: Duration = Duration::from_secs(300);

/// A plane that worked this long had not failed before.
const FORGIVEN_AFTER: Duration = Duration::from_secs(60);

/// See the module.
#[derive(Debug, Default)]
pub(super) struct CursorPlane {
    aside: bool,
    /// When to try again; `None` while the seat is away too, whose return is
    /// the next try.
    again_at: Option<Instant>,
    failures: u32,
    usable_since: Option<Instant>,
}

impl CursorPlane {
    /// Whether the pointer may be on the plane.
    pub(super) fn usable(&self) -> bool {
        !self.aside
    }

    /// A commit was refused over the plane. True when that puts it aside, and
    /// Live must be told; false when it was aside already.
    pub(super) fn refused(&mut self, now: Instant) -> bool {
        if self.aside {
            return false;
        }
        let worked = self
            .usable_since
            .is_some_and(|since| now.saturating_duration_since(since) >= FORGIVEN_AFTER);
        self.failures = if worked { 1 } else { self.failures + 1 };
        let pause = FIRST_PAUSE
            .saturating_mul(2u32.saturating_pow(self.failures - 1))
            .min(LONGEST_PAUSE);
        self.aside = true;
        self.again_at = Some(now + pause);
        true
    }

    /// When to try the plane again.
    pub(super) fn again_at(&self) -> Option<Instant> {
        self.again_at
    }

    /// Whether the plane may be tried again at `now`; true once. Without the
    /// seat nothing is tried, and the loop must not wake for it.
    pub(super) fn pause_over(&mut self, now: Instant, seat_active: bool) -> bool {
        self.again_at.take_if(|at| *at <= now).is_some() && seat_active && self.restore(now)
    }

    /// The seat came back: the plane was reset, so it is tried at once. True
    /// when it was aside.
    pub(super) fn seat_back(&mut self, now: Instant) -> bool {
        self.restore(now)
    }

    fn restore(&mut self, now: Instant) -> bool {
        self.again_at = None;
        self.usable_since = Some(now);
        std::mem::take(&mut self.aside)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_plane_that_keeps_failing_is_tried_less_and_less_but_never_given_up() {
        let start = Instant::now();
        let mut now = start;
        let mut plane = CursorPlane::default();
        let mut pauses = Vec::new();
        for _ in 0..40 {
            assert!(plane.refused(now));
            assert!(!plane.refused(now), "it is aside already");
            let at = plane.again_at().expect("a next try");
            assert!(!plane.pause_over(at - Duration::from_nanos(1), true));
            assert!(!plane.usable());
            assert!(plane.pause_over(at, true));
            assert!(plane.usable());
            pauses.push((at - now).as_secs());
            now = at;
        }
        assert_eq!(pauses[..4], [2, 4, 8, 16]);
        assert_eq!(pauses[39], 300);
    }

    #[test]
    fn a_plane_that_worked_for_a_while_starts_anew() {
        let now = Instant::now();
        let mut plane = CursorPlane::default();
        for _ in 0..5 {
            plane.refused(now);
            plane.seat_back(now);
        }
        let later = now + FORGIVEN_AFTER;
        plane.refused(later);
        assert_eq!(plane.again_at(), Some(later + FIRST_PAUSE));
    }

    #[test]
    fn without_the_seat_only_its_return_tries_the_plane() {
        let now = Instant::now();
        let mut plane = CursorPlane::default();
        plane.refused(now);
        assert!(!plane.pause_over(now + LONGEST_PAUSE, false));
        assert_eq!(plane.again_at(), None, "the loop may sleep");
        assert!(plane.seat_back(now + LONGEST_PAUSE));
        assert!(!plane.seat_back(now + LONGEST_PAUSE), "once");
    }
}
