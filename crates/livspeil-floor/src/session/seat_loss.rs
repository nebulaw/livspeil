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

use super::{Flips, Step};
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

/// What a failed DRM commit says about the seat.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ErrorClass {
    /// `EACCES` or `EPERM`: the kernel refused the master or a capability,
    /// the signature of a seat being taken away.
    Permission,
    /// Smithay's `TestFailed`: its TEST_ONLY commit failed. A modeset that
    /// loses the master fails here with the errno folded away, so on a
    /// modeset it may be a seat loss too.
    TestFailed,
    /// Everything else (`EINVAL`, `ENODEV`, ...) keeps its meaning.
    Other,
}

/// Classify a DRM error for the seat-loss rule.
#[cfg(feature = "session")]
pub(super) fn classify(error: &DrmError) -> ErrorClass {
    match error {
        DrmError::Access(access) => classify_io(&access.source),
        DrmError::TestFailed(_) => ErrorClass::TestFailed,
        _ => ErrorClass::Other,
    }
}

fn classify_io(error: &std::io::Error) -> ErrorClass {
    match error.raw_os_error() {
        Some(EPERM | EACCES) => ErrorClass::Permission,
        _ => ErrorClass::Other,
    }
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

    /// The reaction to a failed commit (`modeset` says whether it set the
    /// mode). `Some(steps)` when the seat is lost: the grace started and
    /// `flips` was paused, so every frame goes back to Live once and the
    /// next flip sets the mode; the caller drops its queued commits and
    /// does the steps. `None` when the failure keeps its ordinary
    /// handling (a refused frame is still refused). A `TestFailed` of a
    /// modeset only starts the grace: a genuine refusal is harmless then
    /// (the pause clears it, or the grace fails closed).
    pub(super) fn commit_failed(
        &mut self,
        class: ErrorClass,
        modeset: bool,
        now: Instant,
        flips: Option<&mut Flips>,
    ) -> Option<Vec<Step>> {
        match class {
            ErrorClass::Permission => {
                self.suspect(now);
                Some(flips.map(Flips::pause).unwrap_or_default())
            }
            ErrorClass::TestFailed if modeset => {
                self.suspect(now);
                None
            }
            ErrorClass::TestFailed | ErrorClass::Other => None,
        }
    }

    /// The seat paused or came back: the suspicion is over.
    pub(super) fn clear(&mut self) {
        self.since = None;
    }

    /// How long the event loop may sleep before the grace must be checked
    /// again; `None` when nothing is suspected.
    pub(super) fn timeout(&self, now: Instant) -> Option<Duration> {
        self.since
            .map(|since| (since + SEAT_LOSS_GRACE).saturating_duration_since(now))
    }

    /// The decision at `now`. A seat that already reads as inactive means
    /// its pause was handled (libseat clears `is_active` in the same
    /// callback), so the suspicion is stale and is dropped: it must not
    /// keep the loop awake.
    pub(super) fn check(&mut self, now: Instant, seat_active: bool) -> Verdict {
        let Some(since) = self.since else {
            return Verdict::Wait;
        };
        if !seat_active {
            self.since = None;
            return Verdict::Wait;
        }
        if now.saturating_duration_since(since) >= SEAT_LOSS_GRACE {
            self.since = None;
            Verdict::Fail
        } else {
            Verdict::Wait
        }
    }
}

#[cfg(test)]
mod tests {
    use std::io;

    use super::*;

    fn t0() -> Instant {
        Instant::now()
    }

    #[test]
    fn permission_errors_mean_seat_loss_and_others_do_not() {
        let e = io::Error::from_raw_os_error;
        assert_eq!(classify_io(&e(13)), ErrorClass::Permission);
        assert_eq!(classify_io(&e(1)), ErrorClass::Permission);
        for errno in [22, 19, 16] {
            assert_eq!(classify_io(&e(errno)), ErrorClass::Other, "{errno}");
        }
        assert_eq!(classify_io(&io::Error::other("none")), ErrorClass::Other);
    }

    /// `AccessError` has crate-private fields, so a real `Access` value
    /// cannot be built outside smithay; its errno goes through
    /// `classify_io` (above), which `classify` calls unchanged.
    #[cfg(feature = "session")]
    #[test]
    fn real_drm_errors_are_classified() {
        use smithay::reexports::drm::control::{crtc, from_u32};
        let crtc: crtc::Handle = from_u32(1).expect("handle");
        assert_eq!(
            classify(&DrmError::TestFailed(crtc)),
            ErrorClass::TestFailed
        );
        assert_eq!(classify(&DrmError::DeviceInactive), ErrorClass::Other);
        assert_eq!(classify(&DrmError::DrmMasterFailed), ErrorClass::Other);
        assert_eq!(classify(&DrmError::UnknownCrtc(crtc)), ErrorClass::Other);
    }

    fn flips_with_two_in_play() -> Flips {
        let mut f = Flips::new(3);
        f.present(0).expect("live");
        f.flipped();
        f.present(1).expect("live");
        f.present(2).expect("live");
        f
    }

    fn freed(mut steps: Vec<Step>) -> Vec<Step> {
        steps.sort_by_key(|s| {
            if let Step::Free(b) = s {
                *b
            } else {
                usize::MAX
            }
        });
        steps
    }

    #[test]
    fn a_flip_permission_error_then_the_pause_releases_once() {
        let now = t0();
        let mut loss = SeatLoss::default();
        let mut f = flips_with_two_in_play();
        let steps = loss
            .commit_failed(ErrorClass::Permission, false, now, Some(&mut f))
            .expect("seat loss");
        assert_eq!(
            freed(steps),
            vec![Step::Free(0), Step::Free(1), Step::Free(2)]
        );
        // The seat's pause: the ledger has nothing left, the suspicion goes.
        assert!(f.pause().is_empty());
        loss.clear();
        assert_eq!(loss.timeout(now), None);
        // The way back: the first present sets the mode.
        f.resume();
        assert!(matches!(
            f.present(0).expect("live").as_slice(),
            [Step::Flip { modeset: true, .. }]
        ));
    }

    #[test]
    fn a_clear_error_then_the_pause_and_a_second_switch_during_the_grace() {
        let now = t0();
        let mut loss = SeatLoss::default();
        let mut f = flips_with_two_in_play();
        // The plane clear loses the master first (no ledger involved).
        loss.suspect(now);
        // Pause, resume, a flip refused at once (second switch), pause.
        loss.clear();
        assert_eq!(f.pause().len(), 3);
        f.resume();
        let flip = f.present(0).expect("live");
        assert_eq!(flip.len(), 1);
        let again = loss
            .commit_failed(ErrorClass::Permission, true, now, Some(&mut f))
            .expect("seat loss");
        assert_eq!(again, vec![Step::Free(0)]);
        assert!(f.pause().is_empty());
    }

    #[test]
    fn other_errors_keep_their_handling() {
        let now = t0();
        let mut loss = SeatLoss::default();
        let mut f = flips_with_two_in_play();
        for class in [ErrorClass::Other, ErrorClass::TestFailed] {
            assert_eq!(loss.commit_failed(class, false, now, Some(&mut f)), None);
        }
        assert_eq!(loss.timeout(now), None, "no suspicion");
        assert!(f.active());
    }

    #[test]
    fn a_failed_modeset_test_starts_the_grace_but_keeps_the_frame_refusal() {
        let now = t0();
        let mut loss = SeatLoss::default();
        let mut f = Flips::new(2);
        f.present_client(7);
        let r = loss.commit_failed(ErrorClass::TestFailed, true, now, Some(&mut f));
        assert_eq!(r, None, "the caller refuses the frame as before");
        assert!(f.active(), "the ledger is untouched");
        assert_eq!(loss.timeout(now), Some(SEAT_LOSS_GRACE));
        assert_eq!(f.failed_client(7, true), vec![Step::Refused(7)]);
        // A pause inside the grace clears it; a genuine one fails closed.
        assert_eq!(
            loss.check(now + SEAT_LOSS_GRACE, true),
            Verdict::Fail,
            "genuine failure at exactly the grace"
        );
    }

    #[test]
    fn a_pause_inside_the_grace_is_not_a_failure() {
        let now = t0();
        let mut loss = SeatLoss::default();
        loss.suspect(now);
        assert_eq!(loss.check(now, true), Verdict::Wait);
        loss.clear();
        assert_eq!(loss.check(now + SEAT_LOSS_GRACE * 5, true), Verdict::Wait);
    }

    #[test]
    fn an_active_seat_after_the_grace_fails_closed() {
        let now = t0();
        let mut loss = SeatLoss::default();
        loss.suspect(now);
        loss.suspect(now + SEAT_LOSS_GRACE / 2);
        assert_eq!(
            loss.check(now + SEAT_LOSS_GRACE / 2, true),
            Verdict::Wait,
            "the grace is not extended by a repeat"
        );
        assert_eq!(
            loss.check(now + SEAT_LOSS_GRACE - Duration::from_nanos(1), true),
            Verdict::Wait
        );
        assert_eq!(loss.check(now + SEAT_LOSS_GRACE, true), Verdict::Fail);
        assert_eq!(loss.timeout(now + SEAT_LOSS_GRACE), None, "spent once");
    }

    #[test]
    fn a_stale_suspicion_on_an_inactive_seat_does_not_spin_the_loop() {
        // A DRM error event while paused: the duplicate pause is dropped
        // before it clears anything, so the check must.
        let now = t0();
        let mut loss = SeatLoss::default();
        let mut f = Flips::new(2);
        f.pause();
        let r = loss.commit_failed(ErrorClass::Permission, false, now, Some(&mut f));
        assert_eq!(r, Some(vec![]));
        let later = now + SEAT_LOSS_GRACE * 3;
        assert_eq!(loss.timeout(later), Some(Duration::ZERO));
        assert_eq!(loss.check(later, false), Verdict::Wait);
        assert_eq!(loss.timeout(later), None, "the loop may sleep again");
    }

    #[test]
    fn the_loop_sleeps_only_while_a_grace_runs() {
        let now = t0();
        let mut loss = SeatLoss::default();
        assert_eq!(loss.timeout(now), None);
        loss.suspect(now);
        assert_eq!(loss.timeout(now), Some(SEAT_LOSS_GRACE));
        assert_eq!(
            loss.timeout(now + SEAT_LOSS_GRACE * 2),
            Some(Duration::ZERO)
        );
    }
}
