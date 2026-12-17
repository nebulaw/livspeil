// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The host adapter for the headless output-content ledger and frame trace.
//!
//! [`ContentLedger`] owns the exact target-to-content identity and its
//! terminal transitions, and every submission carries the trace id of its
//! frame, so [`FrameTrace`] ends together with it through one pair of
//! helpers (`close_released`, `close_shown`). This adapter only translates
//! the Floor-facing window type and keeps the host's sampled identity log at
//! the platform boundary: it holds no second map of what the ledger knows.
//! A frame's content is built once, by [`PresentationLedger::begin`], and
//! every later stage reads that same shared slice.

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use livspeil_floor::server::{PresentedWindow, WindowId};
use livspeil_floor::session::Frame;
use livspeil_ui_compositor::{
    ContentId, ContentLedger, DropReason, FrameState, FrameTrace, LedgerError, LedgerStats, NodeId,
    OutputTarget, PresentedContent, ReleaseReason, Route, Submission, TraceError, TraceFrameId,
    TraceStats,
};

#[derive(Debug)]
pub(super) struct PresentationLedger {
    pub(super) inner: ContentLedger,
    pub(super) trace: FrameTrace,
    session_id: u64,
    trace_counts: HashMap<WindowId, u64>,
    trace_suppressed: u64,
}

#[derive(Debug)]
pub(super) enum PresentationLedgerError {
    Ledger(LedgerError),
    Trace(TraceError),
}

impl std::fmt::Display for PresentationLedgerError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Ledger(error) => write!(f, "content ledger: {error}"),
            Self::Trace(error) => write!(f, "frame trace: {error}"),
        }
    }
}

impl std::error::Error for PresentationLedgerError {}

impl From<LedgerError> for PresentationLedgerError {
    fn from(error: LedgerError) -> Self {
        Self::Ledger(error)
    }
}

impl From<TraceError> for PresentationLedgerError {
    fn from(error: TraceError) -> Self {
        Self::Trace(error)
    }
}

/// A bounded trace must not let a client create unbounded diagnostic state by
/// opening windows forever. The first few events and powers of two retain
/// useful evidence without making logs proportional to frame rate.
const MAX_PRESENTATION_TRACE_WINDOWS: usize = 4096;

/// Whether the `count`th event of a kind is logged: the first few, then each
/// power of two, so a storm costs a logarithmic number of lines.
pub(super) fn sampled(count: u64) -> bool {
    count <= 4 || count.is_power_of_two()
}

impl Default for PresentationLedger {
    fn default() -> Self {
        Self::new(0)
    }
}

/// The Floor-facing windows of a frame's content, in surface order.
fn windows_of(content: &[PresentedContent]) -> impl Iterator<Item = PresentedWindow> + '_ {
    content.iter().map(|content| PresentedWindow {
        window: WindowId(content.surface.0),
        generation: content.generation,
        zero_copy: content.zero_copy,
    })
}

impl PresentationLedger {
    pub(super) fn new(session_id: u64) -> Self {
        Self {
            inner: ContentLedger::new(),
            trace: FrameTrace::new(),
            session_id,
            trace_counts: HashMap::new(),
            trace_suppressed: 0,
        }
    }

    pub(super) fn target(frame: Frame) -> OutputTarget {
        match frame {
            // `SessionScreen` admits at most `MAX_SCANOUT_BUFFERS`, so the
            // fallback is unreachable for a valid output. Keeping this
            // conversion non-panicking makes the adapter safe if that bound
            // changes or a malformed message reaches it.
            Frame::Buffer(id) => OutputTarget::Buffer(u64::try_from(id).unwrap_or(u64::MAX)),
            Frame::Client(id) => OutputTarget::Client(ContentId(id)),
        }
    }

    fn route(frame: Frame) -> Route {
        match frame {
            Frame::Buffer(_) => Route::Composed,
            Frame::Client(_) => Route::Scanout,
        }
    }

    fn frame(target: OutputTarget) -> Frame {
        match target {
            // Targets are produced by `target` above. A failed conversion is
            // only diagnostic metadata; it must not panic during teardown.
            OutputTarget::Buffer(id) => Frame::Buffer(usize::try_from(id).unwrap_or(usize::MAX)),
            OutputTarget::Client(ContentId(id)) => Frame::Client(id),
        }
    }

    fn trace(
        &mut self,
        frame: Frame,
        submission_id: u64,
        window: PresentedWindow,
        outcome: &'static str,
    ) {
        let count = if let Some(count) = self.trace_counts.get_mut(&window.window) {
            *count = count.saturating_add(1);
            *count
        } else if self.trace_counts.len() < MAX_PRESENTATION_TRACE_WINDOWS {
            self.trace_counts.insert(window.window, 1);
            1
        } else {
            self.trace_suppressed = self.trace_suppressed.saturating_add(1);
            return;
        };
        if sampled(count) {
            tracing::debug!(
                session_id = self.session_id,
                ?frame,
                submission_id,
                window = window.window.0,
                generation = window.generation,
                zero_copy = window.zero_copy,
                event = outcome,
                sample = count,
                "presentation identity"
            );
        }
    }

    fn trace_submission(&mut self, frame: Frame, submission: &Submission, outcome: &'static str) {
        for window in windows_of(&submission.content) {
            self.trace(frame, submission.id.0, window, outcome);
        }
    }

    /// Return terminal identities that no longer have a live path to an
    /// output. A retained generation may be present in multiple submissions
    /// or unsubmitted traces, so ending one path alone is not sufficient.
    fn unreferenced_terminal_identities(
        &self,
        candidates: impl IntoIterator<Item = PresentedWindow>,
    ) -> Vec<PresentedWindow> {
        let mut referenced = HashSet::new();
        for content in self
            .inner
            .pending_submissions()
            .flat_map(|submission| submission.content.iter())
            .chain(self.trace.open().flat_map(|record| record.content.iter()))
        {
            referenced.insert((content.surface.0, content.generation));
        }

        let mut terminal: Vec<_> = candidates
            .into_iter()
            .filter(|window| !referenced.contains(&(window.window.0, window.generation)))
            .collect();
        terminal.sort_by_key(|window| (window.window, window.generation, window.zero_copy));
        terminal.dedup_by_key(|window| (window.window, window.generation));
        terminal
    }

    /// The identity of a frame's windows as the trace and the content ledger
    /// store it: ordered by surface, whatever order the caller has (the
    /// visible list is in stacking order). The only builder: a frame's
    /// content is made here once, and every later stage reads the trace's
    /// shared slice.
    fn content(windows: &[PresentedWindow]) -> Vec<PresentedContent> {
        windows
            .iter()
            .copied()
            .map(|window| PresentedContent {
                surface: NodeId(window.window.0),
                generation: window.generation,
                zero_copy: window.zero_copy,
            })
            .collect()
    }

    /// Open a frame's trace. When the open bound was reached, the oldest
    /// record that never reached an output is dropped to make room; the
    /// identities nothing else references any more come back to be reported.
    pub(super) fn begin(
        &mut self,
        windows: &[PresentedWindow],
        at: Duration,
    ) -> Result<(TraceFrameId, Vec<PresentedWindow>), PresentationLedgerError> {
        let begun = self.trace.begin(at, Self::content(windows))?;
        let discarded = begun.evicted.map_or_else(Vec::new, |record| {
            self.unreferenced_terminal_identities(windows_of(&record.content))
        });
        Ok((begun.id, discarded))
    }

    pub(super) fn ready(
        &mut self,
        id: TraceFrameId,
        at: Duration,
    ) -> Result<(), PresentationLedgerError> {
        Ok(self.trace.ready(id, at)?)
    }

    /// End the trace of a frame that never reached an output.
    pub(super) fn dropped(
        &mut self,
        id: TraceFrameId,
        at: Duration,
        reason: DropReason,
    ) -> Result<Vec<PresentedWindow>, PresentationLedgerError> {
        let content = self
            .trace
            .content_of(id)
            .ok_or(TraceError::UnknownFrame(id))?;
        self.trace.dropped(id, at, reason)?;
        Ok(self.unreferenced_terminal_identities(windows_of(&content)))
    }

    /// Record that the frame traced as `trace_id` reached output `frame`.
    /// What it replaced on that target is released and closed with it, and
    /// the identities nothing references any more come back.
    pub(super) fn submit(
        &mut self,
        frame: Frame,
        trace_id: TraceFrameId,
        at: Duration,
    ) -> Result<Vec<PresentedWindow>, PresentationLedgerError> {
        let target = Self::target(frame);
        let route = Self::route(frame);
        let record = self
            .trace
            .open()
            .find(|record| record.id == trace_id)
            .ok_or(TraceError::UnknownFrame(trace_id))?;
        if record.state != FrameState::Open || record.ready_at.is_none() {
            return Err(TraceError::InvalidTransition {
                frame: trace_id,
                state: record.state,
                operation: "submitted",
            }
            .into());
        }
        let content = record.content.clone();
        let result = self.inner.submit(target, route, content, Some(trace_id))?;

        if let Err(error) = self.trace.submitted(
            trace_id,
            result.submission.id,
            result.submission.target,
            result.submission.route,
            at,
        ) {
            // The trace was opened and readied by this adapter immediately
            // before submit, so this is defensive recovery for an invariant
            // violation rather than a normal renderer path. Remove the
            // accepted target and terminate the trace before reporting it.
            let _ = self.inner.released(result.submission.target);
            let _ = self.trace.dropped(trace_id, at, DropReason::RenderFailure);
            return Err(error.into());
        }
        let mut discarded = Vec::new();
        if let Some(replaced) = result.replaced.as_ref() {
            self.trace.close_released(replaced, at)?;
            self.trace_submission(frame, &replaced.submission, "replaced-before-release");
            discarded.extend(windows_of(&replaced.submission.content));
        }
        self.trace_submission(frame, &result.submission, "submitted");
        Ok(self.unreferenced_terminal_identities(discarded))
    }

    /// The output showed `frame`: its windows, or `None` when nothing was
    /// pending on that target.
    pub(super) fn take(
        &mut self,
        frame: Frame,
        presented_at: Option<Duration>,
        sequence: Option<u64>,
        at: Duration,
    ) -> Result<Option<Vec<PresentedWindow>>, PresentationLedgerError> {
        let Some(shown) = self
            .inner
            .shown(Self::target(frame), presented_at, sequence)
        else {
            return Ok(None);
        };
        self.trace.close_shown(&shown, at)?;
        self.trace_submission(frame, &shown.submission, "shown");
        Ok(Some(windows_of(&shown.submission.content).collect()))
    }

    /// The output let go of `frame` without showing it.
    pub(super) fn remove(
        &mut self,
        frame: Frame,
        at: Duration,
        reason: ReleaseReason,
    ) -> Result<Vec<PresentedWindow>, PresentationLedgerError> {
        let Some(released) = self.inner.released_as(Self::target(frame), reason) else {
            return Ok(Vec::new());
        };
        self.trace.close_released(&released, at)?;
        self.trace_submission(frame, &released.submission, "released-before-shown");
        Ok(self.unreferenced_terminal_identities(windows_of(&released.submission.content)))
    }

    /// Release every pending target and drop every open trace, at a pause or
    /// an output-epoch reset.
    pub(super) fn clear(
        &mut self,
        at: Duration,
    ) -> Result<Vec<PresentedWindow>, PresentationLedgerError> {
        let mut discarded = Vec::new();
        for released in self.inner.reset() {
            let frame = Self::frame(released.submission.target);
            self.trace.close_released(&released, at)?;
            self.trace_submission(frame, &released.submission, "screen-epoch-reset");
            discarded.extend(windows_of(&released.submission.content));
        }
        let open: Vec<_> = self.trace.open().map(|record| record.id).collect();
        for id in open {
            if let Some(content) = self.trace.content_of(id) {
                discarded.extend(windows_of(&content));
            }
            self.trace.dropped(id, at, DropReason::Reset)?;
        }
        Ok(self.unreferenced_terminal_identities(discarded))
    }

    /// Reset to empty without being able to fail, returning every identity
    /// that was still referenced, once each. The list is taken before
    /// anything is cleared, because [`Self::clear`] empties the content
    /// ledger first and can fail afterwards. When the books are
    /// inconsistent (the reason this is called) the pending state is then
    /// abandoned, because the compositor core must not fail on bookkeeping
    /// (D97).
    pub(super) fn recover(&mut self, at: Duration) -> Vec<PresentedWindow> {
        let at = at.max(self.terminal_time());
        let mut windows: Vec<PresentedWindow> = self
            .inner
            .pending_submissions()
            .flat_map(|submission| windows_of(&submission.content))
            .chain(
                self.trace
                    .open()
                    .flat_map(|record| windows_of(&record.content)),
            )
            .collect();
        windows.sort_by_key(|window| (window.window, window.generation, window.zero_copy));
        windows.dedup_by_key(|window| (window.window, window.generation));
        if self.clear(at).is_err() {
            self.inner = ContentLedger::new();
            self.trace = FrameTrace::new();
        }
        windows
    }

    pub(super) fn terminal_time(&self) -> Duration {
        // Every nonterminal trace exposes the timestamp of its latest
        // lifecycle event: commit, ready, or submitted. Once submitted, a
        // trace remains open until its terminal operation, so `submitted_at`
        // is its latest event. Taking the maximum therefore gives clear()
        // an event time no earlier than any open or pending submission.
        self.trace
            .open()
            .map(|record| {
                record
                    .submitted_at
                    .or(record.ready_at)
                    .unwrap_or(record.committed_at)
            })
            .max()
            .unwrap_or(Duration::ZERO)
    }

    pub(super) fn pending_len(&self) -> usize {
        self.inner.pending_len()
    }

    pub(super) fn stats(&self) -> LedgerStats {
        self.inner.stats()
    }

    pub(super) fn trace_stats(&self) -> TraceStats {
        self.trace.stats()
    }

    pub(super) fn log(&self) {
        let stats = self.stats();
        if stats.submitted == 0 && stats.released == 0 {
            return;
        }
        tracing::info!(
            session_id = self.session_id,
            submitted = stats.submitted,
            shown = stats.shown,
            released = stats.released,
            replaced = stats.replaced,
            trace_windows = self.trace_counts.len(),
            trace_suppressed = self.trace_suppressed,
            pending = self.pending_len(),
            trace_open = self.trace.open_len(),
            trace_completed = self.trace.completed_len(),
            trace_evicted_open = self.trace.stats().evicted_open,
            "session presentation ledger"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use livspeil_ui_compositor::{MAX_OPEN_FRAMES, SubmissionId, shared_content};

    fn screen_event_is_current(current: Option<u64>, event: u64) -> bool {
        super::super::state::screen_event_is_current(current, event)
    }

    fn window(id: u64, generation: u64) -> PresentedWindow {
        PresentedWindow {
            window: WindowId(id),
            generation,
            zero_copy: false,
        }
    }

    fn begin(
        ledger: &mut PresentationLedger,
        windows: &[PresentedWindow],
        at: Duration,
    ) -> TraceFrameId {
        let (id, discarded) = ledger.begin(windows, at).unwrap();
        assert!(discarded.is_empty());
        id
    }

    /// A submission whose trace record does not exist: books that disagree.
    fn orphan(ledger: &mut PresentationLedger, frame: Frame, window: PresentedWindow) {
        let content = shared_content(PresentationLedger::content(&[window])).unwrap();
        ledger
            .inner
            .submit(
                PresentationLedger::target(frame),
                PresentationLedger::route(frame),
                content,
                Some(TraceFrameId(999)),
            )
            .unwrap();
    }

    fn commit(
        ledger: &mut PresentationLedger,
        frame: Frame,
        windows: Vec<PresentedWindow>,
        at: u64,
    ) -> TraceFrameId {
        let committed_at = Duration::from_millis(at);
        let trace_id = begin(ledger, &windows, committed_at);
        ledger.ready(trace_id, committed_at).unwrap();
        ledger
            .submit(frame, trace_id, committed_at + Duration::from_millis(1))
            .unwrap();
        trace_id
    }

    #[test]
    fn stacking_order_does_not_change_the_identity_of_a_frame() {
        // A lower-numbered window raised above a higher one (A61): the
        // visible list is in stacking order, not in window-id order.
        let stacks = [
            vec![window(2, 1), window(1, 1)],
            vec![window(3, 1), window(1, 1), window(2, 1)],
        ];
        for (index, stack) in stacks.into_iter().enumerate() {
            let mut ledger = PresentationLedger::default();
            let at = Duration::from_millis(1);
            let trace = begin(&mut ledger, &stack, at);
            ledger.ready(trace, at).unwrap();
            ledger.submit(Frame::Buffer(index), trace, at).unwrap();
            let shown = ledger
                .take(Frame::Buffer(index), None, None, at)
                .unwrap()
                .unwrap();
            assert_eq!(shown.len(), stack.len());

            let trace = begin(&mut ledger, &stack, at);
            ledger.ready(trace, at).unwrap();
            let discarded = ledger.dropped(trace, at, DropReason::NoBuffer).unwrap();
            assert_eq!(discarded.len(), stack.len());
        }
    }

    #[test]
    fn recovering_inconsistent_books_returns_each_identity_once() {
        let mut ledger = PresentationLedger::default();
        let shared = window(1, 1);
        commit(&mut ledger, Frame::Buffer(0), vec![shared, window(2, 1)], 1);
        orphan(&mut ledger, Frame::Buffer(1), shared);
        let discarded = ledger.recover(Duration::from_millis(3));
        assert_eq!(discarded, vec![shared, window(2, 1)]);
        assert_eq!(ledger.pending_len(), 0);
        assert!(ledger.recover(Duration::from_millis(4)).is_empty());
    }

    #[test]
    fn an_error_storm_logs_a_bounded_number_of_lines() {
        let lines = (1..=1_000_000u64).filter(|count| sampled(*count)).count();
        assert!(lines <= 30, "{lines} lines for a million errors");
        assert!(sampled(1) && sampled(4) && !sampled(5) && sampled(8));
    }

    #[test]
    fn recover_keeps_the_identities_when_clear_fails_part_way() {
        let mut ledger = PresentationLedger::default();
        let (a, b) = (window(1, 1), window(2, 1));
        commit(&mut ledger, Frame::Buffer(0), vec![a], 1);
        commit(&mut ledger, Frame::Buffer(1), vec![b], 2);
        // clear() empties the content ledger, then meets a trace it cannot find.
        let c = window(3, 1);
        orphan(&mut ledger, Frame::Buffer(2), c);
        let discarded = ledger.recover(Duration::from_millis(3));
        assert_eq!(discarded, vec![a, b, c]);
        assert_eq!(ledger.pending_len(), 0);
        assert_eq!(ledger.trace.open_len(), 0);
    }

    #[test]
    fn frame_trace_preserves_composed_and_direct_identity_until_shown() {
        let first = PresentedWindow {
            window: WindowId(1),
            generation: 10,
            zero_copy: false,
        };
        let second = PresentedWindow {
            window: WindowId(1),
            generation: 11,
            zero_copy: false,
        };
        let mut ledger = PresentationLedger::default();
        let composed = commit(&mut ledger, Frame::Buffer(0), vec![first], 1);
        let direct = commit(&mut ledger, Frame::Client(7), vec![second], 2);

        assert_eq!(
            ledger
                .take(
                    Frame::Client(7),
                    Some(Duration::from_millis(3)),
                    Some(8),
                    Duration::from_millis(3),
                )
                .unwrap(),
            Some(vec![second])
        );
        assert_eq!(
            ledger
                .take(Frame::Buffer(0), None, None, Duration::from_millis(4))
                .unwrap(),
            Some(vec![first])
        );
        assert_eq!(
            ledger
                .take(Frame::Client(7), None, None, Duration::from_millis(5))
                .unwrap(),
            None
        );
        let records: Vec<_> = ledger.trace.completed().collect();
        assert_eq!(records.len(), 2);
        assert!(records.iter().any(|record| {
            record.id == composed
                && record.route == Some(Route::Composed)
                && record.submission == Some(SubmissionId(1))
        }));
        assert!(records.iter().any(|record| {
            record.id == direct
                && record.route == Some(Route::Scanout)
                && record.submission == Some(SubmissionId(2))
        }));
    }

    #[test]
    fn replacement_release_and_reset_complete_the_exact_trace() {
        let first = PresentedWindow {
            window: WindowId(7),
            generation: 20,
            zero_copy: false,
        };
        let second = PresentedWindow {
            window: WindowId(7),
            generation: 21,
            zero_copy: true,
        };
        let mut ledger = PresentationLedger::new(42);

        commit(&mut ledger, Frame::Buffer(0), vec![first], 1);
        let replacement_trace = begin(&mut ledger, &[second], Duration::from_millis(3));
        ledger
            .ready(replacement_trace, Duration::from_millis(3))
            .unwrap();
        assert_eq!(
            ledger
                .submit(
                    Frame::Buffer(0),
                    replacement_trace,
                    Duration::from_millis(4)
                )
                .unwrap(),
            vec![first]
        );
        assert_eq!(ledger.stats().released, 1);
        assert_eq!(ledger.stats().replaced, 1);
        assert_eq!(
            ledger
                .take(Frame::Buffer(0), None, None, Duration::from_millis(4))
                .unwrap(),
            Some(vec![second])
        );
        assert_eq!(ledger.stats().shown, 1);

        commit(&mut ledger, Frame::Buffer(1), vec![first], 5);
        assert_eq!(ledger.clear(Duration::from_millis(6)).unwrap(), vec![first]);
        assert_eq!(ledger.stats().released, 2);
        assert_eq!(ledger.trace_stats().released, 2);
        assert_eq!(ledger.trace.open_len(), 0);
        assert_eq!(
            ledger
                .take(Frame::Buffer(1), None, None, Duration::from_millis(7))
                .unwrap(),
            None
        );
        let records: Vec<_> = ledger.trace.completed().collect();
        assert!(matches!(
            records[0].outcome,
            Some(livspeil_ui_compositor::TraceOutcome::Released {
                reason: livspeil_ui_compositor::ReleaseReason::Replaced
            })
        ));
        assert!(matches!(
            records[2].outcome,
            Some(livspeil_ui_compositor::TraceOutcome::Released {
                reason: livspeil_ui_compositor::ReleaseReason::Reset
            })
        ));
    }

    #[test]
    fn output_release_and_pre_submission_drop_are_distinct() {
        let first = PresentedWindow {
            window: WindowId(3),
            generation: 30,
            zero_copy: false,
        };
        let second = PresentedWindow {
            window: WindowId(4),
            generation: 40,
            zero_copy: false,
        };
        let mut ledger = PresentationLedger::default();

        commit(&mut ledger, Frame::Buffer(0), vec![first], 1);
        commit(&mut ledger, Frame::Buffer(1), vec![second], 2);
        assert_eq!(
            ledger
                .remove(
                    Frame::Buffer(0),
                    Duration::from_millis(3),
                    ReleaseReason::OutputReleased,
                )
                .unwrap(),
            vec![first]
        );

        assert_eq!(ledger.stats().released, 1);
        assert_eq!(
            ledger
                .take(Frame::Buffer(0), None, None, Duration::from_millis(4))
                .unwrap(),
            None
        );
        assert_eq!(
            ledger
                .take(Frame::Buffer(1), None, None, Duration::from_millis(5))
                .unwrap(),
            Some(vec![second])
        );
        assert_eq!(ledger.stats().shown, 1);

        let dropped_content = PresentedWindow {
            window: WindowId(9),
            generation: 90,
            zero_copy: true,
        };
        let pending = begin(&mut ledger, &[dropped_content], Duration::from_millis(6));
        ledger.ready(pending, Duration::from_millis(7)).unwrap();
        assert_eq!(
            ledger
                .dropped(pending, Duration::from_millis(8), DropReason::RenderFailure)
                .unwrap(),
            vec![dropped_content]
        );
        assert_eq!(ledger.trace_stats().dropped, 1);

        commit(
            &mut ledger,
            Frame::Client(12),
            vec![PresentedWindow {
                window: WindowId(5),
                generation: 5,
                zero_copy: true,
            }],
            9,
        );
        assert_eq!(
            ledger
                .remove(
                    Frame::Client(12),
                    Duration::from_millis(10),
                    ReleaseReason::OutputRefused,
                )
                .unwrap(),
            vec![PresentedWindow {
                window: WindowId(5),
                generation: 5,
                zero_copy: true,
            }]
        );
        assert!(matches!(
            ledger
                .trace
                .completed()
                .last()
                .and_then(|record| record.outcome),
            Some(livspeil_ui_compositor::TraceOutcome::Released {
                reason: livspeil_ui_compositor::ReleaseReason::OutputRefused
            })
        ));
    }

    #[test]
    fn releasing_one_of_two_targets_keeps_the_shared_generation_live() {
        let shared = PresentedWindow {
            window: WindowId(21),
            generation: 7,
            zero_copy: false,
        };
        let other = PresentedWindow {
            window: WindowId(22),
            generation: 3,
            zero_copy: true,
        };
        let mut ledger = PresentationLedger::default();
        commit(&mut ledger, Frame::Buffer(0), vec![shared], 1);
        commit(&mut ledger, Frame::Buffer(1), vec![shared, other], 2);

        assert!(
            ledger
                .remove(
                    Frame::Buffer(0),
                    Duration::from_millis(4),
                    ReleaseReason::OutputReleased,
                )
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            ledger
                .remove(
                    Frame::Buffer(1),
                    Duration::from_millis(5),
                    ReleaseReason::OutputReleased,
                )
                .unwrap(),
            vec![shared, other]
        );
        assert!(
            ledger
                .remove(
                    Frame::Buffer(1),
                    Duration::from_millis(6),
                    ReleaseReason::OutputReleased,
                )
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn replacement_with_the_same_identity_waits_for_its_last_submission() {
        let shared = PresentedWindow {
            window: WindowId(31),
            generation: 9,
            zero_copy: false,
        };
        let mut ledger = PresentationLedger::default();
        commit(&mut ledger, Frame::Buffer(0), vec![shared], 1);
        let replacement = begin(&mut ledger, &[shared], Duration::from_millis(3));
        ledger.ready(replacement, Duration::from_millis(3)).unwrap();
        assert!(
            ledger
                .submit(Frame::Buffer(0), replacement, Duration::from_millis(4))
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            ledger
                .remove(
                    Frame::Buffer(0),
                    Duration::from_millis(5),
                    ReleaseReason::OutputReleased,
                )
                .unwrap(),
            vec![shared]
        );
    }

    #[test]
    fn dropping_one_of_two_open_traces_keeps_the_shared_generation_live() {
        let shared = PresentedWindow {
            window: WindowId(41),
            generation: 12,
            zero_copy: true,
        };
        let mut ledger = PresentationLedger::default();
        let first = begin(&mut ledger, &[shared], Duration::from_millis(1));
        let second = begin(&mut ledger, &[shared], Duration::from_millis(2));
        ledger.ready(first, Duration::from_millis(3)).unwrap();
        ledger.ready(second, Duration::from_millis(4)).unwrap();

        assert!(
            ledger
                .dropped(first, Duration::from_millis(5), DropReason::RenderFailure)
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            ledger
                .dropped(second, Duration::from_millis(6), DropReason::RenderFailure)
                .unwrap(),
            vec![shared]
        );
    }

    #[test]
    fn terminal_discards_are_independent_by_window_and_generation() {
        let first = PresentedWindow {
            window: WindowId(51),
            generation: 2,
            zero_copy: false,
        };
        let second_generation = PresentedWindow {
            window: WindowId(51),
            generation: 3,
            zero_copy: false,
        };
        let other_window = PresentedWindow {
            window: WindowId(52),
            generation: 2,
            zero_copy: false,
        };
        let mut ledger = PresentationLedger::default();
        commit(&mut ledger, Frame::Buffer(0), vec![first], 1);
        commit(&mut ledger, Frame::Buffer(1), vec![second_generation], 2);
        commit(&mut ledger, Frame::Buffer(2), vec![other_window], 3);

        assert_eq!(
            ledger
                .remove(
                    Frame::Buffer(1),
                    Duration::from_millis(5),
                    ReleaseReason::OutputReleased,
                )
                .unwrap(),
            vec![second_generation]
        );
        assert_eq!(
            ledger
                .remove(
                    Frame::Buffer(2),
                    Duration::from_millis(6),
                    ReleaseReason::OutputReleased,
                )
                .unwrap(),
            vec![other_window]
        );
        assert_eq!(
            ledger
                .remove(
                    Frame::Buffer(0),
                    Duration::from_millis(7),
                    ReleaseReason::OutputReleased,
                )
                .unwrap(),
            vec![first]
        );
    }

    #[test]
    fn stale_screen_events_cannot_release_a_reused_client_target() {
        let window = PresentedWindow {
            window: WindowId(9),
            generation: 1,
            zero_copy: true,
        };
        let mut ledger = PresentationLedger::default();
        commit(&mut ledger, Frame::Client(77), vec![window], 1);

        assert!(!screen_event_is_current(Some(2), 1));
        if screen_event_is_current(Some(2), 1) {
            ledger
                .remove(
                    Frame::Client(77),
                    Duration::from_millis(2),
                    ReleaseReason::OutputRefused,
                )
                .unwrap();
        }
        assert_eq!(ledger.pending_len(), 1);
        assert_eq!(
            ledger
                .take(Frame::Client(77), None, None, Duration::from_millis(2))
                .unwrap(),
            Some(vec![window])
        );

        // The client id is reused by the current screen. An old screen's
        // refusal/free event must not release this new submission.
        commit(&mut ledger, Frame::Client(77), vec![window], 3);
        assert!(!screen_event_is_current(Some(2), 1));
        if screen_event_is_current(Some(2), 1) {
            ledger
                .remove(
                    Frame::Client(77),
                    Duration::from_millis(4),
                    ReleaseReason::OutputRefused,
                )
                .unwrap();
        }
        assert_eq!(ledger.pending_len(), 1);
        assert_eq!(
            ledger
                .take(Frame::Client(77), None, None, Duration::from_millis(4))
                .unwrap(),
            Some(vec![window])
        );
    }

    #[test]
    fn a_submission_without_its_trace_is_an_error_and_recover_still_empties_the_books() {
        let window = PresentedWindow {
            window: WindowId(13),
            generation: 1,
            zero_copy: false,
        };
        let at = Duration::from_millis(2);
        for end in 0..3 {
            let mut ledger = PresentationLedger::default();
            orphan(&mut ledger, Frame::Buffer(2), window);
            let failed = match end {
                0 => ledger.take(Frame::Buffer(2), None, None, at).map(|_| ()),
                1 => ledger
                    .remove(Frame::Buffer(2), at, ReleaseReason::OutputReleased)
                    .map(|_| ()),
                _ => ledger.clear(at).map(|_| ()),
            };
            assert!(failed.is_err(), "end {end}");
            // Whatever the failure left, recovery reports the identity
            // (when it was still referenced) and leaves no pending state.
            ledger.recover(at);
            assert_eq!(ledger.pending_len(), 0);
            assert_eq!(ledger.trace.open_len(), 0);
        }
    }

    #[test]
    fn presentation_ledger_clear_is_idempotent_after_teardown() {
        let window = PresentedWindow {
            window: WindowId(5),
            generation: 50,
            zero_copy: false,
        };
        let mut ledger = PresentationLedger::default();
        commit(&mut ledger, Frame::Buffer(0), vec![window], 1);

        ledger.clear(Duration::from_millis(2)).unwrap();
        ledger.clear(Duration::from_millis(3)).unwrap();

        assert_eq!(ledger.pending_len(), 0);
        assert_eq!(ledger.stats().released, 1);
        assert_eq!(ledger.trace.open_len(), 0);
        assert_eq!(
            ledger
                .take(Frame::Buffer(0), None, None, Duration::from_millis(4))
                .unwrap(),
            None
        );

        let open_content = PresentedWindow {
            window: WindowId(6),
            generation: 60,
            zero_copy: false,
        };
        let pending = begin(&mut ledger, &[open_content], Duration::from_millis(5));
        ledger.ready(pending, Duration::from_millis(6)).unwrap();
        assert_eq!(
            ledger.clear(Duration::from_millis(7)).unwrap(),
            vec![open_content]
        );
        assert_eq!(ledger.trace_stats().dropped, 1);
        assert!(matches!(
            ledger
                .trace
                .completed()
                .last()
                .and_then(|record| record.outcome),
            Some(livspeil_ui_compositor::TraceOutcome::Dropped {
                reason: livspeil_ui_compositor::DropReason::Reset
            })
        ));
    }

    #[test]
    fn teardown_time_covers_latest_pending_submitted_and_open_events() {
        let submitted = PresentedWindow {
            window: WindowId(51),
            generation: 510,
            zero_copy: false,
        };
        let open = PresentedWindow {
            window: WindowId(52),
            generation: 520,
            zero_copy: true,
        };
        let mut ledger = PresentationLedger::default();
        commit(&mut ledger, Frame::Buffer(5), vec![submitted], 3);
        let open_trace = begin(&mut ledger, &[open], Duration::from_millis(8));
        ledger.ready(open_trace, Duration::from_millis(9)).unwrap();

        let terminal_time = ledger.terminal_time();
        assert_eq!(terminal_time, Duration::from_millis(9));
        assert_eq!(ledger.clear(terminal_time).unwrap(), vec![submitted, open]);
        assert_eq!(ledger.pending_len(), 0);
        assert_eq!(ledger.trace.open_len(), 0);
    }

    #[test]
    fn presentation_identity_sampling_is_bounded_by_window_count() {
        let mut ledger = PresentationLedger::default();
        let first = (1..=MAX_PRESENTATION_TRACE_WINDOWS)
            .map(|id| PresentedWindow {
                window: WindowId(u64::try_from(id).unwrap_or(0)),
                generation: 1,
                zero_copy: false,
            })
            .collect();
        let second = ((MAX_PRESENTATION_TRACE_WINDOWS + 1)..=(MAX_PRESENTATION_TRACE_WINDOWS + 64))
            .map(|id| PresentedWindow {
                window: WindowId(u64::try_from(id).unwrap_or(0)),
                generation: 1,
                zero_copy: false,
            })
            .collect();

        commit(&mut ledger, Frame::Buffer(0), first, 1);
        commit(&mut ledger, Frame::Buffer(1), second, 2);

        assert_eq!(ledger.trace_counts.len(), MAX_PRESENTATION_TRACE_WINDOWS);
        assert_eq!(ledger.trace_suppressed, 64);
    }

    #[test]
    fn frames_that_never_reach_an_output_do_not_stop_the_books_and_are_reported() {
        let mut ledger = PresentationLedger::default();
        let (first, later) = (window(1, 1), window(2, 1));
        let at = Duration::from_millis(1);
        ledger.begin(&[first], at).unwrap();
        for index in 1..MAX_OPEN_FRAMES {
            let at = Duration::from_millis(u64::try_from(index).unwrap_or(0));
            begin(&mut ledger, &[later], at);
        }
        assert_eq!(ledger.trace.open_len(), MAX_OPEN_FRAMES);
        // The next frame evicts the oldest open record; its window is the
        // one nothing else references, so it is the one reported.
        let (_, discarded) = ledger.begin(&[later], Duration::from_secs(1)).unwrap();
        assert_eq!(discarded, vec![first]);
        assert_eq!(ledger.trace.open_len(), MAX_OPEN_FRAMES);
        assert_eq!(ledger.trace_stats().evicted_open, 1);
    }

    #[test]
    fn a_frame_committed_twice_to_the_ledger_is_one_shared_slice() {
        // The trace, the submission and the shown report all read the same
        // allocation: a frame's content is not copied per stage.
        let mut ledger = PresentationLedger::default();
        let trace = begin(&mut ledger, &[window(1, 1), window(2, 1)], Duration::ZERO);
        ledger.ready(trace, Duration::ZERO).unwrap();
        let from_trace = ledger.trace.content_of(trace).unwrap();
        ledger
            .submit(Frame::Buffer(0), trace, Duration::ZERO)
            .unwrap();
        let pending = ledger
            .inner
            .pending(PresentationLedger::target(Frame::Buffer(0)))
            .unwrap();
        assert!(std::sync::Arc::ptr_eq(&from_trace, &pending.content));
        assert_eq!(pending.trace, Some(trace));
    }
}
