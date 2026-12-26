// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: MPL-2.0

//! Timers: something to do at a time, without drawing until then. A task of
//! [`App::animate`] runs with every frame, and so draws one after another; a
//! timer lets the host sleep ([`App::next_timer`]) and draws nothing itself.
//!
//! The app has no clock: hosts and tests say what time it is
//! ([`App::run_timers`]).

use std::fmt;
use std::time::Instant;

use crate::App;
use crate::entity::EntityId;

type Then = Box<dyn FnOnce(&mut App)>;

/// Something to do at `at`.
pub(crate) struct Timer {
    pub(crate) owner: EntityId,
    key: &'static str,
    at: Instant,
    /// The order they were set in.
    number: u64,
    then: Then,
}

impl fmt::Debug for Timer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Timer({}, {}, {:?})", self.owner.0, self.key, self.at)
    }
}

impl App {
    /// Run `then` at `at`, or soon after. It replaces the timer of the same
    /// `owner` and `key`, and goes with its owner. For what repeats, `then`
    /// sets the next one.
    pub fn at(
        &mut self,
        at: Instant,
        owner: EntityId,
        key: &'static str,
        then: impl FnOnce(&mut App) + 'static,
    ) {
        self.timers.retain(|t| t.owner != owner || t.key != key);
        self.timers_set += 1;
        self.timers.push(Timer {
            owner,
            key,
            at,
            number: self.timers_set,
            then: Box::new(then),
        });
    }

    /// When the first timer is due: hosts sleep no longer than that.
    #[must_use]
    pub fn next_timer(&self) -> Option<Instant> {
        self.timers.iter().map(|t| t.at).min()
    }

    /// Run the timers that are due at `now`, the earliest first (hosts, each
    /// time they wake). One that is set meanwhile waits for the next call.
    pub fn run_timers(&mut self, now: Instant) {
        let last = self.timers_set;
        // One at a time: each may replace or end others that are due.
        while let Some(next) = (self.timers.iter().enumerate())
            .filter(|(_, t)| t.at <= now && t.number <= last)
            .min_by_key(|(_, t)| (t.at, t.number))
            .map(|(index, _)| index)
        {
            let timer = self.timers.swap_remove(next);
            (timer.then)(self);
            self.flush_effects();
        }
    }
}
