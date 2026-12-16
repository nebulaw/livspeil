// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The Debug mode's Timing tab on the seat (A28g): the frame and
//! presentation facts the session host keeps anyway (and logs when it
//! ends), read live: frames drawn, the refresh interval, direct scanout and
//! variable refresh, the frame in flight, vblanks shown and missed, the
//! presentation ledger and input-to-present latency. Answered at the
//! host's next frame when asked ([`crate::mode::HostReport`]).

use livspeil_inspect::{Inspect, Inspector};

use super::State;
use livspeil_ui_compositor::OutputController;

/// The host's timing facts, borrowed for one answer.
pub(super) struct Timing<'a> {
    pub(super) st: &'a State,
    pub(super) presenter: &'a OutputController,
}

fn ms(d: std::time::Duration) -> String {
    format!("{:.2} ms", d.as_secs_f64() * 1000.0)
}

impl Inspect for Timing<'_> {
    fn inspect(&self, out: &mut Inspector<'_>) {
        let st = self.st;
        let interval = st.scheduler.interval();
        let hz = if interval.is_zero() {
            0.0
        } else {
            1.0 / interval.as_secs_f64()
        };
        out.row("frames drawn", st.frames)
            .row("refresh", format!("{} ({hz:.1} Hz)", ms(interval)))
            .row("direct scanout", st.direct)
            .row("variable refresh", st.vrr)
            .row(
                "frame in flight",
                self.presenter.in_flight().unwrap_or(false),
            );
        let v = &st.vblank;
        out.section("vblanks", "", None, |out| {
            out.row("shown", v.shown)
                .row("missed", v.missed)
                .row("without a sequence", v.without_sequence);
        });
        let p = st.pending_presentations.stats();
        out.section("presentations", "", None, |out| {
            out.row("submitted", p.submitted)
                .row("shown", p.shown)
                .row("released", p.released)
                .row("replaced", p.replaced)
                .row("pending", st.pending_presentations.pending_len())
                .row(
                    "bookkeeping errors",
                    st.pending_presentations.bookkeeping_errors,
                );
        });
        let trace = st.pending_presentations.trace_stats();
        out.section("frame trace", "", None, |out| {
            out.row("started", trace.started)
                .row("shown", trace.shown)
                .row("released", trace.released)
                .row("dropped", trace.dropped)
                .row("evicted", trace.evicted)
                .row("open", st.pending_presentations.trace.open_len())
                .row("completed", st.pending_presentations.trace.completed_len());
        });
        let latency = &st.input_latency;
        out.section(
            "input to present",
            latency.total,
            None,
            |out| match latency.summary() {
                Some((p50, p95, p99, max)) => {
                    out.row("median", ms(p50))
                        .row("95th percentile", ms(p95))
                        .row("99th percentile", ms(p99))
                        .row("longest", ms(max));
                }
                None => {
                    out.row("samples", "none yet");
                }
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nested::server::{Server, ServerOptions};
    use livspeil_inspect::Inspection;
    use livspeil_ui_layout::Size;
    use std::time::Duration;

    #[test]
    fn the_timing_report_reads_the_hosts_own_counters() {
        let (server, _rx) = Server::start(
            ServerOptions {
                listen: false,
                xwayland: false,
                ..ServerOptions::default()
            },
            || {},
        )
        .expect("a Floor without a socket");
        let mut st = State::new(
            server.sender(),
            Size::new(800.0, 600.0),
            crate::seat::SeatOptions::default(),
            1,
        );
        st.frames = 42;
        st.vblank.shown = 40;
        st.vblank.missed = 2;
        st.input_latency.record(Duration::from_millis(8));
        st.input_latency.total = 1;
        let shown = Inspection::of(&Timing {
            st: &st,
            presenter: &OutputController::standard(),
        });
        let value = |label: &str| {
            shown
                .rows()
                .iter()
                .find(|r| r.label == label)
                .map(|r| r.value.clone())
                .unwrap_or_else(|| panic!("{label}: {:#?}", shown.rows()))
        };
        assert_eq!(value("frames drawn"), "42");
        assert_eq!(value("refresh"), "16.67 ms (60.0 Hz)");
        assert_eq!(value("missed"), "2");
        assert_eq!(value("median"), "8.00 ms");
    }
}
