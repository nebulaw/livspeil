// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! A DRM permission error is not a screen failure (A63, D97, F7.1).
//!
//! On a console switch the kernel takes the DRM master away *before*
//! libseat's pause callback reaches the session thread, so the flip in
//! flight (and any plane clear tried after it) fails with `EACCES` or
//! `EPERM` while the seat still reads as active. That error means "the
//! seat may be going away", not "the screen is broken". [`SeatLoss`] is
//! the one place that rule lives: the backend marks the suspicion, the
//! seat's pause clears it, and only a seat that is still active when the
//! grace ends is a real failure.

use std::time::{Duration, Instant};

#[cfg(feature = "session")]
use smithay::backend::drm::DrmError;

/// How long the session waits for libseat's pause after a permission
/// error. The pause normally follows within a millisecond; a second is
/// far longer than the seat daemon needs and short enough that a real
/// permission fault still ends the session promptly.
pub(super) const SEAT_LOSS_GRACE: Duration = Duration::from_secs(1);

/// Linux `EPERM` and `EACCES`; the DRM seat is Linux-only.
const EPERM: i32 = 1;
const EACCES: i32 = 13;

/// Whether `error` is the kernel refusing DRM master or capability
/// (`EACCES`, `EPERM`), the signature of a seat being taken away.
/// Every other error (`EINVAL`, `ENODEV`, ...) keeps its meaning.
#[cfg(feature = "session")]
pub(super) fn is_seat_loss(error: &DrmError) -> bool {
    match error {
        DrmError::Access(access) => io_is_seat_loss(&access.source),
        _ => false,
    }
}

fn io_is_seat_loss(error: &std::io::Error) -> bool {
    matches!(error.raw_os_error(), Some(EPERM | EACCES))
}

/// What the session does at a deadline check.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Verdict {
    /// Nothing is suspected, or the grace is still running.
    Wait,
    /// The grace ended and the seat is still active: a real failure.
    Fail,
}

/// The suspicion that the seat is being taken away.
#[derive(Debug, Default)]
pub(super) struct SeatLoss {
    since: Option<Instant>,
}

impl SeatLoss {
    /// A permission error happened at `now`. The first one starts the
    /// grace; later ones do not extend it (a failing seat cannot keep the
    /// session alive by failing repeatedly).
    pub(super) fn suspect(&mut self, now: Instant) {
        self.since.get_or_insert(now);
    }

    /// Whether a permission error is being waited out.
    pub(super) fn suspected(&self) -> bool {
        self.since.is_some()
    }

    /// The seat paused (or was activated again): the suspicion is over.
    pub(super) fn clear(&mut self) {
        self.since = None;
    }

    /// How long the event loop may sleep before the grace must be checked
    /// again; `None` when nothing is suspected.
    pub(super) fn timeout(&self, now: Instant) -> Option<Duration> {
        self.since
            .map(|since| (since + SEAT_LOSS_GRACE).saturating_duration_since(now))
    }

    /// The decision at `now`. A seat that already reads as inactive is a
    /// pause on its way (its callback clears the suspicion), never a failure.
    pub(super) fn verdict(&self, now: Instant, seat_active: bool) -> Verdict {
        match self.since {
            Some(since)
                if seat_active && now.saturating_duration_since(since) >= SEAT_LOSS_GRACE =>
            {
                Verdict::Fail
            }
            _ => Verdict::Wait,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::io;

    use super::*;

    #[test]
    fn permission_errors_mean_seat_loss_and_others_do_not() {
        let e = io::Error::from_raw_os_error;
        assert!(io_is_seat_loss(&e(13)));
        assert!(io_is_seat_loss(&e(1)));
        assert!(!io_is_seat_loss(&e(22)), "EINVAL");
        assert!(!io_is_seat_loss(&e(19)), "ENODEV");
        assert!(!io_is_seat_loss(&e(16)), "EBUSY");
        assert!(!io_is_seat_loss(&io::Error::other("no errno")));
    }

    #[test]
    fn a_pause_inside_the_grace_is_not_a_failure() {
        let t0 = Instant::now();
        let mut loss = SeatLoss::default();
        loss.suspect(t0);
        assert_eq!(loss.verdict(t0, true), Verdict::Wait);
        loss.clear();
        assert!(!loss.suspected());
        assert_eq!(loss.verdict(t0 + SEAT_LOSS_GRACE * 5, true), Verdict::Wait);
    }

    #[test]
    fn an_active_seat_after_the_grace_fails_closed() {
        let t0 = Instant::now();
        let mut loss = SeatLoss::default();
        loss.suspect(t0);
        loss.suspect(t0 + SEAT_LOSS_GRACE / 2);
        assert_eq!(
            loss.verdict(t0 + SEAT_LOSS_GRACE / 2, true),
            Verdict::Wait,
            "the grace is not extended by a repeat"
        );
        assert_eq!(loss.verdict(t0 + SEAT_LOSS_GRACE, true), Verdict::Fail);
        assert_eq!(
            loss.verdict(t0 + SEAT_LOSS_GRACE, false),
            Verdict::Wait,
            "an inactive seat is a pause on its way"
        );
    }

    #[test]
    fn the_loop_sleeps_only_while_a_grace_runs() {
        let t0 = Instant::now();
        let mut loss = SeatLoss::default();
        assert_eq!(loss.timeout(t0), None);
        loss.suspect(t0);
        assert_eq!(loss.timeout(t0), Some(SEAT_LOSS_GRACE));
        assert_eq!(loss.timeout(t0 + SEAT_LOSS_GRACE * 2), Some(Duration::ZERO));
    }
}
