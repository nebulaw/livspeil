// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! How long a read of an app's menus waits.

use std::time::Duration;

/// Apps tell of changes one by one: how long to wait for the rest of them, and
/// how long at most for an app that never stops.
pub(super) const SETTLES: Duration = Duration::from_millis(30);
pub(super) const SETTLES_MOST: Duration = Duration::from_secs(2);
/// How long to wait before asking an app again that did not answer.
pub(super) const AGAIN: Duration = Duration::from_secs(1);
pub(super) const AGAIN_MOST: Duration = Duration::from_secs(30);

/// What a read is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Why {
    /// They are shown, or one of them was opened.
    Wanted,
    /// They changed.
    Changed,
    /// The last one had no answer.
    Again,
}

/// How long the next read waits. An app that behaves is read at once; each
/// wait grows only by reads that were for nothing.
#[derive(Debug)]
pub(super) struct Pace {
    changed: Duration,
    again: Duration,
    opened: Duration,
}

impl Default for Pace {
    fn default() -> Pace {
        Pace {
            changed: SETTLES,
            again: AGAIN,
            opened: Duration::ZERO,
        }
    }
}

impl Pace {
    pub(super) fn wait(&self, why: Why) -> Duration {
        match why {
            Why::Wanted => self.opened,
            Why::Changed => self.changed,
            Why::Again => self.again,
        }
    }

    /// A read for `why` was answered, with something `new` or not. Some apps
    /// say that they changed each time they are read; and some call what is
    /// open something else (`renamed`), so that it is opened anew each time.
    pub(super) fn answered(&mut self, why: Why, new: bool, renamed: bool) {
        self.was_for(why, new);
        self.again = AGAIN;
        self.opened = match renamed {
            true => (self.opened * 2).clamp(SETTLES, SETTLES_MOST),
            false => Duration::ZERO,
        };
    }

    /// A read for `why` had no answer.
    pub(super) fn unanswered(&mut self, why: Why) {
        self.was_for(why, false);
        if why == Why::Again {
            self.again = (self.again * 2).min(AGAIN_MOST);
        }
    }

    fn was_for(&mut self, why: Why, new: bool) {
        if new {
            self.changed = SETTLES;
        } else if why == Why::Changed {
            self.changed = (self.changed * 2).min(SETTLES_MOST);
        }
    }
}
