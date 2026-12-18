// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! A DRM permission error is not a screen failure (A63, D97, F7.1).
//!
//! On a console switch the kernel takes the DRM master away *before*
//! libseat's pause callback reaches the session thread, so the flip in
//! flight (and any plane clear tried after it) fails with `EACCES` or
//! `EPERM` while the seat still reads as active. That error means "the
//! seat may be going away", not "the screen is broken". [`SeatLoss`] is
//! the one place that rule lives: a denied commit marks the suspicion, the
//! seat's pause clears it, and a seat still active when the grace ends gets
//! one try that sets the mode (A74): the driver may have denied a commit for
//! a moment and taken the master back. No commit is tried during the grace,
//! since the frame ledger is paused; only a screen lent meanwhile could make
//! one, and its success clears the suspicion too. Only access denied to the
//! try, or no commit taken within a grace of its own, is a real failure.
//!
//! Smithay folds the errno of a refused modeset away (`TestFailed`), so one
//! refused because the seat went reads as an ordinary refusal: it is tried
//! again after a pause ([`super::refusals`]), and the seat's pause ends that
//! too.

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

/// What a failed DRM commit says about the seat.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ErrorClass {
    /// `EACCES` or `EPERM`: the kernel refused the master or a capability,
    /// the signature of a seat being taken away.
    Permission,
    /// Everything else (`EINVAL`, `ENODEV`, ...) keeps its meaning.
    Other,
}

/// Classify a DRM error for the seat-loss rule.
#[cfg(feature = "session")]
pub(super) fn classify(error: &DrmError) -> ErrorClass {
    match error {
        DrmError::Access(access) => classify_io(&access.source),
        _ => ErrorClass::Other,
    }
}

fn classify_io(error: &std::io::Error) -> ErrorClass {
    match error.raw_os_error() {
        Some(EPERM | EACCES) => ErrorClass::Permission,
        _ => ErrorClass::Other,
    }
}

/// What the end of a grace brings ([`SeatLoss::check`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Grace {
    /// Nothing yet.
    Wait,
    /// The grace ended with the seat still active: let frames go out again,
    /// the next one setting the mode, once; after the seat's return is done
    /// again when the denial came on it (`on_return`).
    Try { on_return: bool },
    /// The try was denied too, or nothing was taken in its time: a real
    /// failure, with what was denied first.
    GiveUp(String),
}

/// The suspicion that the seat is being taken away.
#[derive(Debug, Default)]
pub(super) struct SeatLoss {
    suspicion: Option<Suspicion>,
}

#[derive(Debug)]
struct Suspicion {
    /// What was denied first.
    why: String,
    /// When the grace, or the try's time, ends.
    ends: Instant,
    /// The one try was made.
    tried: bool,
    /// Access was denied to the reset on the seat's return.
    on_return: bool,
}

impl SeatLoss {
    /// Access was denied at `now`, in the driver's words `why`. The first one
    /// starts the grace; later ones do not extend it (a failing seat cannot
    /// keep the session alive by failing repeatedly). One after the try ends
    /// the try at once. `on_return`: it was the reset on the seat's return.
    pub(super) fn suspect(&mut self, now: Instant, why: &str, on_return: bool) {
        match &mut self.suspicion {
            None => {
                self.suspicion = Some(Suspicion {
                    why: why.to_owned(),
                    ends: now + SEAT_LOSS_GRACE,
                    tried: false,
                    on_return,
                });
            }
            Some(suspicion) if suspicion.tried => suspicion.ends = suspicion.ends.min(now),
            Some(suspicion) => suspicion.on_return |= on_return,
        }
    }

    /// The seat paused or came back, or the driver took a commit: the
    /// suspicion is over.
    pub(super) fn clear(&mut self) {
        self.suspicion = None;
    }

    /// When the grace or the try ends; `None` when nothing is suspected.
    /// None while the monitor is not `lit`, since the try waits for it
    /// ([`Self::check`]).
    pub(super) fn ends_at(&self, lit: bool) -> Option<Instant> {
        self.suspicion
            .as_ref()
            .filter(|s| lit || s.on_return)
            .map(|s| s.ends)
    }

    /// The seat's return was done again and its reset taken: what is left
    /// to try is a frame, which waits for a monitor ([`Self::check`]).
    pub(super) fn returned(&mut self) {
        if let Some(suspicion) = &mut self.suspicion {
            suspicion.on_return = false;
        }
    }

    /// What `now` brings. A seat that already reads as inactive means its
    /// pause was handled (libseat clears `is_active` in the same callback), so
    /// the suspicion is stale and is dropped: it must not keep the loop awake.
    ///
    /// Without a `lit` monitor no frame can show, so the try of a frame waits
    /// for it and a try made already is made again: a monitor only switched
    /// off must not end the session. The seat's return is tried while dark
    /// too, since a reset needs no monitor.
    pub(super) fn check(&mut self, now: Instant, seat_active: bool, lit: bool) -> Grace {
        if !seat_active {
            self.suspicion = None;
        }
        let Some(suspicion) = self.suspicion.as_mut() else {
            return Grace::Wait;
        };
        // A reset needs no monitor: the return is tried while dark too.
        if !lit && !suspicion.on_return {
            suspicion.tried = false;
            return Grace::Wait;
        }
        if suspicion.ends > now {
            return Grace::Wait;
        }
        if suspicion.tried {
            let why = std::mem::take(&mut suspicion.why);
            self.suspicion = None;
            return Grace::GiveUp(why);
        }
        suspicion.tried = true;
        suspicion.ends = now + SEAT_LOSS_GRACE;
        Grace::Try {
            on_return: suspicion.on_return,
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
        for error in [
            DrmError::TestFailed(crtc),
            DrmError::DeviceInactive,
            DrmError::DrmMasterFailed,
            DrmError::UnknownCrtc(crtc),
        ] {
            assert_eq!(classify(&error), ErrorClass::Other, "{error}");
        }
    }

    #[test]
    fn a_pause_inside_the_grace_is_not_a_failure() {
        let now = t0();
        let mut loss = SeatLoss::default();
        loss.suspect(now, "flip", false);
        assert_eq!(loss.check(now, true, true), Grace::Wait);
        loss.clear();
        assert_eq!(
            loss.check(now + SEAT_LOSS_GRACE * 5, true, true),
            Grace::Wait
        );
    }

    #[test]
    fn an_active_seat_after_the_grace_gets_one_try_then_fails_on_the_first_denial() {
        let now = t0();
        let mut loss = SeatLoss::default();
        loss.suspect(now, "first", false);
        loss.suspect(now + SEAT_LOSS_GRACE / 2, "second", false);
        assert_eq!(
            loss.check(now + SEAT_LOSS_GRACE - Duration::from_nanos(1), true, true),
            Grace::Wait,
            "a repeat does not extend the grace"
        );
        let end = now + SEAT_LOSS_GRACE;
        assert_eq!(loss.check(end, true, true), Grace::Try { on_return: false });
        assert_eq!(loss.check(end, true, true), Grace::Wait, "one try");
        loss.suspect(end + SEAT_LOSS_GRACE / 4, "the try", false);
        assert_eq!(
            loss.check(end + SEAT_LOSS_GRACE / 4, true, true),
            Grace::GiveUp("first".into()),
            "a denied try ends it at once"
        );
        assert_eq!(loss.ends_at(true), None, "spent once");
    }

    #[test]
    fn a_try_that_nothing_answers_ends_after_a_grace_of_its_own() {
        let now = t0();
        let mut loss = SeatLoss::default();
        loss.suspect(now, "flip", false);
        assert_eq!(
            loss.check(now + SEAT_LOSS_GRACE, true, true),
            Grace::Try { on_return: false }
        );
        let end = now + SEAT_LOSS_GRACE * 2;
        assert_eq!(loss.ends_at(true), Some(end));
        assert_eq!(loss.check(end, true, true), Grace::GiveUp("flip".into()));
    }

    #[test]
    fn a_try_the_driver_takes_ends_the_suspicion() {
        let now = t0();
        let mut loss = SeatLoss::default();
        loss.suspect(now, "flip", false);
        assert_eq!(
            loss.check(now + SEAT_LOSS_GRACE, true, true),
            Grace::Try { on_return: false }
        );
        loss.clear();
        assert_eq!(
            loss.check(now + SEAT_LOSS_GRACE * 9, true, true),
            Grace::Wait
        );
        loss.suspect(now + SEAT_LOSS_GRACE * 9, "again", false);
        assert_eq!(
            loss.check(now + SEAT_LOSS_GRACE * 10, true, true),
            Grace::Try { on_return: false },
            "a new denial gets a try of its own"
        );
    }

    #[test]
    fn without_a_monitor_the_try_waits_for_it_and_is_made_again() {
        let now = t0();
        let mut loss = SeatLoss::default();
        loss.suspect(now, "flip", false);
        let end = now + SEAT_LOSS_GRACE;
        assert_eq!(loss.check(end, true, false), Grace::Wait);
        assert_eq!(loss.ends_at(false), None, "the loop may sleep");
        assert_eq!(loss.check(end, true, true), Grace::Try { on_return: false });
        let later = end + SEAT_LOSS_GRACE;
        assert_eq!(loss.check(later, true, false), Grace::Wait, "dark again");
        assert_eq!(
            loss.check(later, true, true),
            Grace::Try { on_return: false },
            "its frames could not show"
        );
    }

    #[test]
    fn a_denied_return_is_tried_without_a_monitor_and_its_frame_waits_for_one() {
        let now = t0();
        let mut loss = SeatLoss::default();
        loss.suspect(now, "reset", true);
        let end = now + SEAT_LOSS_GRACE;
        assert_eq!(loss.ends_at(false), Some(end));
        assert_eq!(loss.check(end, true, false), Grace::Try { on_return: true });
        loss.returned();
        let later = end + SEAT_LOSS_GRACE;
        assert_eq!(loss.ends_at(false), None, "the frame waits for a monitor");
        assert_eq!(loss.check(later, true, false), Grace::Wait);
        assert_eq!(
            loss.check(later, true, true),
            Grace::Try { on_return: false }
        );
    }

    #[test]
    fn a_denial_on_the_seats_return_says_so_at_the_try() {
        let now = t0();
        let mut loss = SeatLoss::default();
        loss.suspect(now, "reset", true);
        assert_eq!(
            loss.check(now + SEAT_LOSS_GRACE, true, true),
            Grace::Try { on_return: true }
        );
    }

    #[test]
    fn a_stale_suspicion_on_an_inactive_seat_does_not_spin_the_loop() {
        // A DRM error event while paused: the duplicate pause is dropped
        // before it clears anything, so the check must.
        let now = t0();
        let mut loss = SeatLoss::default();
        loss.suspect(now, "event", false);
        assert_eq!(
            loss.check(now + SEAT_LOSS_GRACE * 3, false, true),
            Grace::Wait
        );
        assert_eq!(loss.ends_at(true), None, "the loop may sleep again");
    }
}
