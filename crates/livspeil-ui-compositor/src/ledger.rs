// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: MPL-2.0

//! Exact content identity across an output submission.
//!
//! The output backend may release or show a buffer long after Live submitted
//! it, and a newer submission may replace an older one on the same target.
//! [`ContentLedger`] keeps the content generations that belonged to each
//! target until that exact target reaches a terminal boundary. It does not
//! infer "the latest window" at callback time, which is the class of race
//! that makes presentation feedback and frame traces lie.
//!
//! The ledger is headless and owns only bounded, copyable identity data. It
//! has no file descriptors, GPU objects, clocks or callbacks. The output
//! adapter supplies a target, route and content list at submission time, and
//! asks for the matching [`ShownSubmission`] or [`ReleasedSubmission`] later.

use std::collections::BTreeMap;
use std::sync::Arc;

use super::{ContentId, NodeId, Route, TraceFrameId};

/// Maximum number of output targets that may be pending at once.
pub const MAX_PENDING_SUBMISSIONS: usize = 64;
/// Maximum number of visible content identities attached to one submission.
pub const MAX_CONTENT_PER_SUBMISSION: usize = 4096;

/// An output target whose identity cannot collide between composed and direct
/// paths.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum OutputTarget {
    /// A compositor-owned output buffer.
    Buffer(u64),
    /// A client-owned buffer shown directly.
    Client(ContentId),
}

/// One retained-scene surface contribution in an output submission.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct PresentedContent {
    /// Scene surface identity.
    pub surface: NodeId,
    /// Content generation captured at the client commit boundary.
    pub generation: u64,
    /// Whether this contribution reached the output without composition.
    pub zero_copy: bool,
}

/// The content of one frame, validated and shared: the trace record, the
/// submission and the shown or released report all hold the same slice, so a
/// frame's identity is built once and never copied per stage.
pub type SharedContent = Arc<[PresentedContent]>;

/// Stable identity assigned to one output submission.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SubmissionId(pub u64);

/// The content and route captured when a target was submitted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Submission {
    /// Ledger identity of this submission.
    pub id: SubmissionId,
    /// Output target that carries it.
    pub target: OutputTarget,
    /// Composed or direct route.
    pub route: Route,
    /// Exact surfaces and generations visible in the output frame.
    pub content: SharedContent,
    /// The frame-trace record of the frame this submission carries, which
    /// ends together with it (see `FrameTrace::close_released`).
    pub trace: Option<TraceFrameId>,
}

/// A submission removed before it reached a shown boundary.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReleasedSubmission {
    /// The removed submission.
    pub submission: Submission,
    /// Why the output stopped carrying it.
    pub reason: ReleaseReason,
}

/// Why a pending submission was released.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReleaseReason {
    /// A newer submission replaced it on the same target.
    Replaced,
    /// The output released the target without showing it.
    OutputReleased,
    /// The output rejected a direct-scanout submission.
    OutputRefused,
    /// The output epoch was reset or paused.
    Reset,
}

/// A submission removed by the exact output `Shown` boundary.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShownSubmission {
    /// The content identities that were actually shown.
    pub submission: Submission,
    /// Monotonic output timestamp, supplied by the adapter.
    pub presented_at: Option<std::time::Duration>,
    /// Output sequence, when the backend supplied one.
    pub sequence: Option<u64>,
}

/// Result of submitting a target. A replacement is returned to the caller so
/// its content can be traced as discarded without guessing from later state.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SubmitResult {
    /// The newly assigned submission.
    pub submission: Submission,
    /// The prior target occupant, if this target was already pending.
    pub replaced: Option<ReleasedSubmission>,
}

/// Why a ledger operation was rejected without changing ledger state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LedgerError {
    /// The ledger has reached its bounded pending-target limit.
    TooManyPending,
    /// A submission has more than the bounded number of content identities.
    TooManyContent,
    /// A surface identity cannot be the retained-scene root.
    InvalidSurface(NodeId),
    /// A generation of zero cannot identify committed content.
    InvalidGeneration,
    /// The same surface was attached twice to one output frame.
    DuplicateSurface(NodeId),
    /// Content is not in strictly ascending surface order.
    UnorderedContent,
    /// Submission identifiers are exhausted.
    IdExhausted,
}

impl std::fmt::Display for LedgerError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self:?}")
    }
}

impl std::error::Error for LedgerError {}

/// Bounded counters exposed to diagnostics without exposing mutable ledger
/// state.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LedgerStats {
    /// Number of accepted submissions.
    pub submitted: u64,
    /// Number of submissions that reached the shown boundary.
    pub shown: u64,
    /// Number of submissions released before being shown.
    pub released: u64,
    /// Number of submissions replaced by a newer target occupant.
    pub replaced: u64,
}

/// Exact output-to-content ownership for pending frames.
#[derive(Clone, Debug)]
pub struct ContentLedger {
    pending: BTreeMap<OutputTarget, Submission>,
    next_id: u64,
    stats: LedgerStats,
}

impl ContentLedger {
    /// Construct an empty ledger.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Current bounded counters.
    #[must_use]
    pub const fn stats(&self) -> LedgerStats {
        self.stats
    }

    /// Number of output targets currently waiting for a terminal boundary.
    #[must_use]
    pub fn pending_len(&self) -> usize {
        self.pending.len()
    }

    /// Whether an output target currently has a pending submission.
    #[must_use]
    pub fn contains(&self, target: OutputTarget) -> bool {
        self.pending.contains_key(&target)
    }

    /// Read the exact pending submission for one output target.
    #[must_use]
    pub fn pending(&self, target: OutputTarget) -> Option<&Submission> {
        self.pending.get(&target)
    }

    /// Iterate over all pending submissions in deterministic target order.
    pub fn pending_submissions(&self) -> impl Iterator<Item = &Submission> {
        self.pending.values()
    }

    /// Capture one exact output submission.
    pub fn submit(
        &mut self,
        target: OutputTarget,
        route: Route,
        content: SharedContent,
        trace: Option<TraceFrameId>,
    ) -> Result<SubmitResult, LedgerError> {
        check_content(&content)?;
        if !self.pending.contains_key(&target) && self.pending.len() >= MAX_PENDING_SUBMISSIONS {
            return Err(LedgerError::TooManyPending);
        }
        let id = self.allocate_id()?;
        let submission = Submission {
            id,
            target,
            route,
            content,
            trace,
        };
        let replaced = self.pending.insert(target, submission.clone()).map(|old| {
            self.stats.released = self.stats.released.saturating_add(1);
            self.stats.replaced = self.stats.replaced.saturating_add(1);
            ReleasedSubmission {
                submission: old,
                reason: ReleaseReason::Replaced,
            }
        });
        self.stats.submitted = self.stats.submitted.saturating_add(1);
        Ok(SubmitResult {
            submission,
            replaced,
        })
    }

    /// Complete the exact target at the output's shown boundary.
    pub fn shown(
        &mut self,
        target: OutputTarget,
        presented_at: Option<std::time::Duration>,
        sequence: Option<u64>,
    ) -> Option<ShownSubmission> {
        let submission = self.pending.remove(&target)?;
        self.stats.shown = self.stats.shown.saturating_add(1);
        Some(ShownSubmission {
            submission,
            presented_at,
            sequence,
        })
    }

    /// Release one exact target without treating it as shown.
    pub fn released(&mut self, target: OutputTarget) -> Option<ReleasedSubmission> {
        self.released_as(target, ReleaseReason::OutputReleased)
    }

    /// Release one exact target with an adapter-supplied forensic reason.
    pub fn released_as(
        &mut self,
        target: OutputTarget,
        reason: ReleaseReason,
    ) -> Option<ReleasedSubmission> {
        let submission = self.pending.remove(&target)?;
        self.stats.released = self.stats.released.saturating_add(1);
        Some(ReleasedSubmission { submission, reason })
    }

    /// Release every pending target at a pause or output-epoch reset.
    pub fn reset(&mut self) -> Vec<ReleasedSubmission> {
        let pending = std::mem::take(&mut self.pending);
        let mut released = Vec::with_capacity(pending.len());
        for submission in pending.into_values() {
            self.stats.released = self.stats.released.saturating_add(1);
            released.push(ReleasedSubmission {
                submission,
                reason: ReleaseReason::Reset,
            });
        }
        released
    }

    fn allocate_id(&mut self) -> Result<SubmissionId, LedgerError> {
        let id = self.next_id;
        if id == 0 {
            return Err(LedgerError::IdExhausted);
        }
        self.next_id = id.checked_add(1).ok_or(LedgerError::IdExhausted)?;
        Ok(SubmissionId(id))
    }
}

impl Default for ContentLedger {
    fn default() -> Self {
        Self {
            pending: BTreeMap::new(),
            next_id: 1,
            stats: LedgerStats::default(),
        }
    }
}

/// Validate `content` and share it: sorted by surface, at most
/// [`MAX_CONTENT_PER_SUBMISSION`] entries, no root surface, no zero
/// generation and no surface twice.
pub fn shared_content(mut content: Vec<PresentedContent>) -> Result<SharedContent, LedgerError> {
    if content.len() > MAX_CONTENT_PER_SUBMISSION {
        return Err(LedgerError::TooManyContent);
    }
    content.sort_unstable_by_key(|entry| entry.surface);
    check_content(&content)?;
    Ok(content.into())
}

/// The same rules as [`shared_content`] for content already in surface order
/// (a shared slice is never reordered): rejects what is not strictly ordered.
fn check_content(content: &[PresentedContent]) -> Result<(), LedgerError> {
    if content.len() > MAX_CONTENT_PER_SUBMISSION {
        return Err(LedgerError::TooManyContent);
    }
    for (index, entry) in content.iter().enumerate() {
        if entry.surface == NodeId(0) {
            return Err(LedgerError::InvalidSurface(entry.surface));
        }
        if entry.generation == 0 {
            return Err(LedgerError::InvalidGeneration);
        }
        if let Some(next) = content.get(index + 1) {
            if next.surface == entry.surface {
                return Err(LedgerError::DuplicateSurface(entry.surface));
            }
            if next.surface < entry.surface {
                return Err(LedgerError::UnorderedContent);
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const WINDOW: NodeId = NodeId(7);

    impl ContentLedger {
        fn submit_vec(
            &mut self,
            target: OutputTarget,
            route: Route,
            content: Vec<PresentedContent>,
        ) -> Result<SubmitResult, LedgerError> {
            self.submit(target, route, shared_content(content)?, None)
        }
    }

    fn content(surface: NodeId, generation: u64) -> PresentedContent {
        PresentedContent {
            surface,
            generation,
            zero_copy: false,
        }
    }

    #[test]
    fn delayed_targets_keep_their_exact_generations_separate() {
        let mut ledger = ContentLedger::new();
        let first = ledger
            .submit_vec(
                OutputTarget::Buffer(1),
                Route::Composed,
                vec![content(WINDOW, 10)],
            )
            .unwrap();
        let second = ledger
            .submit_vec(
                OutputTarget::Buffer(2),
                Route::Composed,
                vec![content(WINDOW, 11)],
            )
            .unwrap();
        let shown = ledger
            .shown(
                OutputTarget::Buffer(2),
                Some(std::time::Duration::from_millis(8)),
                Some(4),
            )
            .unwrap();
        assert_eq!(shown.submission.id, second.submission.id);
        assert_eq!(*shown.submission.content, [content(WINDOW, 11)]);
        assert_eq!(
            ledger
                .released(OutputTarget::Buffer(1))
                .unwrap()
                .submission
                .id,
            first.submission.id
        );
        assert_eq!(ledger.stats().shown, 1);
    }

    #[test]
    fn replacement_returns_the_discarded_identity_before_new_submission_is_shown() {
        let mut ledger = ContentLedger::new();
        let first = ledger
            .submit_vec(
                OutputTarget::Client(ContentId(3)),
                Route::Scanout,
                vec![content(WINDOW, 1)],
            )
            .unwrap();
        let second = ledger
            .submit_vec(
                OutputTarget::Client(ContentId(3)),
                Route::Scanout,
                vec![content(WINDOW, 2)],
            )
            .unwrap();
        let replaced = second.replaced.unwrap();
        assert_eq!(replaced.reason, ReleaseReason::Replaced);
        assert_eq!(replaced.submission.id, first.submission.id);
        assert_eq!(ledger.stats().replaced, 1);
        assert_eq!(
            ledger
                .shown(OutputTarget::Client(ContentId(3)), None, None)
                .unwrap()
                .submission
                .id,
            second.submission.id
        );
    }

    #[test]
    fn target_kinds_cannot_collide_and_late_boundaries_are_ignored() {
        let mut ledger = ContentLedger::new();
        ledger
            .submit_vec(
                OutputTarget::Buffer(3),
                Route::Composed,
                vec![content(WINDOW, 3)],
            )
            .unwrap();
        ledger
            .submit_vec(
                OutputTarget::Client(ContentId(3)),
                Route::Scanout,
                vec![content(WINDOW, 4)],
            )
            .unwrap();
        assert!(ledger.shown(OutputTarget::Buffer(4), None, None).is_none());
        assert_eq!(ledger.pending_len(), 2);
    }

    #[test]
    fn invalid_content_is_rejected_atomically() {
        let mut ledger = ContentLedger::new();
        ledger
            .submit_vec(
                OutputTarget::Buffer(1),
                Route::Composed,
                vec![content(WINDOW, 5)],
            )
            .unwrap();
        let before = ledger.stats();
        assert_eq!(
            ledger.submit_vec(
                OutputTarget::Buffer(1),
                Route::Composed,
                vec![content(NodeId(0), 6)],
            ),
            Err(LedgerError::InvalidSurface(NodeId(0)))
        );
        assert_eq!(ledger.stats(), before);
        assert_eq!(ledger.pending_len(), 1);
        assert_eq!(
            ledger
                .shown(OutputTarget::Buffer(1), None, None)
                .unwrap()
                .submission
                .content[..],
            [content(WINDOW, 5)]
        );
    }

    #[test]
    fn duplicate_surfaces_and_zero_generations_are_rejected() {
        let mut ledger = ContentLedger::new();
        assert_eq!(
            ledger.submit_vec(
                OutputTarget::Buffer(1),
                Route::Composed,
                vec![content(WINDOW, 1), content(WINDOW, 2)],
            ),
            Err(LedgerError::DuplicateSurface(WINDOW))
        );
        assert_eq!(
            ledger.submit_vec(
                OutputTarget::Buffer(1),
                Route::Composed,
                vec![content(WINDOW, 0)],
            ),
            Err(LedgerError::InvalidGeneration)
        );
        assert!(ledger.pending_len() == 0);
    }

    #[test]
    fn content_capacity_is_bounded_before_the_target_is_replaced() {
        let mut ledger = ContentLedger::new();
        ledger
            .submit_vec(
                OutputTarget::Buffer(1),
                Route::Composed,
                vec![content(WINDOW, 1)],
            )
            .unwrap();
        let oversized = (1..=MAX_CONTENT_PER_SUBMISSION as u64 + 1)
            .map(|surface| content(NodeId(surface), 1))
            .collect();
        assert_eq!(
            ledger.submit_vec(OutputTarget::Buffer(1), Route::Composed, oversized),
            Err(LedgerError::TooManyContent)
        );
        assert_eq!(ledger.pending_len(), 1);
        assert_eq!(
            ledger
                .shown(OutputTarget::Buffer(1), None, None)
                .unwrap()
                .submission
                .content[..],
            [content(WINDOW, 1)]
        );
    }

    #[test]
    fn reset_releases_each_target_once_and_late_events_do_not_resurrect_it() {
        let mut ledger = ContentLedger::new();
        for target in [OutputTarget::Buffer(1), OutputTarget::Buffer(2)] {
            ledger
                .submit_vec(target, Route::Composed, vec![content(WINDOW, 1)])
                .unwrap();
        }
        let released = ledger.reset();
        assert_eq!(released.len(), 2);
        assert!(
            released
                .iter()
                .all(|entry| entry.reason == ReleaseReason::Reset)
        );
        assert!(ledger.reset().is_empty());
        assert!(ledger.shown(OutputTarget::Buffer(1), None, None).is_none());
        assert_eq!(ledger.pending_len(), 0);
        assert_eq!(ledger.stats().released, 2);
    }

    #[test]
    fn refusal_keeps_distinct_reason_and_pending_identity() {
        let mut ledger = ContentLedger::new();
        let submitted = ledger
            .submit_vec(
                OutputTarget::Client(super::super::ContentId(4)),
                Route::Scanout,
                vec![content(WINDOW, 3)],
            )
            .unwrap();
        assert_eq!(
            ledger
                .pending(OutputTarget::Client(super::super::ContentId(4)))
                .map(|pending| pending.id),
            Some(submitted.submission.id)
        );
        assert_eq!(ledger.pending_submissions().count(), 1);
        let refused = ledger
            .released_as(
                OutputTarget::Client(super::super::ContentId(4)),
                ReleaseReason::OutputRefused,
            )
            .unwrap();
        assert_eq!(refused.reason, ReleaseReason::OutputRefused);
        assert!(ledger.pending_submissions().next().is_none());
    }

    #[test]
    fn pending_capacity_is_bounded() {
        let mut ledger = ContentLedger::new();
        for id in 0..MAX_PENDING_SUBMISSIONS {
            ledger
                .submit_vec(
                    OutputTarget::Buffer(id as u64),
                    Route::Composed,
                    vec![content(NodeId(id as u64 + 1), 1)],
                )
                .unwrap();
        }
        assert_eq!(
            ledger.submit_vec(
                OutputTarget::Buffer(MAX_PENDING_SUBMISSIONS as u64),
                Route::Composed,
                vec![content(NodeId(10_000), 1)],
            ),
            Err(LedgerError::TooManyPending)
        );
        assert_eq!(ledger.pending_len(), MAX_PENDING_SUBMISSIONS);
    }

    #[test]
    fn content_is_canonically_sorted_for_deterministic_traces() {
        let mut ledger = ContentLedger::new();
        let shown = ledger
            .submit_vec(
                OutputTarget::Buffer(1),
                Route::Composed,
                vec![content(NodeId(9), 1), content(NodeId(2), 1)],
            )
            .unwrap();
        assert_eq!(
            shown.submission.content[..],
            [content(NodeId(2), 1), content(NodeId(9), 1)]
        );
    }

    #[test]
    fn ledger_is_send_and_sync() {
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<ContentLedger>();
    }
}
