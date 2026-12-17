// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Diagnostics the session host keeps about input and the screen: the
//! input-to-present latency of the events a vblank showed the result of, and
//! the vblank sequence gaps of one output epoch. Both are bounded. They are
//! logged when the session ends and read by the Debug mode's Timing tab and
//! timeline (`timing`, `host::draw`); neither feeds a decision.

use std::collections::VecDeque;
use std::time::Duration;

/// Input events that can wait for a later vblank before their latency is
/// observed. A malicious or malfunctioning seat must not grow this queue
/// without bound while the output is paused.
pub(super) const MAX_PENDING_INPUTS: usize = 256;
/// Input-to-present samples retained for percentile diagnostics. This is a
/// ring, not a growing history: long-lived sessions keep bounded memory.
const MAX_INPUT_LATENCY_SAMPLES: usize = 1024;

#[derive(Debug, Default)]
pub(super) struct InputLatency {
    samples: Vec<Duration>,
    next: usize,
    pub(super) total: u64,
    dropped: u64,
}

impl InputLatency {
    pub(super) fn record(&mut self, latency: Duration) {
        self.total = self.total.saturating_add(1);
        if self.samples.len() < MAX_INPUT_LATENCY_SAMPLES {
            self.samples.push(latency);
            return;
        }
        self.samples[self.next] = latency;
        self.next = (self.next + 1) % MAX_INPUT_LATENCY_SAMPLES;
        self.dropped = self.dropped.saturating_add(1);
    }

    pub(super) fn summary(&self) -> Option<(Duration, Duration, Duration, Duration)> {
        if self.samples.is_empty() {
            return None;
        }
        let mut samples = self.samples.clone();
        samples.sort_unstable();
        let percentile = |numerator: usize| {
            let rank = (samples.len() * numerator)
                .div_ceil(100)
                .clamp(1, samples.len());
            samples[rank - 1]
        };
        Some((
            percentile(50),
            percentile(95),
            percentile(99),
            samples[samples.len() - 1],
        ))
    }

    /// Attribute every queued input at or before `presented_at` to the first
    /// vblank that could show its result. Future-dated events remain queued;
    /// they can occur when the input and DRM event queues are dispatched in
    /// different batches.
    pub(super) fn record_until(
        &mut self,
        pending: &mut VecDeque<Duration>,
        presented_at: Duration,
    ) {
        while pending
            .front()
            .is_some_and(|input_at| *input_at <= presented_at)
        {
            let Some(input_at) = pending.pop_front() else {
                break;
            };
            self.record(presented_at.saturating_sub(input_at));
        }
    }

    pub(super) fn log(&self, session_id: u64) {
        let Some((p50, p95, p99, max)) = self.summary() else {
            return;
        };
        tracing::info!(
            session_id,
            samples = self.samples.len(),
            events = self.total,
            ring_replacements = self.dropped,
            p50_ns = p50.as_nanos(),
            p95_ns = p95.as_nanos(),
            p99_ns = p99.as_nanos(),
            max_ns = max.as_nanos(),
            "session input-to-present latency"
        );
    }
}

/// Vblank sequence observations for one output epoch.
///
/// DRM's sequence is a wrapping counter. A forward gap is evidence that one
/// or more refresh events were missed by the host; a large backwards-looking
/// delta is an old event arriving after a newer one and is ignored. Sequence
/// zero means the backend has no counter, so it is reported separately.
#[derive(Debug, Default)]
pub(super) struct VblankStats {
    screen: Option<u64>,
    last_sequence: Option<u32>,
    pub(super) shown: u64,
    pub(super) missed: u64,
    pub(super) without_sequence: u64,
}

impl VblankStats {
    fn reset_for(&mut self, screen: u64) {
        self.screen = Some(screen);
        self.last_sequence = None;
    }

    pub(super) fn record(&mut self, screen: u64, sequence: u32) {
        if self.screen != Some(screen) {
            self.reset_for(screen);
        }
        if sequence == 0 {
            self.without_sequence = self.without_sequence.saturating_add(1);
            return;
        }
        if let Some(last) = self.last_sequence {
            let delta = sequence.wrapping_sub(last);
            // A delta in the upper half of the wrapping range is an older
            // event, not billions of missed refreshes.
            if delta == 0 || delta > u32::MAX / 2 {
                return;
            }
            self.missed = self.missed.saturating_add(u64::from(delta - 1));
        }
        self.last_sequence = Some(sequence);
        self.shown = self.shown.saturating_add(1);
    }

    pub(super) fn log(&self, session_id: u64) {
        tracing::info!(
            session_id,
            screen = self.screen,
            shown = self.shown,
            missed_vblanks = self.missed,
            events_without_sequence = self.without_sequence,
            "session vblank statistics"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn input_latency_percentiles_use_a_bounded_ring() {
        let mut latency = InputLatency::default();
        for milliseconds in 1..=MAX_INPUT_LATENCY_SAMPLES {
            latency.record(Duration::from_millis(milliseconds as u64));
        }
        latency.record(Duration::from_secs(10));
        assert_eq!(latency.samples.len(), MAX_INPUT_LATENCY_SAMPLES);
        assert_eq!(latency.total, (MAX_INPUT_LATENCY_SAMPLES + 1) as u64);
        assert_eq!(latency.dropped, 1);
        let (p50, p95, p99, max) = latency.summary().expect("samples");
        assert_eq!(p50, Duration::from_millis(513));
        assert_eq!(p95, Duration::from_millis(974));
        assert_eq!(p99, Duration::from_millis(1015));
        assert_eq!(max, Duration::from_secs(10));
    }

    #[test]
    fn input_latency_keeps_future_events_for_the_next_vblank() {
        let mut latency = InputLatency::default();
        let mut pending = VecDeque::from([
            Duration::from_millis(10),
            Duration::from_millis(30),
            Duration::from_millis(50),
        ]);
        latency.record_until(&mut pending, Duration::from_millis(40));
        assert_eq!(pending, VecDeque::from([Duration::from_millis(50)]));
        assert_eq!(latency.total, 2);
        let (p50, p95, p99, max) = latency.summary().expect("samples");
        assert_eq!(p50, Duration::from_millis(10));
        assert_eq!(p95, Duration::from_millis(30));
        assert_eq!(p99, Duration::from_millis(30));
        assert_eq!(max, Duration::from_millis(30));
    }

    #[test]
    fn vblank_stats_count_forward_gaps_and_ignore_old_events() {
        let mut stats = VblankStats::default();
        stats.record(7, 10);
        stats.record(7, 11);
        stats.record(7, 15);
        stats.record(7, 13);
        stats.record(7, 0);
        stats.record(7, 16);
        assert_eq!(stats.shown, 4);
        assert_eq!(stats.missed, 3);
        assert_eq!(stats.without_sequence, 1);
    }

    #[test]
    fn vblank_stats_handle_counter_wrap_and_screen_epochs() {
        let mut stats = VblankStats::default();
        stats.record(7, u32::MAX);
        stats.record(7, 1);
        assert_eq!(stats.missed, 1);

        stats.record(8, 42);
        assert_eq!(stats.screen, Some(8));
        assert_eq!(stats.last_sequence, Some(42));
        assert_eq!(stats.missed, 1);
    }
}
