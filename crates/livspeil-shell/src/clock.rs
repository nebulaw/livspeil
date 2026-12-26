// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The clock of the menubar.

use std::fmt;
use std::rc::Rc;
use std::time::Duration;

use jiff::ZonedDateTime;
use jiff::civil::DateTime;

/// How long the time may be wrong after the computer slept or its clock was
/// set: timers do not count while it sleeps. A new time zone may take five
/// minutes, as jiff keeps the one it read. Looking draws nothing.
const LOOK: Duration = Duration::from_secs(10);

/// Says what time it is here.
#[derive(Clone)]
pub struct Clock(Rc<dyn Fn() -> DateTime>);

impl fmt::Debug for Clock {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Clock({})", self.text())
    }
}

impl Clock {
    /// The system's time in its time zone.
    #[must_use]
    pub fn system() -> Self {
        Clock(Rc::new(|| ZonedDateTime::now().datetime()))
    }

    /// Always this moment, as (year, month, day, hour, minute): for tests and
    /// pictures. `None` when there is no such moment.
    #[must_use]
    pub fn stopped((year, month, day, hour, minute): (i16, i8, i8, i8, i8)) -> Option<Self> {
        let at = DateTime::new(year, month, day, hour, minute, 0, 0).ok()?;
        Some(Clock(Rc::new(move || at)))
    }

    /// The date and the time, such as "Sat 26 Dec 14:05".
    pub(crate) fn text(&self) -> String {
        (self.0)().strftime("%a %-d %b %H:%M").to_string()
    }

    /// How long until the text may be another one.
    pub(crate) fn next(&self) -> Duration {
        let second = u64::try_from((self.0)().second()).unwrap_or(0);
        Duration::from_secs(60_u64.saturating_sub(second).max(1)).min(LOOK)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_reads_as_a_date_and_24_hours() {
        let text = |at| Clock::stopped(at).unwrap().text();
        assert_eq!(text((2026, 12, 26, 14, 5)), "Sat 26 Dec 14:05");
        assert_eq!(text((2027, 1, 3, 0, 0)), "Sun 3 Jan 00:00");
        assert!(Clock::stopped((2026, 2, 30, 0, 0)).is_none());
    }

    #[test]
    fn it_looks_again_at_the_minute_and_often_enough() {
        let at = |second| {
            let at = DateTime::new(2026, 12, 26, 14, 5, second, 0).unwrap();
            Clock(Rc::new(move || at)).next()
        };
        assert_eq!(at(0), LOOK);
        assert_eq!(at(57), Duration::from_secs(3));
        assert_eq!(at(59), Duration::from_secs(1));
    }
}
