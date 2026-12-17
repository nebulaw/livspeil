// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! How often a refused picture is tried again, and when that ends (A73).
//!
//! A monitor that is still waking or a link that retrains refuses a commit
//! that it takes a moment later. One refusal is therefore no reason to end a
//! session; the same refusal [`TRIES`] times in a row, over a few seconds, is.

use std::time::{Duration, Instant};

/// The pause after each refusal in a row: short at first, for a commit that
/// came a moment too early, then long enough for a monitor to wake.
const PAUSES: [Duration; 6] = [
    Duration::from_millis(20),
    Duration::from_millis(200),
    Duration::from_millis(500),
    Duration::from_secs(1),
    Duration::from_secs(1),
    Duration::from_secs(1),
];

/// Commits refused in a row that end the session.
pub(super) const TRIES: usize = PAUSES.len() + 1;

/// What follows a refusal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum After {
    /// Try again after a pause, setting the mode with it when `modeset`.
    Pause { modeset: bool },
    /// Too many in a row.
    GiveUp,
}

/// The commits of the screen's own frames refused in a row.
#[derive(Debug, Default)]
pub(super) struct Refusals {
    count: usize,
    again_at: Option<Instant>,
}

impl Refusals {
    /// One more was refused at `now`. From the second in a row on the mode is
    /// set with the next try: a page flip alone cannot bring back a link that
    /// the monitor dropped, and setting the mode it has changes nothing.
    pub(super) fn refused(&mut self, now: Instant) -> After {
        let pause = PAUSES.get(self.count);
        self.count += 1;
        self.again_at = pause.map(|pause| now + *pause);
        match pause {
            Some(_) => After::Pause {
                modeset: self.count > 1,
            },
            None => After::GiveUp,
        }
    }

    /// A frame was accepted, or the seat went or came back: the row ended.
    pub(super) fn clear(&mut self) {
        *self = Self::default();
    }

    /// When to try again, while a pause runs.
    pub(super) fn again_at(&self) -> Option<Instant> {
        self.again_at
    }

    /// Whether the pause ended by `now`; true once.
    pub(super) fn pause_over(&mut self, now: Instant) -> bool {
        self.again_at.take_if(|at| *at <= now).is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refusals_in_a_row_pause_longer_and_then_give_up() {
        let start = Instant::now();
        let mut now = start;
        let mut refusals = Refusals::default();
        let mut tries = 1;
        while let After::Pause { modeset } = refusals.refused(now) {
            assert_eq!(modeset, tries > 1, "try {tries}");
            let at = refusals.again_at().expect("a pause runs");
            assert!(!refusals.pause_over(at - Duration::from_nanos(1)));
            assert!(refusals.pause_over(at));
            assert!(!refusals.pause_over(at), "once");
            now = at;
            tries += 1;
        }
        assert_eq!(tries, TRIES);
        assert_eq!(refusals.again_at(), None, "nothing is tried after it");
        let took = now - start;
        assert!((Duration::from_secs(3)..Duration::from_secs(5)).contains(&took));
    }

    #[test]
    fn an_accepted_frame_starts_the_count_anew() {
        let now = Instant::now();
        let mut refusals = Refusals::default();
        for _ in 0..1000 {
            assert_eq!(refusals.refused(now), After::Pause { modeset: false });
            refusals.clear();
            assert_eq!(refusals.again_at(), None);
        }
    }
}
