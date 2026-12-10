// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The recent log, kept for the Debug mode's Log tab (A28h).
//!
//! A tracing layer installed beside the session log's writer keeps the last
//! [`CAPACITY`] events in a ring: every event at INFO and above (the session
//! log has them anyway), and DEBUG from Livspeil's own crates only while the
//! Debug mode is open ([`LogRing::set_detail`]). Every thread logs through
//! it, the Floor's included. Each message is cut to [`LINE`] characters;
//! the oldest line goes when the ring is full. Closed, the mode costs one
//! relaxed atomic load per DEBUG event from a Livspeil crate.

use std::collections::VecDeque;
use std::fmt::{self, Write as _};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use livspeil_inspect::{Inspect, Inspector};
use tracing::field::{Field, Visit};
use tracing::subscriber::Interest;
use tracing::{Event, Level, Metadata, Subscriber};
use tracing_subscriber::layer::{Context, Filter, Layer};

/// Lines kept.
pub const CAPACITY: usize = 512;
/// Characters kept of a line's message and fields.
pub const LINE: usize = 400;
/// The targets whose DEBUG lines are kept while the mode is open.
const OWN: &str = "livspeil";

/// One logged event.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Line {
    /// When, in milliseconds since the Unix epoch.
    pub at_ms: u64,
    /// Its level.
    pub level: Level,
    /// Its target (the module that logged it).
    pub target: &'static str,
    /// Its message, then its fields as `name=value`.
    pub text: String,
}

#[derive(Debug, Default)]
struct Inner {
    lines: Mutex<VecDeque<Line>>,
    /// Lines pushed out by newer ones.
    dropped: AtomicU64,
    /// DEBUG from Livspeil's crates is kept.
    detail: AtomicBool,
}

/// The ring, shared by the layer that fills it and the report that reads it.
#[derive(Clone, Debug, Default)]
pub struct LogRing(Arc<Inner>);

/// The ring the process log feeds, once [`LogRing::layer`] was installed.
static INSTALLED: OnceLock<LogRing> = OnceLock::new();

impl LogRing {
    /// A new, empty ring.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// The process's ring, if the process log feeds one.
    #[must_use]
    pub fn installed() -> Option<LogRing> {
        INSTALLED.get().cloned()
    }

    /// A layer feeding this ring, to install with the process log; the
    /// first one installed becomes [`LogRing::installed`].
    pub fn layer<S>(&self) -> impl Layer<S> + use<S>
    where
        S: Subscriber + for<'span> tracing_subscriber::registry::LookupSpan<'span>,
    {
        let _ = INSTALLED.set(self.clone());
        Feed(self.clone()).with_filter(Keep(self.clone()))
    }

    /// Keep DEBUG lines from Livspeil's crates (while the Debug mode is
    /// open), or stop.
    pub fn set_detail(&self, on: bool) {
        self.0.detail.store(on, Ordering::Relaxed);
    }

    /// The lines kept, oldest first, and how many older ones were dropped.
    #[must_use]
    pub fn lines(&self) -> (Vec<Line>, u64) {
        let lines = self.0.lines.lock().unwrap_or_else(PoisonError::into_inner);
        (
            lines.iter().cloned().collect(),
            self.0.dropped.load(Ordering::Relaxed),
        )
    }

    fn push(&self, line: Line) {
        let mut lines = self.0.lines.lock().unwrap_or_else(PoisonError::into_inner);
        if lines.len() == CAPACITY {
            lines.pop_front();
            self.0.dropped.fetch_add(1, Ordering::Relaxed);
        }
        lines.push_back(line);
    }
}

/// Which events the ring keeps. INFO and above always; DEBUG from
/// Livspeil's crates is asked per event (its answer changes with the mode),
/// so it is never cached as on or off; the rest never.
struct Keep(LogRing);

fn own(meta: &Metadata<'_>) -> bool {
    meta.target().starts_with(OWN)
}

impl<S> Filter<S> for Keep {
    fn enabled(&self, meta: &Metadata<'_>, _: &Context<'_, S>) -> bool {
        *meta.level() <= Level::INFO
            || (*meta.level() == Level::DEBUG
                && own(meta)
                && self.0.0.detail.load(Ordering::Relaxed))
    }

    fn callsite_enabled(&self, meta: &'static Metadata<'static>) -> Interest {
        if *meta.level() <= Level::INFO {
            Interest::always()
        } else if *meta.level() == Level::DEBUG && own(meta) {
            Interest::sometimes()
        } else {
            Interest::never()
        }
    }

    fn max_level_hint(&self) -> Option<tracing::level_filters::LevelFilter> {
        Some(tracing::level_filters::LevelFilter::DEBUG)
    }
}

/// Writes each kept event into the ring.
struct Feed(LogRing);

impl<S: Subscriber> Layer<S> for Feed {
    fn on_event(&self, event: &Event<'_>, _: Context<'_, S>) {
        let meta = event.metadata();
        let mut text = Text(String::new());
        event.record(&mut text);
        let at_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX));
        self.0.push(Line {
            at_ms,
            level: *meta.level(),
            target: meta.target(),
            text: text.0,
        });
    }
}

/// An event's message, then its fields, cut to [`LINE`] characters.
struct Text(String);

impl Text {
    fn add(&mut self, field: &Field, value: &dyn fmt::Debug) {
        if self.0.chars().count() >= LINE {
            return;
        }
        if field.name() == "message" {
            let message = format!("{value:?}");
            self.0.insert_str(0, &message);
        } else {
            let _ = write!(self.0, " {}={value:?}", field.name());
        }
        if let Some((cut, _)) = self.0.char_indices().nth(LINE) {
            self.0.truncate(cut);
            self.0.push('…');
        }
    }
}

impl Visit for Text {
    fn record_debug(&mut self, field: &Field, value: &dyn fmt::Debug) {
        self.add(field, value);
    }

    fn record_str(&mut self, field: &Field, value: &str) {
        // Strings without the quotes Debug adds.
        self.add(field, &format_args!("{value}"));
    }
}

/// The Debug mode's Log tab: the newest lines first.
#[derive(Clone, Debug)]
pub struct LogReport(pub LogRing);

/// `at_ms` as the time of day in UTC (the session log's stamps).
fn time_of_day(at_ms: u64) -> String {
    let ms = at_ms % 1000;
    let s = (at_ms / 1000) % 86_400;
    format!("{:02}:{:02}:{:02}.{ms:03}", s / 3600, (s / 60) % 60, s % 60)
}

impl Inspect for LogReport {
    fn inspect(&self, out: &mut Inspector<'_>) {
        let (lines, dropped) = self.0.lines();
        if dropped > 0 {
            out.row("older lines dropped", dropped);
        }
        for line in lines.iter().rev() {
            let target = line.target.rsplit("::").next().unwrap_or(line.target);
            out.row(
                &format!("{} {} {target}", time_of_day(line.at_ms), line.level),
                &line.text,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tracing_subscriber::layer::SubscriberExt;

    fn texts(ring: &LogRing) -> Vec<String> {
        ring.lines().0.into_iter().map(|l| l.text).collect()
    }

    #[test]
    fn info_always_own_debug_only_in_detail_and_the_ring_is_bounded() {
        let ring = LogRing::new();
        let subscriber = tracing_subscriber::registry().with(ring.layer());
        tracing::subscriber::with_default(subscriber, || {
            tracing::info!(target: "livspeil_ring_test", window = 3, "opened");
            tracing::debug!(target: "livspeil_ring_test", "hidden");
            tracing::debug!(target: "smithay_ring_test", "never");
            ring.set_detail(true);
            tracing::debug!(target: "livspeil_ring_test", "shown");
            tracing::debug!(target: "smithay_ring_test", "never");
            tracing::trace!(target: "livspeil_ring_test", "never");
            ring.set_detail(false);
            tracing::debug!(target: "livspeil_ring_test", "hidden again");
        });
        assert_eq!(texts(&ring), ["opened window=3", "shown"]);

        let ring = LogRing::new();
        let subscriber = tracing_subscriber::registry().with(ring.layer());
        tracing::subscriber::with_default(subscriber, || {
            for i in 0..CAPACITY + 5 {
                tracing::warn!(target: "livspeil_ring_test", "line {i}");
            }
            tracing::warn!(target: "livspeil_ring_test", "{}", "x".repeat(LINE * 2));
        });
        let (lines, dropped) = ring.lines();
        assert_eq!(lines.len(), CAPACITY);
        assert_eq!(dropped, 6);
        assert_eq!(lines[0].text, "line 6", "the oldest went first");
        let long = &lines[CAPACITY - 1].text;
        assert_eq!(long.chars().count(), LINE + 1, "cut, with an ellipsis");
    }

    #[test]
    fn the_report_shows_the_newest_first_with_its_time_and_level() {
        let ring = LogRing::new();
        ring.push(Line {
            at_ms: 3_723_004,
            level: Level::INFO,
            target: "livspeil_live::mode",
            text: "mode changed".to_owned(),
        });
        ring.push(Line {
            at_ms: 3_723_005,
            level: Level::WARN,
            target: "livspeil_floor::server",
            text: "late".to_owned(),
        });
        let shown = livspeil_inspect::Inspection::of(&LogReport(ring));
        let rows: Vec<_> = shown
            .rows()
            .iter()
            .map(|r| (r.label.as_str(), r.value.as_str()))
            .collect();
        assert_eq!(
            rows,
            [
                ("01:02:03.005 WARN server", "late"),
                ("01:02:03.004 INFO mode", "mode changed")
            ]
        );
    }
}
