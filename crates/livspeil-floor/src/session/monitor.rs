// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Whether the screen's monitor is there, and when to look (A74).
//!
//! udev says that something of the GPU changed, never what: a monitor
//! switched off or on, unplugged or plugged, often as a burst of events. Each
//! event asks for a look at the connectors; [`Monitor`] decides when to look
//! (at once for the first event of a burst, once more when the burst settles,
//! and at most twice a burst however long it lasts) and what a look means:
//!
//! - the monitor the screen was made for is gone: the screen goes dark and
//!   the session goes on;
//! - it is back, or its link must be trained again: the mode is set again
//!   with the frame shown before;
//! - another monitor, or another mode: the screen is made anew for it, and
//!   Live hears of it as of any new screen.
//!
//! Pure: [`ScreenDriver`](super::driver::ScreenDriver) looks and carries the
//! change out, on the seat's screen and on the virtual one alike. One
//! monitor: several are the hub's F4.2.

use std::time::{Duration, Instant};

/// A burst's last look comes this long after its last event: long enough for
/// a monitor's description (EDID) to be readable after it was plugged.
pub(super) const SETTLE: Duration = Duration::from_millis(300);

/// A burst ends this long after its first event, however many come: a storm
/// of events costs at most two looks a second.
pub(super) const LONGEST_BURST: Duration = Duration::from_secs(1);

/// A monitor as a screen is made for it: a screen made for one shows on no
/// other.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Output {
    /// The connector's name (`DP-1`).
    pub(super) connector: String,
    /// The mode's size in pixels.
    pub(super) size: (u32, u32),
    /// The mode's refresh in millihertz.
    pub(super) refresh_mhz: u32,
    /// The monitor's size in millimetres, which sets the desktop's scale.
    pub(super) size_mm: Option<(u32, u32)>,
}

/// What a look at the connectors found: the monitor to show on, if one is
/// connected, with what only the driver needs to light it (`F`).
#[derive(Debug)]
pub(super) struct Look<F> {
    pub(super) found: Option<(Output, F)>,
    /// The kernel says the monitor's link failed and wants the mode set
    /// again (`link-status` BAD).
    pub(super) link_bad: bool,
}

/// What a look means for the screen.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Change<F> {
    Nothing,
    /// The monitor is gone: the screen goes dark.
    Gone,
    /// The monitor the screen was made for is back, or its link failed: set
    /// the mode again.
    Back(F),
    /// Another monitor or mode: make the screen anew for it, then
    /// [`Monitor::drives`] it.
    New(Output, F),
}

/// See the module.
#[derive(Debug, Default)]
pub(super) struct Monitor {
    /// The monitor the screen was made for.
    driven: Option<Output>,
    /// Whether the screen shows on no monitor.
    dark: bool,
    /// A look is due at once (since then).
    look_now: Option<Instant>,
    /// The link read BAD and was trained again since it last read good.
    relinked: bool,
    /// The burst of events going on.
    burst: Option<Burst>,
}

#[derive(Debug)]
struct Burst {
    began: Instant,
    /// When its last look is due.
    settled: Instant,
}

impl Monitor {
    /// The screen is made for `output` and shows on it, from now on: a
    /// screen lent from here on is lit. Returns the monitor it was made for
    /// before, for [`Self::not_driven`].
    pub(super) fn drives(&mut self, output: Output) -> Option<Output> {
        self.dark = false;
        self.driven.replace(output)
    }

    /// The screen could not be made for what [`Self::drives`] was given: it is
    /// still made for `previous`, and dark; the next event looks again.
    pub(super) fn not_driven(&mut self, previous: Option<Output>) {
        self.driven = previous;
        self.dark = true;
    }

    /// Whether the screen shows on its monitor.
    pub(super) fn lit(&self) -> bool {
        !self.dark
    }

    /// udev says the GPU changed at `now`.
    pub(super) fn changed(&mut self, now: Instant) {
        match &mut self.burst {
            Some(burst) => burst.settled = (now + SETTLE).min(burst.began + LONGEST_BURST),
            None => self.begin(now),
        }
    }

    /// The seat came back at `now`: the monitor may have changed meanwhile,
    /// and nothing could look. A burst of its own: a look at once and one
    /// when it settles.
    pub(super) fn seat_back(&mut self, now: Instant) {
        self.begin(now);
    }

    fn begin(&mut self, now: Instant) {
        self.look_now = Some(now);
        self.burst = Some(Burst {
            began: now,
            settled: now + SETTLE,
        });
    }

    /// When the next look is due.
    pub(super) fn look_at(&self) -> Option<Instant> {
        [self.look_now, self.burst.as_ref().map(|b| b.settled)]
            .into_iter()
            .flatten()
            .min()
    }

    /// Whether to look `now`, and whether it is the look of a settled burst
    /// ([`Settled`]). A look due without the seat is dropped, since nothing
    /// can look then: its return asks for one ([`Self::seat_back`]).
    pub(super) fn due(&mut self, now: Instant, seat_active: bool) -> Option<Settled> {
        let at_once = self.look_now.take_if(|at| *at <= now).is_some();
        let settled = self.burst.take_if(|b| b.settled <= now).is_some();
        if !seat_active || !(at_once || settled) {
            return None;
        }
        Some(Settled(settled))
    }

    /// What `look` means for the screen. A monitor that is not the one the
    /// screen was made for is acted on only once the burst `settled`: a look
    /// at once may come before its description (EDID) is readable, and its
    /// modes would make a screen of the wrong size. A link that reads BAD is
    /// trained again once, until a look reads it good.
    pub(super) fn looked<F>(&mut self, look: Look<F>, settled: Settled) -> Change<F> {
        let Some((output, found)) = look.found else {
            return if !std::mem::replace(&mut self.dark, true) {
                Change::Gone
            } else {
                Change::Nothing
            };
        };
        if self.driven.as_ref() != Some(&output) {
            return if settled.0 {
                Change::New(output, found)
            } else {
                Change::Nothing
            };
        }
        if !look.link_bad {
            self.relinked = false;
        }
        let back = std::mem::replace(&mut self.dark, false);
        if back || (look.link_bad && !self.relinked) {
            self.relinked = look.link_bad;
            return Change::Back(found);
        }
        Change::Nothing
    }
}

/// Whether a look is that of a settled burst ([`Monitor::due`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Settled(pub(super) bool);

#[cfg(test)]
mod tests {
    use super::*;

    fn dp(size: (u32, u32)) -> Output {
        Output {
            connector: "DP-1".into(),
            size,
            refresh_mhz: 60_000,
            size_mm: Some((600, 340)),
        }
    }

    fn look(found: Option<Output>) -> Look<()> {
        Look {
            found: found.map(|o| (o, ())),
            link_bad: false,
        }
    }

    fn driving() -> Monitor {
        let mut monitor = Monitor::default();
        monitor.drives(dp((2560, 1440)));
        monitor
    }

    const SETTLED: Settled = Settled(true);
    const AT_ONCE: Settled = Settled(false);

    #[test]
    fn off_then_on_goes_dark_then_sets_the_mode_again() {
        let mut monitor = driving();
        assert_eq!(
            monitor.looked(look(Some(dp((2560, 1440)))), SETTLED),
            Change::Nothing
        );
        assert_eq!(monitor.looked(look(None), SETTLED), Change::Gone);
        assert_eq!(monitor.looked(look(None), SETTLED), Change::Nothing, "once");
        assert_eq!(
            monitor.looked(look(Some(dp((2560, 1440)))), SETTLED),
            Change::Back(())
        );
        assert_eq!(
            monitor.looked(look(Some(dp((2560, 1440)))), SETTLED),
            Change::Nothing
        );
    }

    #[test]
    fn a_failed_link_sets_the_mode_again_while_connected() {
        let mut monitor = driving();
        let bad = Look {
            found: Some((dp((2560, 1440)), ())),
            link_bad: true,
        };
        assert_eq!(monitor.looked(bad, SETTLED), Change::Back(()));
    }

    #[test]
    fn another_mode_or_monitor_makes_the_screen_anew() {
        let mut monitor = driving();
        assert_eq!(monitor.looked(look(None), SETTLED), Change::Gone);
        let smaller = dp((1920, 1080));
        assert_eq!(
            monitor.looked(look(Some(smaller.clone())), SETTLED),
            Change::New(smaller.clone(), ())
        );
        monitor.drives(smaller.clone());
        assert_eq!(
            monitor.looked(look(Some(smaller)), SETTLED),
            Change::Nothing
        );
        let hdmi = Output {
            connector: "HDMI-A-1".into(),
            ..dp((1920, 1080))
        };
        assert_eq!(
            monitor.looked(look(Some(hdmi.clone())), SETTLED),
            Change::New(hdmi, ()),
            "while lit, too"
        );
    }

    #[test]
    fn a_monitor_the_screen_cannot_use_is_tried_at_the_next_look() {
        let mut monitor = driving();
        let big = dp((7680, 4320));
        assert_eq!(
            monitor.looked(look(Some(big.clone())), SETTLED),
            Change::New(big.clone(), ())
        );
        let previous = monitor.drives(big.clone());
        monitor.not_driven(previous);
        assert!(!monitor.lit());
        assert_eq!(
            monitor.looked(look(Some(big.clone())), SETTLED),
            Change::New(big, ()),
            "tried again, as another monitor still"
        );
        assert_eq!(
            monitor.looked(look(None), SETTLED),
            Change::Nothing,
            "dark already"
        );
        assert_eq!(
            monitor.looked(look(Some(dp((2560, 1440)))), SETTLED),
            Change::Back(()),
            "the old one plugged back"
        );
    }

    #[test]
    fn another_monitor_is_taken_only_once_its_burst_settled() {
        let mut monitor = driving();
        assert_eq!(monitor.looked(look(None), AT_ONCE), Change::Gone);
        let early = dp((1024, 768));
        assert_eq!(
            monitor.looked(look(Some(early)), AT_ONCE),
            Change::Nothing,
            "its description may not be readable yet"
        );
        let real = dp((3840, 2160));
        assert_eq!(
            monitor.looked(look(Some(real.clone())), SETTLED),
            Change::New(real, ())
        );
        let mut monitor = driving();
        monitor.looked(look(None), AT_ONCE);
        assert_eq!(
            monitor.looked(look(Some(dp((2560, 1440)))), AT_ONCE),
            Change::Back(()),
            "the same monitor comes back at once"
        );
    }

    #[test]
    fn a_link_that_stays_bad_is_trained_again_once() {
        let mut monitor = driving();
        let bad = || Look {
            found: Some((dp((2560, 1440)), ())),
            link_bad: true,
        };
        assert_eq!(monitor.looked(bad(), SETTLED), Change::Back(()));
        for _ in 0..100 {
            assert_eq!(monitor.looked(bad(), SETTLED), Change::Nothing);
        }
        monitor.looked(look(Some(dp((2560, 1440)))), SETTLED);
        assert_eq!(
            monitor.looked(bad(), SETTLED),
            Change::Back(()),
            "once good"
        );
    }

    #[test]
    fn a_burst_looks_at_once_and_once_more_when_it_settles() {
        let now = Instant::now();
        let mut monitor = driving();
        assert_eq!(monitor.look_at(), None, "the loop sleeps");
        monitor.changed(now);
        assert_eq!(monitor.look_at(), Some(now));
        assert_eq!(monitor.due(now, true), Some(AT_ONCE));
        let ms = Duration::from_millis;
        monitor.changed(now + ms(100));
        assert_eq!(monitor.look_at(), Some(now + ms(100) + SETTLE));
        assert_eq!(monitor.due(now + ms(100), true), None);
        assert_eq!(monitor.due(now + ms(100) + SETTLE, true), Some(SETTLED));
        assert_eq!(monitor.look_at(), None, "the burst is over");
        monitor.changed(now + ms(1000));
        assert_eq!(
            monitor.due(now + ms(1000), true),
            Some(AT_ONCE),
            "a new burst looks at once"
        );
    }

    #[test]
    fn a_storm_of_events_looks_at_most_twice_a_second() {
        let start = Instant::now();
        let mut monitor = driving();
        let mut looks = 0;
        for tick in 0..10_000u64 {
            let now = start + Duration::from_micros(tick * 1000);
            monitor.changed(now);
            if monitor.due(now, true).is_some() {
                looks += 1;
            }
        }
        assert!((19..=21).contains(&looks), "{looks} looks in ten seconds");
    }

    #[test]
    fn without_the_seat_nothing_looks_and_its_return_does() {
        let now = Instant::now();
        let mut monitor = driving();
        monitor.changed(now);
        assert_eq!(monitor.due(now + SETTLE, false), None);
        assert_eq!(monitor.look_at(), None, "the loop may sleep");
        let back = now + SETTLE * 10;
        monitor.seat_back(back);
        assert_eq!(monitor.due(back, true), Some(AT_ONCE));
        assert_eq!(
            monitor.due(back + SETTLE, true),
            Some(SETTLED),
            "and settled"
        );
    }
}
