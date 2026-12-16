// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: MPL-2.0

//! Bounded, deterministic frame lifecycle evidence.
//!
//! [`FrameTrace`] is the future Debug/forensic source for the path from an
//! app's commit to the output boundary. It stores identity and timestamps,
//! not platform resources. A record can be opened, marked ready, submitted
//! with the exact [`super::SubmissionId`], and then terminated as shown,
//! released or dropped. Invalid transitions and backwards timestamps are
//! rejected without mutating the record.
//!
//! Completed records are kept in a ring bounded by count and by the total
//! number of content entries they hold, so a few huge frames cannot pin
//! megabytes. Open records have a separate bound: a client that commits
//! forever without reaching the output must not exhaust memory, and must not
//! stop the trace either, so the oldest record that never reached the output
//! is dropped (reason [`DropReason::Evicted`], counted, and handed back to the
//! caller) to make room. The caller chooses the meaning of timestamps; the
//! trace only requires that each record's times are monotonic.
//!
//! A ledger end ([`ReleasedSubmission`], [`ShownSubmission`]) carries the
//! trace id of its frame; [`FrameTrace::close_released`] and
//! [`FrameTrace::close_shown`] are the only way the ledger's end becomes the
//! trace's, so the two cannot disagree about how a frame ended.

use std::collections::{BTreeMap, VecDeque};
use std::time::Duration;

use super::ledger::{SharedContent, shared_content};
use super::{
    LedgerError, OutputTarget, ReleaseReason, ReleasedSubmission, Route, ShownSubmission,
    SubmissionId,
};

/// Maximum number of completed records retained for forensic inspection.
pub const MAX_COMPLETED_FRAMES: usize = 2048;
/// Maximum number of content entries held by all completed records together.
pub const MAX_COMPLETED_ENTRIES: usize = 65_536;
/// Maximum number of frame lifecycles that may be open simultaneously.
pub const MAX_OPEN_FRAMES: usize = 256;

/// Stable identity assigned by the trace when an app commit enters it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TraceFrameId(pub u64);

/// Lifecycle stage of a trace record.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FrameState {
    /// The app committed content; no output submission exists yet.
    Open,
    /// The exact content was submitted to an output target.
    Submitted,
    /// The output boundary confirmed this frame was shown.
    Shown,
    /// The output released the frame without showing it.
    Released,
    /// The compositor discarded the frame before a shown boundary.
    Dropped,
}

/// Why an open lifecycle was dropped before submission or presentation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DropReason {
    /// The scene or content was replaced before output could use it.
    Superseded,
    /// A screen epoch or pause invalidated it.
    Reset,
    /// No output buffer became available before the caller abandoned it.
    NoBuffer,
    /// The renderer rejected the content.
    RenderFailure,
    /// The open-record bound was reached and this was the oldest record that
    /// had not reached the output.
    Evicted,
}

/// The terminal evidence attached to a completed frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TraceOutcome {
    /// The output showed the frame at this time and sequence.
    Shown {
        /// Output time, if the backend supplied one.
        presented_at: Option<Duration>,
        /// Output sequence, if the backend supplied one.
        sequence: Option<u64>,
    },
    /// The output released it without showing it.
    Released {
        /// Release classification from the output boundary.
        reason: ReleaseReason,
    },
    /// The compositor abandoned it before an output boundary.
    Dropped {
        /// Why no output boundary was reached.
        reason: DropReason,
    },
}

/// One complete or in-flight frame record.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FrameRecord {
    /// Trace identity.
    pub id: TraceFrameId,
    /// Content generations captured at commit time.
    pub content: SharedContent,
    /// Time at which the app commit entered the trace.
    pub committed_at: Duration,
    /// Time at which content became ready for the presenter.
    pub ready_at: Option<Duration>,
    /// Time at which the output target accepted the frame.
    pub submitted_at: Option<Duration>,
    /// Exact output target, once submitted.
    pub target: Option<OutputTarget>,
    /// Composed or direct route, once submitted.
    pub route: Option<Route>,
    /// Ledger submission identity, once submitted.
    pub submission: Option<SubmissionId>,
    /// Current lifecycle stage.
    pub state: FrameState,
    /// Terminal output evidence, if complete.
    pub outcome: Option<TraceOutcome>,
    last_at: Duration,
}

/// Why a trace operation was rejected without changing a record.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TraceError {
    /// Trace identities are exhausted.
    IdExhausted,
    /// The open-record bound was reached and every open record has been
    /// submitted, so none can be evicted.
    TooManyOpen,
    /// Content identity failed the ledger's validation rules.
    InvalidContent(LedgerError),
    /// An operation referred to a frame already terminal or never opened.
    UnknownFrame(TraceFrameId),
    /// The operation is not legal from the current lifecycle stage.
    InvalidTransition {
        /// The frame being advanced.
        frame: TraceFrameId,
        /// Current stage.
        state: FrameState,
        /// Requested operation.
        operation: &'static str,
    },
    /// A ledger end named a submission this record does not carry.
    SubmissionMismatch(TraceFrameId),
    /// An event arrived before the previous event for the same frame.
    TimeWentBackwards {
        /// Previous accepted time.
        previous: Duration,
        /// Rejected event time.
        attempted: Duration,
    },
}

impl std::fmt::Display for TraceError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self:?}")
    }
}

impl std::error::Error for TraceError {}

/// Bounded counters exposed to the Debug mode and logs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TraceStats {
    /// Frames that entered the trace.
    pub started: u64,
    /// Frames reaching a shown boundary.
    pub shown: u64,
    /// Frames released before being shown.
    pub released: u64,
    /// Frames dropped before being shown.
    pub dropped: u64,
    /// Completed records evicted from the ring.
    pub evicted: u64,
    /// Open records dropped to make room for a newer one.
    pub evicted_open: u64,
}

/// The result of [`FrameTrace::begin`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Begun {
    /// The new record.
    pub id: TraceFrameId,
    /// The record dropped to make room, if the open bound was reached.
    pub evicted: Option<FrameRecord>,
}

/// A bounded frame lifecycle trace.
#[derive(Clone, Debug)]
pub struct FrameTrace {
    open: BTreeMap<TraceFrameId, FrameRecord>,
    completed: VecDeque<FrameRecord>,
    completed_entries: usize,
    next_id: u64,
    stats: TraceStats,
}

impl FrameTrace {
    /// Construct an empty trace.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Start a trace at the app commit boundary. When the open-record bound
    /// is reached the oldest record that has not reached the output is
    /// dropped to make room and returned, so the caller can release what it
    /// held for it.
    pub fn begin(
        &mut self,
        committed_at: Duration,
        content: Vec<super::PresentedContent>,
    ) -> Result<Begun, TraceError> {
        let content = shared_content(content).map_err(TraceError::InvalidContent)?;
        let id = self.allocate_id()?;
        let evicted = if self.open.len() >= MAX_OPEN_FRAMES {
            Some(
                self.evict_oldest_unsubmitted(committed_at)
                    .ok_or(TraceError::TooManyOpen)?,
            )
        } else {
            None
        };
        self.open.insert(
            id,
            FrameRecord {
                id,
                content,
                committed_at,
                ready_at: None,
                submitted_at: None,
                target: None,
                route: None,
                submission: None,
                state: FrameState::Open,
                outcome: None,
                last_at: committed_at,
            },
        );
        self.stats.started = self.stats.started.saturating_add(1);
        Ok(Begun { id, evicted })
    }

    /// The content of an open record, shared (no copy).
    #[must_use]
    pub fn content_of(&self, id: TraceFrameId) -> Option<SharedContent> {
        self.open.get(&id).map(|record| record.content.clone())
    }

    /// Mark content ready for the presenter.
    pub fn ready(&mut self, id: TraceFrameId, at: Duration) -> Result<(), TraceError> {
        let record = self.record_mut(id)?;
        ensure_time(record, at)?;
        if record.state != FrameState::Open || record.ready_at.is_some() {
            return Err(invalid_transition(record, "ready"));
        }
        record.ready_at = Some(at);
        record.last_at = at;
        Ok(())
    }

    /// Attach the exact ledger submission and output route.
    pub fn submitted(
        &mut self,
        id: TraceFrameId,
        submission: SubmissionId,
        target: OutputTarget,
        route: Route,
        at: Duration,
    ) -> Result<(), TraceError> {
        let record = self.record_mut(id)?;
        ensure_time(record, at)?;
        if record.state != FrameState::Open || record.ready_at.is_none() {
            return Err(invalid_transition(record, "submitted"));
        }
        record.submission = Some(submission);
        record.target = Some(target);
        record.route = Some(route);
        record.submitted_at = Some(at);
        record.state = FrameState::Submitted;
        record.last_at = at;
        Ok(())
    }

    /// Complete a submitted frame at the exact output shown boundary.
    pub fn shown(
        &mut self,
        id: TraceFrameId,
        at: Duration,
        presented_at: Option<Duration>,
        sequence: Option<u64>,
    ) -> Result<(), TraceError> {
        self.finish(
            id,
            at,
            FrameState::Shown,
            TraceOutcome::Shown {
                presented_at,
                sequence,
            },
        )?;
        self.stats.shown = self.stats.shown.saturating_add(1);
        Ok(())
    }

    /// Complete a submitted frame released without being shown.
    pub fn released(
        &mut self,
        id: TraceFrameId,
        at: Duration,
        reason: ReleaseReason,
    ) -> Result<(), TraceError> {
        self.finish(
            id,
            at,
            FrameState::Released,
            TraceOutcome::Released { reason },
        )?;
        self.stats.released = self.stats.released.saturating_add(1);
        Ok(())
    }

    /// Complete an open or submitted frame without an output boundary.
    pub fn dropped(
        &mut self,
        id: TraceFrameId,
        at: Duration,
        reason: DropReason,
    ) -> Result<(), TraceError> {
        self.finish(
            id,
            at,
            FrameState::Dropped,
            TraceOutcome::Dropped { reason },
        )?;
        self.stats.dropped = self.stats.dropped.saturating_add(1);
        Ok(())
    }

    /// End the record of a submission the ledger released, with the ledger's
    /// own reason. A submission without a trace is a no-op.
    pub fn close_released(
        &mut self,
        released: &ReleasedSubmission,
        at: Duration,
    ) -> Result<(), TraceError> {
        let Some(id) = released.submission.trace else {
            return Ok(());
        };
        self.expect_submission(id, released.submission.id)?;
        self.released(id, at, released.reason)
    }

    /// End the record of a submission the ledger showed. A submission without
    /// a trace is a no-op.
    pub fn close_shown(&mut self, shown: &ShownSubmission, at: Duration) -> Result<(), TraceError> {
        let Some(id) = shown.submission.trace else {
            return Ok(());
        };
        self.expect_submission(id, shown.submission.id)?;
        self.shown(id, at, shown.presented_at, shown.sequence)
    }

    fn expect_submission(
        &self,
        id: TraceFrameId,
        submission: SubmissionId,
    ) -> Result<(), TraceError> {
        let record = self.open.get(&id).ok_or(TraceError::UnknownFrame(id))?;
        if record.submission == Some(submission) {
            Ok(())
        } else {
            Err(TraceError::SubmissionMismatch(id))
        }
    }

    /// In-flight records, ordered by trace identity.
    pub fn open(&self) -> impl Iterator<Item = &FrameRecord> {
        self.open.values()
    }

    /// Completed records, oldest first.
    pub fn completed(&self) -> impl Iterator<Item = &FrameRecord> {
        self.completed.iter()
    }

    /// Number of in-flight records.
    #[must_use]
    pub fn open_len(&self) -> usize {
        self.open.len()
    }

    /// Number of retained completed records.
    #[must_use]
    pub fn completed_len(&self) -> usize {
        self.completed.len()
    }

    /// Bounded counters.
    #[must_use]
    pub const fn stats(&self) -> TraceStats {
        self.stats
    }

    fn record_mut(&mut self, id: TraceFrameId) -> Result<&mut FrameRecord, TraceError> {
        self.open.get_mut(&id).ok_or(TraceError::UnknownFrame(id))
    }

    fn finish(
        &mut self,
        id: TraceFrameId,
        at: Duration,
        state: FrameState,
        outcome: TraceOutcome,
    ) -> Result<(), TraceError> {
        {
            let record = self.record_mut(id)?;
            ensure_time(record, at)?;
            if state != FrameState::Dropped && record.state != FrameState::Submitted {
                return Err(invalid_transition(record, "finish"));
            }
            record.state = state;
            record.outcome = Some(outcome);
            record.last_at = at;
        }
        let Some(record) = self.open.remove(&id) else {
            return Err(TraceError::UnknownFrame(id));
        };
        self.completed_entries = self.completed_entries.saturating_add(record.content.len());
        self.completed.push_back(record);
        while self.completed.len() > MAX_COMPLETED_FRAMES
            || self.completed_entries > MAX_COMPLETED_ENTRIES
        {
            let Some(old) = self.completed.pop_front() else {
                break;
            };
            self.completed_entries = self.completed_entries.saturating_sub(old.content.len());
            self.stats.evicted = self.stats.evicted.saturating_add(1);
        }
        Ok(())
    }

    /// Drop the oldest record that is still `Open` (never reached the
    /// output). Submitted records are bounded by the ledger and are never
    /// evicted: the ledger still names them.
    fn evict_oldest_unsubmitted(&mut self, at: Duration) -> Option<FrameRecord> {
        let id = self
            .open
            .values()
            .find(|record| record.state == FrameState::Open)
            .map(|record| record.id)?;
        let mut record = self.open.remove(&id)?;
        record.state = FrameState::Dropped;
        record.outcome = Some(TraceOutcome::Dropped {
            reason: DropReason::Evicted,
        });
        record.last_at = record.last_at.max(at);
        self.stats.dropped = self.stats.dropped.saturating_add(1);
        self.stats.evicted_open = self.stats.evicted_open.saturating_add(1);
        Some(record)
    }

    fn allocate_id(&mut self) -> Result<TraceFrameId, TraceError> {
        let id = self.next_id;
        if id == 0 {
            return Err(TraceError::IdExhausted);
        }
        self.next_id = id.checked_add(1).ok_or(TraceError::IdExhausted)?;
        Ok(TraceFrameId(id))
    }
}

impl Default for FrameTrace {
    fn default() -> Self {
        Self {
            open: BTreeMap::new(),
            completed: VecDeque::new(),
            completed_entries: 0,
            next_id: 1,
            stats: TraceStats::default(),
        }
    }
}

fn ensure_time(record: &FrameRecord, at: Duration) -> Result<(), TraceError> {
    if at < record.last_at {
        return Err(TraceError::TimeWentBackwards {
            previous: record.last_at,
            attempted: at,
        });
    }
    Ok(())
}

fn invalid_transition(record: &FrameRecord, operation: &'static str) -> TraceError {
    TraceError::InvalidTransition {
        frame: record.id,
        state: record.state,
        operation,
    }
}

#[cfg(test)]
mod tests {
    use super::super::PresentedContent;
    use super::*;

    const WINDOW: super::super::NodeId = super::super::NodeId(7);

    fn content(generation: u64) -> PresentedContent {
        PresentedContent {
            surface: WINDOW,
            generation,
            zero_copy: false,
        }
    }

    #[test]
    fn a_frame_keeps_identity_and_route_from_commit_to_shown() {
        let mut trace = FrameTrace::new();
        let id = trace
            .begin(Duration::from_millis(1), vec![content(10)])
            .unwrap()
            .id;
        trace.ready(id, Duration::from_millis(2)).unwrap();
        trace
            .submitted(
                id,
                SubmissionId(4),
                OutputTarget::Buffer(2),
                Route::Composed,
                Duration::from_millis(3),
            )
            .unwrap();
        trace
            .shown(
                id,
                Duration::from_millis(4),
                Some(Duration::from_millis(4)),
                Some(9),
            )
            .unwrap();
        let record = trace.completed().next().unwrap();
        assert_eq!(record.id, id);
        assert_eq!(record.content[..], [content(10)]);
        assert_eq!(record.route, Some(Route::Composed));
        assert_eq!(record.submission, Some(SubmissionId(4)));
        assert_eq!(record.state, FrameState::Shown);
        assert!(matches!(record.outcome, Some(TraceOutcome::Shown { .. })));
    }

    #[test]
    fn release_and_drop_have_distinct_terminal_evidence() {
        let mut trace = FrameTrace::new();
        let released = trace.begin(Duration::ZERO, vec![content(1)]).unwrap().id;
        trace.ready(released, Duration::ZERO).unwrap();
        trace
            .submitted(
                released,
                SubmissionId(1),
                OutputTarget::Client(super::super::ContentId(1)),
                Route::Scanout,
                Duration::from_millis(1),
            )
            .unwrap();
        trace
            .released(
                released,
                Duration::from_millis(2),
                ReleaseReason::OutputReleased,
            )
            .unwrap();
        let dropped = trace
            .begin(Duration::from_millis(3), vec![content(2)])
            .unwrap()
            .id;
        trace
            .dropped(dropped, Duration::from_millis(4), DropReason::NoBuffer)
            .unwrap();
        let records: Vec<_> = trace.completed().collect();
        assert!(matches!(
            records[0].outcome,
            Some(TraceOutcome::Released { .. })
        ));
        assert!(matches!(
            records[1].outcome,
            Some(TraceOutcome::Dropped { .. })
        ));
        assert_eq!(trace.stats().released, 1);
        assert_eq!(trace.stats().dropped, 1);
    }

    #[test]
    fn illegal_transitions_and_backwards_time_do_not_mutate_the_record() {
        let mut trace = FrameTrace::new();
        let id = trace
            .begin(Duration::from_millis(5), vec![content(1)])
            .unwrap()
            .id;
        assert!(matches!(
            trace.shown(id, Duration::from_millis(6), None, None),
            Err(TraceError::InvalidTransition {
                state: FrameState::Open,
                ..
            })
        ));
        assert_eq!(trace.open_len(), 1);
        assert_eq!(trace.open().next().unwrap().state, FrameState::Open);
        assert_eq!(
            trace.ready(id, Duration::from_millis(4)),
            Err(TraceError::TimeWentBackwards {
                previous: Duration::from_millis(5),
                attempted: Duration::from_millis(4),
            })
        );
        assert!(trace.open().next().unwrap().ready_at.is_none());
    }

    #[test]
    fn readiness_is_one_shot_and_submission_requires_readiness() {
        let mut trace = FrameTrace::new();
        let id = trace.begin(Duration::ZERO, vec![content(1)]).unwrap().id;
        assert!(matches!(
            trace.submitted(
                id,
                SubmissionId(1),
                OutputTarget::Buffer(1),
                Route::Composed,
                Duration::from_millis(1),
            ),
            Err(TraceError::InvalidTransition {
                state: FrameState::Open,
                operation: "submitted",
                ..
            })
        ));
        trace.ready(id, Duration::from_millis(1)).unwrap();
        assert!(matches!(
            trace.ready(id, Duration::from_millis(2)),
            Err(TraceError::InvalidTransition {
                state: FrameState::Open,
                operation: "ready",
                ..
            })
        ));
        trace
            .submitted(
                id,
                SubmissionId(1),
                OutputTarget::Buffer(1),
                Route::Composed,
                Duration::from_millis(2),
            )
            .unwrap();
    }

    #[test]
    fn late_events_for_terminal_or_unknown_frames_are_rejected() {
        let mut trace = FrameTrace::new();
        let id = trace.begin(Duration::ZERO, vec![]).unwrap().id;
        trace
            .dropped(id, Duration::from_millis(1), DropReason::Reset)
            .unwrap();
        assert_eq!(
            trace.ready(id, Duration::from_millis(2)),
            Err(TraceError::UnknownFrame(id))
        );
        assert_eq!(
            trace.ready(TraceFrameId(99), Duration::from_millis(2)),
            Err(TraceError::UnknownFrame(TraceFrameId(99)))
        );
    }

    #[test]
    fn completed_records_are_a_bounded_oldest_first_ring() {
        let mut trace = FrameTrace::new();
        for _ in 0..=MAX_COMPLETED_FRAMES {
            let id = trace.begin(Duration::ZERO, vec![]).unwrap().id;
            trace
                .dropped(id, Duration::from_millis(1), DropReason::Superseded)
                .unwrap();
        }
        assert_eq!(trace.completed_len(), MAX_COMPLETED_FRAMES);
        assert_eq!(trace.stats().evicted, 1);
        assert_eq!(trace.completed().next().unwrap().id, TraceFrameId(2));
    }

    /// A ledger submission and its trace record, both open on `target`.
    fn submitted_pair(
        trace: &mut FrameTrace,
        ledger: &mut crate::ContentLedger,
        target: OutputTarget,
        generation: u64,
        at: u64,
    ) -> TraceFrameId {
        let at = Duration::from_millis(at);
        let id = trace.begin(at, vec![content(generation)]).unwrap().id;
        trace.ready(id, at).unwrap();
        let shared = trace.content_of(id).unwrap();
        let result = ledger
            .submit(target, Route::Composed, shared, Some(id))
            .unwrap();
        trace
            .submitted(id, result.submission.id, target, Route::Composed, at)
            .unwrap();
        id
    }

    #[test]
    fn open_records_that_never_reach_the_output_do_not_stop_the_trace() {
        let mut trace = FrameTrace::new();
        for _ in 0..MAX_OPEN_FRAMES {
            let begun = trace.begin(Duration::ZERO, vec![content(1)]).unwrap();
            assert!(begun.evicted.is_none());
        }
        let begun = trace
            .begin(Duration::from_millis(5), vec![content(2)])
            .unwrap();
        let evicted = begun.evicted.expect("the oldest open record makes room");
        assert_eq!(evicted.id, TraceFrameId(1));
        assert_eq!(
            evicted.outcome,
            Some(TraceOutcome::Dropped {
                reason: DropReason::Evicted
            })
        );
        assert_eq!(trace.open_len(), MAX_OPEN_FRAMES);
        assert_eq!(trace.stats().evicted_open, 1);
        // The evicted record is gone: it can no longer be advanced.
        assert_eq!(
            trace.ready(TraceFrameId(1), Duration::from_millis(6)),
            Err(TraceError::UnknownFrame(TraceFrameId(1)))
        );
    }

    #[test]
    fn eviction_never_takes_a_submitted_record() {
        let mut trace = FrameTrace::new();
        let mut ledger = crate::ContentLedger::new();
        let submitted = submitted_pair(&mut trace, &mut ledger, OutputTarget::Buffer(0), 1, 1);
        for _ in 1..MAX_OPEN_FRAMES {
            trace
                .begin(Duration::from_millis(2), vec![content(1)])
                .unwrap();
        }
        let begun = trace
            .begin(Duration::from_millis(3), vec![content(2)])
            .unwrap();
        assert_ne!(begun.evicted.unwrap().id, submitted);
        assert!(trace.open().any(|record| record.id == submitted));
    }

    #[test]
    fn only_submitted_records_left_means_the_bound_is_kept_with_an_error() {
        let mut trace = FrameTrace::new();
        for index in 0..MAX_OPEN_FRAMES as u64 {
            let id = trace.begin(Duration::ZERO, vec![content(1)]).unwrap().id;
            trace.ready(id, Duration::ZERO).unwrap();
            trace
                .submitted(
                    id,
                    SubmissionId(index + 1),
                    OutputTarget::Buffer(index),
                    Route::Composed,
                    Duration::ZERO,
                )
                .unwrap();
        }
        assert_eq!(
            trace.begin(Duration::ZERO, vec![content(1)]),
            Err(TraceError::TooManyOpen)
        );
        assert_eq!(trace.open_len(), MAX_OPEN_FRAMES);
    }

    #[test]
    fn a_ledger_release_closes_the_trace_with_the_ledgers_own_reason() {
        let mut trace = FrameTrace::new();
        let mut ledger = crate::ContentLedger::new();
        let first = submitted_pair(&mut trace, &mut ledger, OutputTarget::Buffer(0), 1, 1);
        // Replacing the target releases the first submission.
        let id = trace
            .begin(Duration::from_millis(2), vec![content(2)])
            .unwrap()
            .id;
        trace.ready(id, Duration::from_millis(2)).unwrap();
        let replaced = ledger
            .submit(
                OutputTarget::Buffer(0),
                Route::Composed,
                trace.content_of(id).unwrap(),
                Some(id),
            )
            .unwrap();
        trace
            .close_released(&replaced.replaced.unwrap(), Duration::from_millis(3))
            .unwrap();
        let record = trace.completed().find(|record| record.id == first).unwrap();
        assert_eq!(
            record.outcome,
            Some(TraceOutcome::Released {
                reason: ReleaseReason::Replaced
            })
        );
        // A reset releases what is left, each with its own record.
        trace
            .submitted(
                id,
                replaced.submission.id,
                OutputTarget::Buffer(0),
                Route::Composed,
                Duration::from_millis(3),
            )
            .unwrap();
        for released in ledger.reset() {
            trace
                .close_released(&released, Duration::from_millis(4))
                .unwrap();
        }
        assert_eq!(trace.open_len(), 0);
        assert_eq!(trace.stats().released, 2);
    }

    #[test]
    fn a_ledger_end_for_another_submission_is_refused() {
        let mut trace = FrameTrace::new();
        let mut ledger = crate::ContentLedger::new();
        let id = submitted_pair(&mut trace, &mut ledger, OutputTarget::Buffer(0), 1, 1);
        let mut released = ledger.released(OutputTarget::Buffer(0)).unwrap();
        released.submission.id = SubmissionId(99);
        assert_eq!(
            trace.close_released(&released, Duration::from_millis(2)),
            Err(TraceError::SubmissionMismatch(id))
        );
        assert_eq!(trace.open_len(), 1, "the record is untouched");
        // A second close of a closed record is refused, not applied twice.
        released.submission.id = SubmissionId(1);
        trace
            .close_released(&released, Duration::from_millis(3))
            .unwrap();
        assert_eq!(
            trace.close_released(&released, Duration::from_millis(4)),
            Err(TraceError::UnknownFrame(id))
        );
    }

    #[test]
    fn retained_content_is_bounded_by_entries_not_only_by_records() {
        let mut trace = FrameTrace::new();
        let per_frame = crate::MAX_CONTENT_PER_SUBMISSION;
        let frames = MAX_COMPLETED_ENTRIES / per_frame + 5;
        for index in 0..frames {
            let entries: Vec<_> = (1..=per_frame as u64)
                .map(|surface| PresentedContent {
                    surface: super::super::NodeId(surface),
                    generation: 1,
                    zero_copy: false,
                })
                .collect();
            let at = Duration::from_millis(index as u64);
            let id = trace.begin(at, entries).unwrap().id;
            trace.dropped(id, at, DropReason::Superseded).unwrap();
        }
        let kept: usize = trace.completed().map(|record| record.content.len()).sum();
        assert!(kept <= MAX_COMPLETED_ENTRIES, "{kept} entries retained");
        assert_eq!(trace.completed_len(), MAX_COMPLETED_ENTRIES / per_frame);
        assert_eq!(trace.stats().evicted, 5);
    }

    #[test]
    fn hostile_content_is_rejected_before_a_trace_id_is_consumed() {
        let mut trace = FrameTrace::new();
        assert!(matches!(
            trace.begin(
                Duration::ZERO,
                vec![PresentedContent {
                    surface: super::super::NodeId(0),
                    generation: 1,
                    zero_copy: false,
                }]
            ),
            Err(TraceError::InvalidContent(LedgerError::InvalidSurface(_)))
        ));
        let id = trace.begin(Duration::ZERO, vec![]).unwrap().id;
        assert_eq!(id, TraceFrameId(1));
    }

    #[test]
    fn trace_is_send_and_sync() {
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<FrameTrace>();
    }
}
