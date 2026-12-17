// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! How often the seat went and came back, and which frames that leaves
//! behind.

/// What a frame's epoch says about it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Admission {
    /// It was sent since the seat came back last.
    Current,
    /// It was sent before Live read of a pause. The pause gave every buffer
    /// back, so Live has this one already and may be drawing into it again:
    /// nothing is answered, as an answer would be taken for the newer frame's.
    Older,
    /// No seat came back with that epoch: Live is wrong about it.
    Unknown,
}

/// Deduplicate libseat lifecycle callbacks before they reach DRM and the
/// client-facing ownership state machine. Backends may report the same seat
/// transition more than once while a VT switch is settling; repeating pause
/// or activation work would otherwise create misleading diagnostics and race
/// cursor/flip cleanup.
#[derive(Debug)]
pub(super) struct SeatEpoch {
    active: bool,
    pub(super) epoch: u64,
    pub(super) duplicate_callbacks: u64,
}

impl Default for SeatEpoch {
    fn default() -> Self {
        Self {
            active: true,
            epoch: 0,
            duplicate_callbacks: 0,
        }
    }
}

impl SeatEpoch {
    /// What a frame sent in `epoch` is now.
    pub(super) fn admission(&self, epoch: u64) -> Admission {
        match epoch.cmp(&self.epoch) {
            std::cmp::Ordering::Equal => Admission::Current,
            std::cmp::Ordering::Less => Admission::Older,
            std::cmp::Ordering::Greater => Admission::Unknown,
        }
    }

    pub(super) fn transition(&mut self, active: bool) -> bool {
        if self.active == active {
            self.duplicate_callbacks = self.duplicate_callbacks.saturating_add(1);
            return false;
        }
        self.active = active;
        self.epoch = self.epoch.saturating_add(1);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seat_epoch_deduplicates_callbacks_and_numbers_real_transitions() {
        let mut seat = SeatEpoch::default();

        assert!(!seat.transition(true));
        assert_eq!(seat.duplicate_callbacks, 1);
        assert!(seat.transition(false));
        assert_eq!(seat.epoch, 1);
        assert!(!seat.transition(false));
        assert_eq!(seat.duplicate_callbacks, 2);
        assert!(seat.transition(true));
        assert_eq!(seat.epoch, 2);
    }
}
