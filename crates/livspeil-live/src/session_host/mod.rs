// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The Linux session host: Live on the seat, with no window (spec slice
//! T2).
//!
//! The Floor owns the seat, the screen and input; this host owns the UI's
//! clock and renderer, and crosses that boundary only through
//! [`FromSession`] and [`ToSession`](livspeil_floor::session::ToSession).
//!
//! Frames: the app is drawn only when it needs a frame, Live holds a free
//! screen buffer, and no frame is on its way to the screen: after a frame
//! is presented, the next waits for the vblank that showed it
//! ([`FromSession::Shown`]), so Live never draws faster than the screen.
//! Time comes from the real clock through the app's [`FrameScheduler`],
//! at the screen's refresh. While nothing needs drawing the host sleeps
//! until the Floor or an app says something; pausing (another console)
//! stops frames until the seat comes back.
//!
//! Direct scanout: when one opaque app picture is the whole screen and
//! nothing is drawn over it (`covering_surface`; the pointer on the
//! cursor plane), its GPU buffer goes to the screen as it is
//! (`ToSession::Scanout`) and no frame is drawn. The buffer goes back to
//! its client only once the screen let go of it. One the Floor refuses
//! is drawn from then on.
//!
//! VRR: asked for while an app is the whole screen (as for direct
//! scanout, whether or not its buffer goes to the screen as it is) and,
//! by default, draws steadily; off otherwise (`ToSession::Vrr`; the rule
//! is decided by the headless [`Presenter`]). The loop wakes when it should
//! go off after an idle,
//! even with nothing to draw.
//!
//! Damage: each frame is compared with the one before
//! ([`DamageTracker`]); a buffer is drawn only where it differs from what
//! the frame needs (the damage of the frames since it was last drawn,
//! [`DamageHistory`]), over what it shows, and not at all when nothing
//! visible changed. A new screen, a new scale, or the seat coming back
//! draws every buffer whole first.
//!
//! Apps: the Floor's Wayland server runs as in nested Live
//! ([`crate::nested::serve`]): `--spawn` and the launcher start apps as
//! its clients once the session's GPU is known, and their pictures (GPU
//! buffers with no copy, explicit sync) are drawn into each frame.

mod overlay;
mod settings;
mod timing;

pub use settings::Settings;

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use livspeil_floor::session::{
    DamageRect, Frame, FromSession, PointerInput, SessionOutput, ToSession,
};
use livspeil_ui_compositor::{
    ContentId, ContentKind as PresentContentKind, ContentLedger, Covering, DropReason, FrameState,
    FrameTrace, LedgerError, LedgerStats, MAX_OPEN_FRAMES, MAX_PENDING_SUBMISSIONS, NodeId,
    OutputController, OutputError, OutputPlan, OutputTarget, PresentDecision, PresentedContent,
    PresenterInput, RefreshMode, ReleaseReason, Route, Submission, SubmissionId, Terminal,
    TraceError, TraceFrameId, TraceStats, WaitReason,
};
use livspeil_ui_core::{
    App, Damage, DamageHistory, DamageTracker, EntityId, FrameScheduler, Model, PointerGrab,
    covering_surface,
};
use livspeil_ui_host_winit::{SceneRenderer, SurfaceSource, wgpu};

use crate::mode::{Drawn, FrameMark};
use livspeil_ui_layout::Size;

use crate::Live;
use crate::nested::serve;
use crate::nested::server::{
    FloorSender, PresentationDiscardReason, PresentedWindow, ServerOptions, ToFloor, WindowId,
};
use crate::pictures::Direct;
use crate::pointer;
use crate::seat::{Acceleration, Pointer, SeatOptions, Vrr};
use crate::session::{SessionScreen, targets};
use crate::session_environment::SessionEnvironment;
use crate::session_gpu::SessionGpu;
use crate::session_input::SessionInput;

/// How many frames of damage are kept: more than buffers, so a buffer
/// left out for a frame or two is still drawn in part.
const DAMAGE_FRAMES: usize = 8;

static NEXT_SESSION_ID: AtomicU64 = AtomicU64::new(1);

fn next_session_id() -> u64 {
    (u64::from(std::process::id()) << 32)
        | (NEXT_SESSION_ID.fetch_add(1, Ordering::Relaxed) & u64::from(u32::MAX))
}

/// How long the host sleeps at most when nothing needs drawing.
const IDLE: Duration = Duration::from_millis(500);

/// Input events that can wait for a later vblank before their latency is
/// observed. A malicious or malfunctioning seat must not grow this queue
/// without bound while the output is paused.
const MAX_PENDING_INPUTS: usize = 256;
/// Input-to-present samples retained for percentile diagnostics. This is a
/// ring, not a growing history: long-lived sessions keep bounded memory.
const MAX_INPUT_LATENCY_SAMPLES: usize = 1024;

#[derive(Debug, Default)]
struct PollSignal {
    stop: bool,
    submitted: bool,
    error: Option<String>,
}

impl PollSignal {
    fn record_failure(&mut self, error: String) {
        if self.error.is_none() {
            self.error = Some(error);
        }
    }
}

/// Drives wgpu completion callbacks away from the session/input thread.
///
/// wgpu callbacks are delivered by `Device::poll`, but waiting for them on
/// the UI thread couples input latency to GPU execution time. This worker is
/// submission-driven: it sleeps on a condition variable while idle, then
/// waits for submitted queue work and lets the existing callbacks wake the
/// normal session loop.
struct GpuPoller {
    signal: Arc<(Mutex<PollSignal>, Condvar)>,
    thread: Option<JoinHandle<()>>,
}

#[derive(Debug, Default)]
struct InputLatency {
    samples: Vec<Duration>,
    next: usize,
    total: u64,
    dropped: u64,
}

impl InputLatency {
    fn record(&mut self, latency: Duration) {
        self.total = self.total.saturating_add(1);
        if self.samples.len() < MAX_INPUT_LATENCY_SAMPLES {
            self.samples.push(latency);
            return;
        }
        self.samples[self.next] = latency;
        self.next = (self.next + 1) % MAX_INPUT_LATENCY_SAMPLES;
        self.dropped = self.dropped.saturating_add(1);
    }

    fn summary(&self) -> Option<(Duration, Duration, Duration, Duration)> {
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
    fn record_until(&mut self, pending: &mut VecDeque<Duration>, presented_at: Duration) {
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

    fn log(&self, session_id: u64) {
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
struct VblankStats {
    screen: Option<u64>,
    last_sequence: Option<u32>,
    shown: u64,
    missed: u64,
    without_sequence: u64,
}

/// The host adapter for the headless output-content ledger.
///
/// [`ContentLedger`] owns exact target-to-content identity and terminal
/// transitions. This adapter translates the Floor-facing window type and
/// keeps the host's sampled identity log at the platform boundary. Keeping
/// that translation here prevents the Wayland server's mutable window state
/// from being consulted after an output callback arrives.
#[derive(Debug)]
struct PresentationLedger {
    inner: ContentLedger,
    trace: FrameTrace,
    open_traces: HashSet<TraceFrameId>,
    trace_by_submission: HashMap<SubmissionId, TraceFrameId>,
    session_id: u64,
    trace_counts: HashMap<WindowId, u64>,
    trace_suppressed: u64,
}

#[derive(Debug)]
enum PresentationLedgerError {
    Ledger(LedgerError),
    Trace(TraceError),
    MissingTrace(SubmissionId),
    DuplicateTrace(SubmissionId),
    TooManySubmissionTraces,
    TraceContentChanged(TraceFrameId),
}

impl std::fmt::Display for PresentationLedgerError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Ledger(error) => write!(f, "content ledger: {error}"),
            Self::Trace(error) => write!(f, "frame trace: {error}"),
            Self::MissingTrace(id) => write!(f, "no frame trace for submission {id:?}"),
            Self::DuplicateTrace(id) => write!(f, "submission {id:?} already has a frame trace"),
            Self::TooManySubmissionTraces => write!(f, "too many pending submission traces"),
            Self::TraceContentChanged(id) => {
                write!(f, "frame trace {id:?} content changed before submission")
            }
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
fn sampled(count: u64) -> bool {
    count <= 4 || count.is_power_of_two()
}

impl Default for PresentationLedger {
    fn default() -> Self {
        Self::new(0)
    }
}

impl PresentationLedger {
    fn new(session_id: u64) -> Self {
        Self {
            inner: ContentLedger::new(),
            trace: FrameTrace::new(),
            open_traces: HashSet::new(),
            trace_by_submission: HashMap::new(),
            session_id,
            trace_counts: HashMap::new(),
            trace_suppressed: 0,
        }
    }

    fn target(frame: Frame) -> OutputTarget {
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
        for content in submission.content.iter().copied() {
            self.trace(
                frame,
                submission.id.0,
                PresentedWindow {
                    window: WindowId(content.surface.0),
                    generation: content.generation,
                    zero_copy: content.zero_copy,
                },
                outcome,
            );
        }
    }

    fn windows(submission: Submission) -> Vec<PresentedWindow> {
        submission
            .content
            .into_iter()
            .map(|content| PresentedWindow {
                window: WindowId(content.surface.0),
                generation: content.generation,
                zero_copy: content.zero_copy,
            })
            .collect()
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
    /// visible list is in stacking order). Every build and every comparison
    /// goes through here, so the two sides cannot disagree about order.
    fn content(windows: &[PresentedWindow]) -> Vec<PresentedContent> {
        let mut content: Vec<_> = windows
            .iter()
            .copied()
            .map(|window| PresentedContent {
                surface: NodeId(window.window.0),
                generation: window.generation,
                zero_copy: window.zero_copy,
            })
            .collect();
        content.sort_by_key(|entry| entry.surface);
        content
    }

    fn begin(
        &mut self,
        windows: &[PresentedWindow],
        at: Duration,
    ) -> Result<TraceFrameId, PresentationLedgerError> {
        if self.open_traces.len() >= MAX_OPEN_FRAMES {
            return Err(PresentationLedgerError::Trace(TraceError::TooManyOpen));
        }
        let id = self.trace.begin(at, Self::content(windows))?;
        self.open_traces.insert(id);
        Ok(id)
    }

    fn ready(&mut self, id: TraceFrameId, at: Duration) -> Result<(), PresentationLedgerError> {
        Ok(self.trace.ready(id, at)?)
    }

    fn dropped(
        &mut self,
        id: TraceFrameId,
        at: Duration,
        reason: DropReason,
        content: &[PresentedWindow],
    ) -> Result<Vec<PresentedWindow>, PresentationLedgerError> {
        let Some(record) = self.trace.open().find(|record| record.id == id) else {
            return Err(PresentationLedgerError::Trace(TraceError::UnknownFrame(id)));
        };
        if record.content != Self::content(content) {
            return Err(PresentationLedgerError::TraceContentChanged(id));
        }
        self.trace.dropped(id, at, reason)?;
        self.open_traces.remove(&id);
        Ok(self.unreferenced_terminal_identities(content.iter().copied()))
    }

    fn submit(
        &mut self,
        frame: Frame,
        trace_id: TraceFrameId,
        windows: Vec<PresentedWindow>,
        at: Duration,
    ) -> Result<Vec<PresentedWindow>, PresentationLedgerError> {
        let content = Self::content(&windows);
        let target = Self::target(frame);
        let route = Self::route(frame);
        let Some(record) = self.trace.open().find(|record| record.id == trace_id) else {
            return Err(PresentationLedgerError::Trace(TraceError::UnknownFrame(
                trace_id,
            )));
        };
        if record.state != FrameState::Open || record.ready_at.is_none() {
            return Err(PresentationLedgerError::Trace(
                TraceError::InvalidTransition {
                    frame: trace_id,
                    state: record.state,
                    operation: "submitted",
                },
            ));
        }
        if record.content != content {
            return Err(PresentationLedgerError::TraceContentChanged(trace_id));
        }
        if self.trace_by_submission.len() >= MAX_PENDING_SUBMISSIONS && !self.inner.contains(target)
        {
            return Err(PresentationLedgerError::TooManySubmissionTraces);
        }
        let result = self.inner.submit(target, route, content)?;

        if let Err(error) = self.trace.submitted(
            trace_id,
            result.submission.id,
            result.submission.target,
            result.submission.route,
            at,
        ) {
            // The trace is opened and readied by this adapter immediately
            // before submit, so this is defensive recovery for an invariant
            // violation rather than a normal renderer path. Remove the
            // accepted target and terminate the trace before reporting it.
            let _ = self.inner.released(result.submission.target);
            let _ = self.trace.dropped(trace_id, at, DropReason::RenderFailure);
            self.open_traces.remove(&trace_id);
            return Err(error.into());
        }
        if self
            .trace_by_submission
            .insert(result.submission.id, trace_id)
            .is_some()
        {
            let _ = self.inner.released(result.submission.target);
            let _ = self.trace.dropped(trace_id, at, DropReason::RenderFailure);
            self.open_traces.remove(&trace_id);
            return Err(PresentationLedgerError::DuplicateTrace(
                result.submission.id,
            ));
        }
        let mut discarded = Vec::new();
        if let Some(replaced) = result.replaced.as_ref() {
            self.finish_released(replaced, at)?;
            self.trace_submission(frame, &replaced.submission, "replaced-before-release");
            discarded.extend(Self::windows(replaced.submission.clone()));
        }
        self.trace_submission(frame, &result.submission, "submitted");
        Ok(self.unreferenced_terminal_identities(discarded))
    }

    fn take(
        &mut self,
        frame: Frame,
        presented_at: Option<Duration>,
        sequence: Option<u64>,
        at: Duration,
    ) -> Result<Option<Vec<PresentedWindow>>, PresentationLedgerError> {
        let target = Self::target(frame);
        let Some(pending) = self.inner.pending(target) else {
            return Ok(None);
        };
        let submission_id = pending.id;
        let trace_id = *self
            .trace_by_submission
            .get(&submission_id)
            .ok_or(PresentationLedgerError::MissingTrace(submission_id))?;
        let shown = self.inner.shown(target, presented_at, sequence);
        let Some(shown) = shown else {
            return Ok(None);
        };
        if let Err(error) = self
            .trace
            .shown(trace_id, at, shown.presented_at, shown.sequence)
        {
            self.trace_by_submission.remove(&shown.submission.id);
            self.open_traces.remove(&trace_id);
            return Err(error.into());
        }
        self.trace_by_submission.remove(&shown.submission.id);
        self.open_traces.remove(&trace_id);
        self.trace_submission(frame, &shown.submission, "shown");
        Ok(Some(Self::windows(shown.submission)))
    }

    fn remove(
        &mut self,
        frame: Frame,
        at: Duration,
        reason: ReleaseReason,
    ) -> Result<Vec<PresentedWindow>, PresentationLedgerError> {
        let target = Self::target(frame);
        let Some(pending) = self.inner.pending(target) else {
            return Ok(Vec::new());
        };
        if !self.trace_by_submission.contains_key(&pending.id) {
            return Err(PresentationLedgerError::MissingTrace(pending.id));
        }
        if let Some(released) = self.inner.released_as(target, reason) {
            self.finish_released(&released, at)?;
            self.trace_submission(frame, &released.submission, "released-before-shown");
            return Ok(self.unreferenced_terminal_identities(Self::windows(released.submission)));
        }
        Ok(Vec::new())
    }

    fn clear(&mut self, at: Duration) -> Result<Vec<PresentedWindow>, PresentationLedgerError> {
        for pending in self.inner.pending_submissions() {
            if !self.trace_by_submission.contains_key(&pending.id) {
                return Err(PresentationLedgerError::MissingTrace(pending.id));
            }
        }
        let mut discarded = Vec::new();
        for released in self.inner.reset() {
            let frame = Self::frame(released.submission.target);
            self.finish_released(&released, at)?;
            self.trace_submission(frame, &released.submission, "screen-epoch-reset");
            discarded.extend(Self::windows(released.submission));
        }
        let open: Vec<_> = self.open_traces.iter().copied().collect();
        for trace_id in open {
            let Some(record) = self.trace.open().find(|record| record.id == trace_id) else {
                return Err(PresentationLedgerError::Trace(TraceError::UnknownFrame(
                    trace_id,
                )));
            };
            discarded.extend(record.content.iter().map(|content| PresentedWindow {
                window: WindowId(content.surface.0),
                generation: content.generation,
                zero_copy: content.zero_copy,
            }));
            self.trace.dropped(trace_id, at, DropReason::Reset)?;
            self.open_traces.remove(&trace_id);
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
    fn recover(&mut self, at: Duration) -> Vec<PresentedWindow> {
        let at = at.max(self.terminal_time());
        let mut windows: Vec<PresentedWindow> = self
            .inner
            .pending_submissions()
            .flat_map(|submission| submission.content.iter())
            .chain(self.trace.open().flat_map(|record| record.content.iter()))
            .map(|content| PresentedWindow {
                window: WindowId(content.surface.0),
                generation: content.generation,
                zero_copy: content.zero_copy,
            })
            .collect();
        windows.sort_by_key(|window| (window.window, window.generation, window.zero_copy));
        windows.dedup_by_key(|window| (window.window, window.generation));
        if self.clear(at).is_err() {
            self.inner = ContentLedger::new();
            self.trace = FrameTrace::new();
            self.open_traces.clear();
            self.trace_by_submission.clear();
        }
        windows
    }

    fn terminal_time(&self) -> Duration {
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

    fn finish_released(
        &mut self,
        released: &livspeil_ui_compositor::ReleasedSubmission,
        at: Duration,
    ) -> Result<(), PresentationLedgerError> {
        let submission_id = released.submission.id;
        let trace_id = *self
            .trace_by_submission
            .get(&submission_id)
            .ok_or(PresentationLedgerError::MissingTrace(submission_id))?;
        if let Err(error) = self.trace.released(trace_id, at, released.reason) {
            self.trace_by_submission.remove(&submission_id);
            self.open_traces.remove(&trace_id);
            return Err(error.into());
        }
        self.trace_by_submission.remove(&submission_id);
        self.open_traces.remove(&trace_id);
        Ok(())
    }

    fn pending_len(&self) -> usize {
        self.inner.pending_len()
    }

    fn stats(&self) -> LedgerStats {
        self.inner.stats()
    }

    fn trace_stats(&self) -> TraceStats {
        self.trace.stats()
    }

    fn log(&self) {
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
            "session presentation ledger"
        );
    }
}

impl VblankStats {
    fn reset_for(&mut self, screen: u64) {
        self.screen = Some(screen);
        self.last_sequence = None;
    }

    fn record(&mut self, screen: u64, sequence: u32) {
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

    fn log(&self, session_id: u64) {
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

impl GpuPoller {
    fn start(device: &wgpu::Device, wake_tx: mpsc::Sender<()>) -> Result<Self, String> {
        let signal = Arc::new((Mutex::new(PollSignal::default()), Condvar::new()));
        let callback_signal = signal.clone();
        device.set_device_lost_callback(move |reason, message| {
            let (lock, wake) = &*callback_signal;
            if let Ok(mut state) = lock.lock() {
                state.record_failure(format!("GPU device lost ({reason:?}): {message}"));
                wake.notify_one();
            }
            let _ = wake_tx.send(());
        });
        let worker_signal = signal.clone();
        let worker_device = device.clone();
        let thread = std::thread::Builder::new()
            .name("livspeil-gpu-poller".into())
            .spawn(move || {
                loop {
                    let (lock, wake) = &*worker_signal;
                    let mut state = match lock.lock() {
                        Ok(state) => state,
                        Err(_) => return,
                    };
                    while !state.stop && !state.submitted {
                        state = match wake.wait(state) {
                            Ok(state) => state,
                            Err(_) => return,
                        };
                    }
                    if state.stop {
                        return;
                    }
                    state.submitted = false;
                    drop(state);

                    loop {
                        let result = worker_device.poll(wgpu::PollType::Wait {
                            submission_index: None,
                            timeout: Some(Duration::from_millis(100)),
                        });
                        match result {
                            Ok(_) => break,
                            Err(wgpu::PollError::Timeout) => {
                                let stop = lock.lock().map(|state| state.stop).unwrap_or(true);
                                if stop {
                                    return;
                                }
                            }
                            Err(error) => {
                                if let Ok(mut state) = lock.lock() {
                                    state.record_failure(format!(
                                        "GPU completion polling failed: {error}"
                                    ));
                                    wake.notify_one();
                                }
                                return;
                            }
                        }
                    }
                }
            })
            .map_err(|error| format!("cannot start GPU completion poller: {error}"))?;
        Ok(Self {
            signal,
            thread: Some(thread),
        })
    }

    fn failure(&self) -> Option<String> {
        let (lock, _) = &*self.signal;
        lock.lock().ok().and_then(|state| state.error.clone())
    }

    fn submitted(&self) {
        Self::wake(&self.signal);
    }

    /// Have the worker poll the device: work was submitted, or a
    /// completion callback waits for it.
    fn wake(signal: &(Mutex<PollSignal>, Condvar)) {
        let (lock, wake) = signal;
        if let Ok(mut state) = lock.lock() {
            state.submitted = true;
            wake.notify_one();
        }
    }
}

impl Drop for GpuPoller {
    fn drop(&mut self) {
        let (lock, wake) = &*self.signal;
        if let Ok(mut state) = lock.lock() {
            state.stop = true;
            wake.notify_one();
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// `seat.toml`'s pointing devices as the Floor takes them.
fn input_settings(seat: &SeatOptions) -> livspeil_floor::session::InputSettings {
    use livspeil_floor::session::{Acceleration as A, InputSettings, PointerSettings};
    let pointer = |p: &Pointer| PointerSettings {
        natural_scroll: p.natural_scroll,
        acceleration: match p.acceleration {
            Acceleration::Adaptive => A::Adaptive,
            Acceleration::Flat => A::Flat,
        },
        speed: p.speed,
        scroll_speed: p.scroll_speed,
        tap_to_click: p.tap_to_click,
    };
    InputSettings {
        mouse: pointer(&seat.mouse),
        touchpad: pointer(&seat.touchpad),
    }
}

/// Run Live on the session's screen, serving real apps: the Floor's
/// Wayland server (as nested Live does, through [`crate::nested::serve`]),
/// `spawn` started once the GPU is known, the launcher starting apps.
///
/// This function does not create a window or enter winit. It blocks until
/// the person leaves (mod+Shift+Q, `Ok`), or the Floor reports that the
/// session stopped or the output is lost.
///
/// # Errors
/// When the session, its GPU or the Wayland server cannot be set up, or a
/// frame fails.
pub fn run<R: SceneRenderer>(
    mut app: App,
    renderer: R,
    size: (f32, f32),
    mounted: crate::Mounted,
    spawn: &[String],
    settings: Settings,
    output: Output,
) -> Result<(), String> {
    // The defaults, and `--scale`, until the first look at `seat.toml`
    // (before the first frame) applies the file (D100).
    let mut seat = SeatOptions::default();
    if let Some(scale) = settings.scale {
        seat.scale = scale;
    }
    let session_id = next_session_id();
    tracing::info!(
        session_id,
        width = size.0,
        height = size.1,
        "session host starting"
    );
    // One channel wakes the loop: the session's messages and the apps'.
    let (wake_tx, wake_rx) = mpsc::channel::<()>();
    let session_wake = wake_tx.clone();
    let publish_environment = matches!(output, Output::Seat);
    let wake = move || {
        let _ = session_wake.send(());
    };
    let (output, messages) = match output {
        Output::Seat => SessionOutput::start(Default::default(), wake),
        Output::Headless(options) => SessionOutput::start_headless(options, wake),
    }
    .map_err(|e| format!("cannot start the session output: {e}"))?;
    let (live, pointer_view) = (mounted.live, mounted.pointer);
    #[allow(clippy::cast_possible_truncation)]
    let server = ServerOptions {
        output: (size.0 as i32, size.1 as i32),
        scale: 1.0,
        listen: true,
        xwayland: true,
        // Frame generations are not yet safe to report across all cached
        // scanout and pause paths. Keep wp_presentation unadvertised until
        // those paths can provide exact output identity.
        presentation: false,
        layer_shell: false,
        text_input: false,
        ..ServerOptions::default()
    };
    let app_wake = wake_tx.clone();
    let modes = mounted.modes.clone();
    let (nested, _children) = serve(&app, mounted, server, spawn, move || {
        let _ = app_wake.send(());
    })?;
    let socket = nested
        .socket_name()
        .ok_or("the session Wayland server has no socket")?
        .to_owned();
    // Do not publish a display identity merely because the protocol socket
    // exists. A session can still fail to acquire DRM, choose a connector,
    // or enter its first modeset after `serve` succeeds. The activation
    // environment becomes ours only after the first usable physical screen
    // has crossed the Floor boundary; failed startup must not advertise a
    // dead Wayland display to D-Bus-activated applications.
    let pictures = nested.pictures();
    let sender = output.sender();
    // How the mice and touchpads behave (`seat.toml`).
    sender.send(ToSession::Input(input_settings(&seat)));
    let start = Instant::now();
    app.set_viewport(Size::new(size.0, size.1));
    let mut st = State::new(nested.sender(), Size::new(size.0, size.1), seat, session_id);
    modes.add("Timing", std::rc::Rc::new(st.timing.clone()));
    st.switches = modes.switches();
    st.timeline = modes.timeline();
    st.timeline.claim();
    st.switches.offer(crate::mode::Switch::NoScanout);
    st.switches.offer(crate::mode::Switch::ShowDamage);
    let settings = settings::Watch::new(settings, &app);
    let mut host = Host {
        app,
        retained_frame: RetainedFrame::default(),
        renderer,
        st,
        pictures,
        nested,
        gpu_poller: None,
        session_environment: None,
        publish_environment,
        socket,
        sender,
        wake: wake_tx,
        start,
        live,
        pointer_view,
        settings,
    };
    host.poll_settings(true);
    loop {
        match wake_rx.recv_timeout(host.wait()) {
            Ok(()) | Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => {
                return Err("the session output stopped unexpectedly".into());
            }
        }
        if let Some(error) = host.gpu_poller.as_ref().and_then(GpuPoller::failure) {
            return Err(format!("session GPU stopped: {error}"));
        }
        // Everything waiting: the session's messages, then the apps'.
        while let Ok(message) = messages.try_recv() {
            host.session_message(message)?;
        }
        host.poll_settings(false);
        if host.pump()? == Pumped::Quit {
            // Back to the console: the seat and the apps go as this
            // returns.
            return Ok(());
        }
        host.reconcile_presenter();
        host.draw()?;
    }
}

/// The screen a session runs on.
#[derive(Debug)]
pub enum Output {
    /// The seat's: the seat taken through libseat, its monitor through
    /// DRM and its devices through libinput (`livspeil wake`).
    Seat,
    /// A screen with no monitor, on a render node (the presentation tests):
    /// no input, and nothing published outside the process.
    Headless(livspeil_floor::session::HeadlessOptions),
}

/// Whether the session host goes on after the apps were pumped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Pumped {
    Go,
    Quit,
}

/// The session host's loop: the desktop, its renderer, the nested Floor
/// and the seat session's state, between wake-ups.
#[derive(Debug, Default)]
struct RetainedFrame(Option<livspeil_ui_core::Frame>);

impl RetainedFrame {
    fn replace(&mut self, frame: livspeil_ui_core::Frame) {
        self.0 = Some(frame);
    }

    fn is_some(&self) -> bool {
        self.0.is_some()
    }

    /// Take the retained frame only for an external-picture wake. Leaving it
    /// in place when the UI is invalidated is important: a later normal draw
    /// owns the replacement, while a failed output attempt can retry the
    /// same scene without manufacturing a second copy.
    fn take_content(&mut self, app: &mut App) -> Option<livspeil_ui_core::Frame> {
        if app.needs_ui_frame() || !app.picture_frame_requested() {
            return None;
        }
        let frame = self.0.take()?;
        let _ = app.take_picture_frame_request();
        Some(frame)
    }
}

struct Host<R> {
    app: App,
    /// The last UI-produced frame. External surface commits may reuse its
    /// scene, but only while the UI has no invalidation of its own.
    retained_frame: RetainedFrame,
    renderer: R,
    st: State,
    pictures: crate::nested::Pictures,
    nested: crate::nested::Nested,
    gpu_poller: Option<GpuPoller>,
    /// The activation environment, published once the first usable
    /// screen crossed the Floor boundary (see [`run`]).
    session_environment: Option<SessionEnvironment>,
    /// Whether this session publishes it at all: the seat's does, a
    /// headless screen's never (nothing leaves the process).
    publish_environment: bool,
    socket: String,
    sender: livspeil_floor::session::SessionSender,
    wake: mpsc::Sender<()>,
    start: Instant,
    live: Model<Live>,
    pointer_view: Option<EntityId>,
    /// The settings files, applied as they are saved (D100).
    settings: settings::Watch,
}

/// What the output controller decided for one snapshot, and the plan to
/// acknowledge when the decision's route is taken. `plan` is `None` when the
/// controller refused the snapshot (the decision is then a wait).
#[derive(Clone, Copy, Debug)]
struct Decided {
    decision: PresentDecision,
    plan: Option<OutputPlan>,
}

/// How a turn's scanout attempt ended.
enum ScanOut {
    /// An app's buffer went to the screen as it is.
    Presented,
    /// Compose the scene, under this plan (none: not allowed this turn).
    Compose(Option<OutputPlan>),
}

impl<R: SceneRenderer> Host<R> {
    /// How long the loop may sleep: not at all when a frame may be drawn,
    /// else until the held key's next repeat (at most [`IDLE`]).
    fn wait(&mut self) -> Duration {
        let buffer_free = self
            .st
            .screen
            .as_ref()
            .is_some_and(|s| s.free_buffer().is_some());
        let needs = self.st.scheduler.should_draw(&self.app);
        let now = self.start.elapsed();
        let decision = self
            .presenter_decision(
                now,
                needs,
                buffer_free,
                self.st.presenter.covering().unwrap_or(None),
                false,
            )
            .decision;
        if decision.route().is_some() {
            return Duration::ZERO;
        }
        let repeat = self
            .st
            .input
            .next_repeat()
            .map_or(IDLE, |at| at.saturating_sub(now).min(IDLE));
        let retry = match decision {
            PresentDecision::Wait { retry_at, .. } => retry_at.map(|at| at.saturating_sub(now)),
            PresentDecision::Compose { .. } | PresentDecision::Scanout { .. } => None,
        };
        retry.map_or(repeat, |duration| repeat.min(duration))
    }

    /// Reconcile policy after input and app events, including idle VRR expiry.
    fn reconcile_presenter(&mut self) {
        let buffer_free = self
            .st
            .screen
            .as_ref()
            .is_some_and(|screen| screen.free_buffer().is_some());
        let decision = self.presenter_decision(
            self.start.elapsed(),
            self.st.scheduler.should_draw(&self.app),
            buffer_free,
            self.st.presenter.covering().unwrap_or(None),
            false,
        );
        self.ask_vrr(decision.decision.variable_refresh());
    }

    fn presenter_decision(
        &mut self,
        now: Duration,
        needs_frame: bool,
        buffer_available: bool,
        covering: Option<Covering>,
        scanout_allowed: bool,
    ) -> Decided {
        let decided = match self.st.presenter.decide(PresenterInput {
            now,
            screen_ready: self.st.screen.is_some(),
            needs_frame,
            buffer_available,
            covering,
            scanout_allowed,
            no_scanout: self.st.switches.is_on(crate::mode::Switch::NoScanout),
        }) {
            Ok(plan) => Decided {
                decision: plan.decision,
                plan: Some(plan),
            },
            Err(error) => {
                tracing::error!(
                    session_id = self.st.session_id,
                    error = %error,
                    "output controller rejected host snapshot"
                );
                Decided {
                    decision: PresentDecision::Wait {
                        reason: WaitReason::NoBuffer,
                        retry_at: None,
                        variable_refresh: self
                            .st
                            .presenter
                            .variable_refresh()
                            .unwrap_or(self.st.vrr),
                    },
                    plan: None,
                }
            }
        };
        self.ask_vrr(decided.decision.variable_refresh());
        decided
    }

    /// Ask the Floor for variable refresh `on`, when that changes.
    fn ask_vrr(&mut self, on: bool) {
        if on != self.st.vrr {
            self.st.vrr = on;
            self.sender.send(ToSession::Vrr(on));
        }
    }

    /// Take in one of the session's messages: the apps' buffers the screen
    /// let go of or refused, the state's handling, then the pause, resume,
    /// first screen and GPU that the Floor and the pictures follow.
    fn session_message(&mut self, message: FromSession) -> Result<(), String> {
        let paused = matches!(&message, FromSession::Paused);
        let resumed = matches!(&message, FromSession::Resumed);
        let accepted_screen = matches!(&message, FromSession::Screen(_));
        let prior_screen = self.st.screen.as_ref().map(SessionScreen::serial);
        // Apps' buffers the screen showed as they are.
        match &message {
            FromSession::Free {
                frame: Frame::Client(id),
                ..
            } => {
                self.pictures.off_screen(*id, false);
            }
            FromSession::Refused { id, .. } => {
                tracing::info!(
                    session_id = self.st.session_id,
                    buffer = id,
                    "direct scanout refused; drawing buffer"
                );
                self.pictures.off_screen(*id, true);
                self.app.request_frame();
            }
            FromSession::Screen(_) => self.pictures.all_off_screen(),
            _ => {}
        }
        let attach = matches!(message, FromSession::Gpu { .. }) && self.st.gpu.is_none();
        self.st.handle(
            message,
            &self.sender,
            &mut self.app,
            self.start.elapsed(),
            (self.live, self.pointer_view),
        )?;
        if paused || resumed {
            self.st.presenter_step("output epoch reset", |presenter| {
                presenter.reset().map(|_| ())
            })?;
            self.ask_vrr(false);
        } else if accepted_screen
            && self.st.screen.as_ref().map(SessionScreen::serial) != prior_screen
        {
            self.ask_vrr(false);
        }
        if paused {
            // Return nested client leases before the Floor is told to
            // withdraw its seat. This ordering keeps a VT pause from racing
            // a new client commit into the renderer boundary.
            self.pictures.pause();
            self.nested.set_paused(true);
        } else if resumed {
            self.nested.set_paused(false);
            self.pictures.resume();
            // Another console's session may have published its display.
            if let Some(environment) = &mut self.session_environment {
                environment.resumed();
            }
        }
        if accepted_screen && self.publish_environment && self.session_environment.is_none() {
            self.session_environment = Some(SessionEnvironment::start(&self.socket));
        }
        if attach && let Some(gpu) = &self.st.gpu {
            // Apps draw on this GPU: the Floor offers what it imports, then
            // the programs asked for start.
            if self.gpu_poller.is_none() {
                let poller = GpuPoller::start(&gpu.context.device, self.wake.clone())?;
                let signal = poller.signal.clone();
                self.pictures
                    .poll_completions_with(move || GpuPoller::wake(&signal));
                self.gpu_poller = Some(poller);
            }
            self.pictures.attach(&gpu.surface_gpu());
        }
        Ok(())
    }

    /// Key repeats, the pointer, the apps' messages and the pictures'
    /// upkeep; whether the desktop asked to quit.
    fn pump(&mut self) -> Result<Pumped, String> {
        for event in self.st.input.repeats(self.start.elapsed()) {
            self.app.dispatch(event);
        }
        self.st.move_cursor(&self.app, &self.sender);
        self.nested.pump(&mut self.app);
        if let Some(session_environment) = &mut self.session_environment {
            session_environment.set_xwayland_display(self.nested.xdisplay().get());
        }
        self.pictures.maintain();
        if self.live.read(&self.app).quit_requested() {
            return Ok(Pumped::Quit);
        }
        if self.nested.is_stopped() {
            return Err("nested Floor server stopped; see the preceding server error".into());
        }
        Ok(Pumped::Go)
    }

    /// Draw a frame when one is due and a buffer is free: an app covering
    /// the screen goes to it as it is, else the damage is drawn into the
    /// free buffer.
    fn draw(&mut self) -> Result<(), String> {
        let buffer_free = self
            .st
            .screen
            .as_ref()
            .is_some_and(|screen| screen.free_buffer().is_some());
        let needs = self.st.scheduler.should_draw(&self.app);
        let decision = self.presenter_decision(
            self.start.elapsed(),
            needs,
            buffer_free,
            self.st.presenter.covering().unwrap_or(None),
            false,
        );
        if self.st.gpu.is_none() || decision.decision.route().is_none() {
            return Ok(());
        }
        let content_only = !self.app.needs_ui_frame()
            && self.app.picture_frame_requested()
            && self.retained_frame.is_some();
        let drawn = self.draw_now(content_only);
        if !self.st.presenter.in_flight().unwrap_or(false) {
            let at = self.start.elapsed();
            self.st
                .presenter_step("kept-frame time", |presenter| presenter.kept(at))?;
        }
        drawn
    }

    /// Draw the due frame: see [`Self::draw`].
    fn draw_now(&mut self, content_only: bool) -> Result<(), String> {
        if self.st.timing.wanted() {
            let answer = livspeil_inspect::Inspection::of(&timing::Timing {
                st: &self.st,
                presenter: &self.st.presenter,
            });
            self.st.timing.answer(answer);
        }
        let began = Instant::now();
        let dt = self.st.scheduler.begin(self.start.elapsed());
        let mut frame = if content_only {
            // The retained scene is moved out for this output transaction so
            // damage tinting cannot clone it or mutate the copy kept for a
            // future content-only wake. It is restored on every successful
            // path below.
            self.retained_frame
                .take_content(&mut self.app)
                .ok_or("content-only output has no retained UI frame")?
        } else {
            self.app.draw_frame(dt)
        };
        self.st.scheduler.end(frame.needs_next_frame);
        // Damage: what this frame changed, then what the buffer it goes
        // into missed since it was last drawn.
        let viewport = self.app.viewport();
        let pictures = &mut self.pictures;
        let changed = self
            .st
            .damage
            .damage(&frame.scene, viewport, |s| pictures.changed(s));
        let show = self.st.switches.is_on(crate::mode::Switch::ShowDamage);
        let (changed, tint) = overlay::damage_with_tint(changed, &self.st.tint, show, viewport);
        let damaged = crate::mode::damaged_share(&changed, viewport);
        self.st.tint = tint;
        self.st.history.push(changed);
        let now = self.st.frames;
        self.st.frames += 1;
        if let Some(screen) = self.st.screen.as_mut() {
            for id in self.pictures.take_gone_scanouts() {
                screen.forget(id);
            }
        }
        // From here on the frame goes to the screen.
        let composing = Instant::now();
        let trace_at = self.start.elapsed();
        let ScanOut::Compose(plan) = self.scan_out_directly(&frame.scene, viewport, trace_at)?
        else {
            self.retained_frame.replace(frame);
            self.mark(began, composing, dt, Drawn::Scanout, damaged);
            return Ok(());
        };
        // The tint goes on top for this frame only.
        let own = frame.scene.commands.len();
        frame
            .scene
            .commands
            .extend(overlay::tint_commands(&self.st.tint));
        let drawn = self.draw_damage(&frame.scene, viewport, now, trace_at, plan);
        frame.scene.commands.truncate(own);
        let drawn = drawn?;
        if !drawn {
            self.refresh_now(&frame.scene, None);
        }
        self.mark(
            began,
            composing,
            dt,
            if drawn { Drawn::Composed } else { Drawn::Kept },
            damaged,
        );
        self.retained_frame.replace(frame);
        Ok(())
    }

    /// A draw that put nothing new on the screen: its refresh goes to the
    /// Floor now, with no flip to wait for. Presenter keeps such draws to one
    /// a refresh, so a client committing only callbacks gets one answer a
    /// refresh; Presenter owns that rest interval.
    fn refresh_now(&self, scene: &livspeil_ui_core::Scene, direct: Option<WindowId>) {
        let refresh_mhz = self
            .st
            .screen
            .as_ref()
            .map_or(0, SessionScreen::refresh_mhz);
        let windows = self.pictures.visible(scene, direct);
        self.pictures.refreshed(windows, None, 0, refresh_mhz);
    }

    /// The Debug mode's timeline: this frame, begun at `began` `dt` seconds
    /// after the last, while the mode records.
    fn mark(&mut self, began: Instant, composing: Instant, dt: f32, drawn: Drawn, damaged: f32) {
        let timeline = &self.st.timeline;
        if !timeline.recording() {
            return;
        }
        let missed = self.st.vblank.missed.saturating_sub(self.st.missed_marked);
        self.st.missed_marked = self.st.vblank.missed;
        timeline.set_budget(self.st.scheduler.interval());
        timeline.push(FrameMark {
            interval: Duration::from_secs_f32(dt.max(0.0)),
            work: Some(began.elapsed()),
            compose: Some(composing.elapsed()),
            drawn: Some(drawn),
            damaged: Some(damaged),
            missed: u32::try_from(missed).unwrap_or(u32::MAX),
        });
    }

    /// Present one opaque covering app directly when Presenter selects
    /// scanout and the Pictures adapter confirms the candidate is eligible.
    fn scan_out_directly(
        &mut self,
        scene: &livspeil_ui_core::Scene,
        viewport: Size,
        trace_at: Duration,
    ) -> Result<ScanOut, String> {
        let covering = self
            .live
            .read(&self.app)
            .hardware_pointer()
            .then(|| covering_surface(scene, viewport))
            .flatten();
        // Whether the covering app brought this frame, before scanout
        // takes it: a redraw of something else is not a frame of the app.
        let Some(screen_size) = self.st.screen.as_ref().map(SessionScreen::size) else {
            return Ok(ScanOut::Presented);
        };
        let new_frame = covering.is_some_and(|surface| self.pictures.changed(surface));
        let covering_facts = covering.map(|surface| Covering {
            surface: NodeId(surface.0),
            content: match self.pictures.content(surface) {
                livspeil_floor::server::ContentKind::None => PresentContentKind::Unknown,
                livspeil_floor::server::ContentKind::Photo => PresentContentKind::Photo,
                livspeil_floor::server::ContentKind::Video => PresentContentKind::Video,
                livspeil_floor::server::ContentKind::Game => PresentContentKind::Game,
            },
            new_frame,
        });
        let no_scanout = self.st.switches.is_on(crate::mode::Switch::NoScanout);
        let scanout_allowed = covering.is_some_and(|surface| {
            !no_scanout
                && self.st.seat.scanout.allows(self.pictures.content(surface))
                && self.pictures.scanout_eligible(surface, screen_size)
        });
        let decided =
            self.presenter_decision(trace_at, true, true, covering_facts, scanout_allowed);
        let decision = decided.decision;
        // The plan to compose under, when this turn ends in composition.
        let mut compose = decided
            .plan
            .filter(|plan| plan.decision.route() == Some(Route::Composed));
        let direct = match decision {
            PresentDecision::Scanout { surface, .. }
                if scanout_allowed
                    && !no_scanout
                    && covering == Some(livspeil_ui_core::SurfaceId(surface.0)) =>
            {
                self.pictures
                    .scanout(livspeil_ui_core::SurfaceId(surface.0), screen_size)
                    .map(|direct| (WindowId(surface.0), direct))
            }
            _ => None,
        };
        if matches!(decision, PresentDecision::Scanout { .. }) && direct.is_none() {
            tracing::debug!(
                session_id = self.st.session_id,
                frame_id = self.st.frames,
                "scanout candidate unavailable at transfer; selecting composition"
            );
            compose = self.select_composition(self.start.elapsed(), covering_facts);
        }
        if direct.is_some() != self.st.direct {
            self.st.direct = direct.is_some();
            tracing::info!(
                session_id = self.st.session_id,
                frame_id = self.st.frames,
                direct = self.st.direct,
                "direct scanout state changed"
            );
        }
        let direct_presented = match direct {
            None => false,
            Some((window, Direct::Showing)) => {
                self.refresh_now(scene, Some(window));
                true
            }
            Some((window, Direct::Present { id, plane, size })) => {
                let visible = self.pictures.visible(scene, Some(window));
                let trace_id = self.st.begin_presentation(&visible, trace_at)?;
                if self
                    .st
                    .screen
                    .as_mut()
                    .is_some_and(|screen| screen.scanout(id, plane, size))
                {
                    self.st.submit_presentation(
                        Frame::Client(id),
                        trace_id,
                        visible,
                        self.start.elapsed(),
                    )?;
                    self.st.submitted_to(
                        "direct output submission",
                        decided.plan,
                        Frame::Client(id),
                    )?;
                } else {
                    self.st.drop_presentation(
                        trace_id,
                        DropReason::NoBuffer,
                        &visible,
                        self.start.elapsed(),
                    )?;
                    self.pictures.off_screen(id, false);
                    self.refresh_now(scene, None);
                    let compose = self.select_composition(self.start.elapsed(), covering_facts);
                    return Ok(ScanOut::Compose(compose));
                }
                true
            }
        };
        Ok(if direct_presented {
            ScanOut::Presented
        } else {
            ScanOut::Compose(compose)
        })
    }

    /// Plan composition after a scanout candidate fell through; the plan to
    /// submit the composed frame under, when the controller allows one.
    fn select_composition(
        &mut self,
        now: Duration,
        covering: Option<Covering>,
    ) -> Option<OutputPlan> {
        let covering = covering.map(|mut facts| {
            facts.new_frame = false;
            facts
        });
        self.presenter_decision(now, true, true, covering, false)
            .plan
            .filter(|plan| plan.decision.route() == Some(Route::Composed))
    }

    /// Draw what the free buffer missed since it was last drawn (frame
    /// `now`) into it, and queue the windows it shows for presentation
    /// feedback.
    /// Compose the damaged part of the frame into a free buffer and submit
    /// it; true when a frame was submitted.
    fn draw_damage(
        &mut self,
        scene: &livspeil_ui_core::Scene,
        viewport: Size,
        now: u64,
        trace_at: Duration,
        plan: Option<OutputPlan>,
    ) -> Result<bool, String> {
        // Composition needs the plan its route came from; without one the
        // controller did not allow a frame this turn.
        if plan.is_none() {
            return Ok(false);
        }
        let Some(buffer) = self
            .st
            .screen
            .as_ref()
            .filter(|_| self.st.gpu.is_some())
            .and_then(SessionScreen::free_buffer)
        else {
            return Ok(false);
        };
        let age = self
            .st
            .drawn_at
            .get(buffer)
            .copied()
            .flatten()
            .map(|at| usize::try_from(now - at).unwrap_or(usize::MAX));
        let damage = self.st.history.since(age, viewport);
        if damage.is_empty() {
            // Nothing visible changed: the screen keeps what it shows.
            return Ok(false);
        }
        let visible = self.pictures.visible(scene, None);
        let trace_id = self.st.begin_presentation(&visible, trace_at)?;
        let (Some(gpu), Some(screen)) = (self.st.gpu.as_ref(), self.st.screen.as_mut()) else {
            self.st.drop_presentation(
                trace_id,
                DropReason::NoBuffer,
                &visible,
                self.start.elapsed(),
            )?;
            return Ok(false);
        };
        let output_damage = physical_damage(&damage, self.st.scale, screen.size());
        let (pictures, app, renderer) = (&mut self.pictures, &mut self.app, &mut self.renderer);
        pictures.begin_frame();
        let drawn_result =
            screen.render_damaged(&gpu.context.queue, self.st.scale, output_damage, |target| {
                let mut source = |request| pictures.picture(app, request);
                renderer
                    .render_damaged(&gpu.context, target, scene, &mut source, &damage)
                    .map_err(|e| e.to_string())
            });
        pictures.end_frame();
        let buffer = match drawn_result {
            Ok(Some(buffer)) => buffer,
            Ok(None) => {
                self.st.drop_presentation(
                    trace_id,
                    DropReason::NoBuffer,
                    &visible,
                    self.start.elapsed(),
                )?;
                return Ok(false);
            }
            Err(error) => {
                self.st.drop_presentation(
                    trace_id,
                    DropReason::RenderFailure,
                    &visible,
                    self.start.elapsed(),
                )?;
                return Err(format!("session frame failed: {error}"));
            }
        };
        if let Some(slot) = self.st.drawn_at.get_mut(buffer) {
            *slot = Some(now);
        }
        self.st.submit_presentation(
            Frame::Buffer(buffer),
            trace_id,
            visible,
            self.start.elapsed(),
        )?;
        self.st
            .submitted_to("composed output submission", plan, Frame::Buffer(buffer))?;
        // "Present" and buffer releases go out from completion callbacks.
        // The dedicated poller waits for them without blocking input.
        if let Some(poller) = &self.gpu_poller {
            poller.submitted();
        }
        Ok(true)
    }
}

/// Convert logical UI damage into clipped physical-pixel rectangles for DRM.
/// Full damage remains `None`, covering scale and viewport changes safely.
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn physical_damage(damage: &Damage, scale: f32, size: (u32, u32)) -> Option<Vec<DamageRect>> {
    let Damage::Rects(rects) = damage else {
        return None;
    };
    let max_x = size.0.min(i32::MAX as u32) as f32;
    let max_y = size.1.min(i32::MAX as u32) as f32;
    let mut output = Vec::with_capacity(rects.len());
    for rect in rects {
        let x1 = (rect.x * scale).floor().clamp(0.0, max_x) as i32;
        let y1 = (rect.y * scale).floor().clamp(0.0, max_y) as i32;
        let x2 = ((rect.x + rect.width) * scale).ceil().clamp(0.0, max_x) as i32;
        let y2 = ((rect.y + rect.height) * scale).ceil().clamp(0.0, max_y) as i32;
        if x2 > x1 && y2 > y1 {
            output.push(DamageRect {
                x: x1,
                y: y1,
                width: (x2 - x1) as u32,
                height: (y2 - y1) as u32,
            });
        }
    }
    Some(output)
}

fn input_time(message: &FromSession) -> Option<Duration> {
    match message {
        FromSession::Key(input) => Some(input.time),
        FromSession::Pointer(input) => Some(match input {
            PointerInput::Motion { time, .. }
            | PointerInput::Absolute { time, .. }
            | PointerInput::Button { time, .. }
            | PointerInput::Axis { time, .. } => *time,
        }),
        _ => None,
    }
}

fn shown_time(message: &FromSession) -> Option<Duration> {
    match message {
        FromSession::Shown { time, .. } => *time,
        _ => None,
    }
}

fn refresh_mode(mode: Vrr) -> RefreshMode {
    match mode {
        Vrr::Off => RefreshMode::Off,
        Vrr::Fullscreen => RefreshMode::Fullscreen,
        Vrr::Auto => RefreshMode::Auto,
    }
}

/// What the loop keeps between frames.
struct State {
    /// The Wayland server, for the apps' relative motion.
    floor: FloorSender,
    scheduler: FrameScheduler,
    input: SessionInput,
    gpu: Option<SessionGpu>,
    screen: Option<SessionScreen>,
    seat: SeatOptions,
    /// The monitor of the screen connected, which the scale is for.
    monitor: Option<settings::Monitor>,
    /// The screen's scale: physical pixels per logical one.
    scale: f32,
    /// The cursor plane shows the pointer: where it was last told to be.
    cursor: Option<Option<(i32, i32)>>,
    /// What each frame changed, and the frames before.
    damage: DamageTracker,
    history: DamageHistory,
    /// The frame each screen buffer last got (`None`: none, or its
    /// contents are not known).
    drawn_at: Vec<Option<u64>>,
    /// Frames drawn.
    frames: u64,
    /// An app's buffer was last shown as it is (direct scanout).
    direct: bool,
    /// Content identities attached to submitted output frames, awaiting the
    /// driver's `Shown` event. A report is emitted only for that exact frame.
    pending_presentations: PresentationLedger,
    /// VRR was asked for.
    vrr: bool,
    /// Sole timing, route, and variable-refresh policy owner.
    presenter: OutputController,
    /// Input timestamps waiting for the first subsequent vblank.
    pending_inputs: VecDeque<Duration>,
    /// Bounded input-to-present diagnostics.
    input_latency: InputLatency,
    /// Output vblank sequence diagnostics.
    vblank: VblankStats,
    /// Stable identifier shared by all records from this host run.
    session_id: u64,
    /// The Debug mode's Timing tab, answered at the next frame drawn.
    timing: crate::mode::HostReport,
    /// The Debug mode's switches this host implements (no scanout, show
    /// damage).
    switches: crate::mode::Switches,
    /// The damage tint drawn last frame (Show damage), drawn over next.
    tint: Vec<livspeil_ui_layout::Rect>,
    /// The Debug mode's timeline, and the missed vblanks counted by the
    /// last mark.
    timeline: crate::mode::Timeline,
    missed_marked: u64,
    /// Bookkeeping and presenter errors absorbed by [`State::degrade`].
    degraded: u64,
}

impl Drop for State {
    fn drop(&mut self) {
        self.input_latency.log(self.session_id);
        if self.degraded > 0 {
            tracing::warn!(
                session_id = self.session_id,
                degraded = self.degraded,
                "presentation errors absorbed this session"
            );
        }
        if let Ok(stats) = self.presenter.stats()
            && (stats.watchdog_expirations > 0 || stats.ignored_events > 0 || stats.refused > 0)
        {
            tracing::warn!(
                session_id = self.session_id,
                watchdog_expirations = stats.watchdog_expirations,
                ignored_events = stats.ignored_events,
                refused = stats.refused,
                released = stats.released,
                "output boundary counters"
            );
        }
        self.vblank.log(self.session_id);
        let terminal_time = self.pending_presentations.terminal_time();
        match self.pending_presentations.clear(terminal_time) {
            Ok(discarded) => {
                if let Err(error) =
                    self.discard_presentations(discarded, PresentationDiscardReason::Teardown)
                {
                    tracing::warn!(%error, "could not send terminal presentation discards during teardown");
                }
            }
            Err(error) => {
                tracing::warn!(%error, "could not clear presentation ledger during teardown")
            }
        }
        self.pending_presentations.log();
    }
}

impl State {
    /// Send each bounded exact-generation terminal identity to Floor. A
    /// channel failure aborts the host path instead of implying success.
    fn discard_presentations(
        &self,
        contents: Vec<PresentedWindow>,
        reason: PresentationDiscardReason,
    ) -> Result<(), String> {
        for content in contents {
            self.floor
                .try_send(ToFloor::PresentationDiscarded { content, reason })
                .map_err(|error| format!("presentation discard message failed: {error}"))?;
        }
        Ok(())
    }

    /// Reset the presentation books and tell Floor each identity that was
    /// pending, once. Cannot fail on the books; only a dead Floor channel
    /// is an error.
    fn reset_presentations(
        &mut self,
        now: Duration,
        reason: PresentationDiscardReason,
    ) -> Result<(), String> {
        let discarded = self.pending_presentations.recover(now);
        self.discard_presentations(discarded, reason)
    }

    /// The one rule for an error in presentation bookkeeping (a ledger or
    /// trace mismatch, an unknown frame, too many open): never end the
    /// session over it (D97). Log it with the identity (sampled, so a storm
    /// stays bounded), count it, reset the books as a pause does, and let
    /// the caller keep drawing.
    fn degrade_presentations(
        &mut self,
        context: &str,
        error: &dyn std::fmt::Display,
        now: Duration,
    ) -> Result<(), String> {
        self.note_degraded(context, error);
        self.reset_presentations(now, PresentationDiscardReason::Reset)
    }

    /// The same rule for an error of the output controller (`Busy`,
    /// `InvalidEvent`, no plan): log, count, start a fresh output epoch and
    /// continue. Only a controller that cannot even reset stays an error,
    /// since the output can then not be driven at all.
    fn presenter_step(
        &mut self,
        context: &str,
        step: impl FnOnce(&OutputController) -> Result<(), livspeil_ui_compositor::OutputError>,
    ) -> Result<(), String> {
        let Err(error) = step(&self.presenter) else {
            return Ok(());
        };
        self.note_degraded(context, &error);
        if let Err(error) = self.presenter.reset() {
            return Err(format!("output controller cannot recover: {error}"));
        }
        Ok(())
    }

    /// The frame on `frame` reached the output: it is now in flight.
    fn submitted_to(
        &mut self,
        context: &str,
        plan: Option<OutputPlan>,
        frame: Frame,
    ) -> Result<(), String> {
        let target = PresentationLedger::target(frame);
        let Some(plan) = plan else {
            return self.presenter_step(context, |_| Err(OutputError::InvalidEvent));
        };
        self.presenter_step(context, |presenter| presenter.submitted(plan, target))
    }

    /// The output showed or refused `frame`. Only the frame in flight is
    /// acknowledged: a late answer about an earlier frame (queued in the
    /// output while a degrade reset the controller and another frame was
    /// submitted) is ignored, so it cannot end the flight of the new one.
    fn acknowledge_output(&mut self, frame: Frame, how: Terminal) -> Result<(), String> {
        let target = PresentationLedger::target(frame);
        self.presenter_step("output acknowledgement", |presenter| {
            presenter.settle(target, how).map(|_| ())
        })
    }

    fn note_degraded(&mut self, context: &str, error: &dyn std::fmt::Display) {
        self.degraded = self.degraded.saturating_add(1);
        if sampled(self.degraded) {
            tracing::error!(
                session_id = self.session_id,
                frame_id = self.frames,
                context,
                %error,
                degraded = self.degraded,
                "presentation failed; resetting its state and continuing"
            );
        }
    }

    /// Open and ready the trace of a frame about to be drawn. `None` when the
    /// books failed (degraded, see [`Self::degrade_presentations`]): the
    /// frame is still drawn, only its identity is not tracked.
    fn begin_presentation(
        &mut self,
        visible: &[PresentedWindow],
        at: Duration,
    ) -> Result<Option<TraceFrameId>, String> {
        let begun = self
            .pending_presentations
            .begin(visible, at)
            .and_then(|id| self.pending_presentations.ready(id, at).map(|()| id));
        match begun {
            Ok(id) => Ok(Some(id)),
            Err(error) => {
                self.degrade_presentations("frame trace begin", &error, at)?;
                Ok(None)
            }
        }
    }

    /// Record that the frame reached an output, and tell Floor what it
    /// replaced. A bookkeeping failure degrades; the frame stays out.
    fn submit_presentation(
        &mut self,
        frame: Frame,
        trace: Option<TraceFrameId>,
        visible: Vec<PresentedWindow>,
        at: Duration,
    ) -> Result<(), String> {
        let Some(trace) = trace else {
            return Ok(());
        };
        match self.pending_presentations.submit(frame, trace, visible, at) {
            Ok(replaced) => {
                self.discard_presentations(replaced, PresentationDiscardReason::Replaced)
            }
            Err(error) => self.degrade_presentations("frame submit", &error, at),
        }
    }

    /// End the trace of a frame that never reached an output.
    fn drop_presentation(
        &mut self,
        trace: Option<TraceFrameId>,
        reason: DropReason,
        visible: &[PresentedWindow],
        at: Duration,
    ) -> Result<(), String> {
        let Some(trace) = trace else {
            return Ok(());
        };
        match self
            .pending_presentations
            .dropped(trace, at, reason, visible)
        {
            Ok(discarded) => {
                self.discard_presentations(discarded, PresentationDiscardReason::Dropped)
            }
            Err(error) => self.degrade_presentations("frame drop", &error, at),
        }
    }

    /// The state of a session host starting: no GPU, screen or cursor
    /// yet, drawing at 60 Hz until a screen says its refresh.
    fn new(floor: FloorSender, viewport: Size, seat: SeatOptions, session_id: u64) -> Self {
        let presenter = OutputController::standard();
        if let Err(error) = presenter.set_refresh_mode(refresh_mode(seat.vrr)) {
            tracing::error!(%error, "could not set initial output refresh policy");
        }
        Self {
            floor,
            scheduler: FrameScheduler::new(Duration::from_micros(16_667)),
            input: SessionInput::new(viewport),
            gpu: None,
            screen: None,
            seat,
            monitor: None,
            scale: 1.0,
            cursor: None,
            damage: DamageTracker::new(),
            history: DamageHistory::new(DAMAGE_FRAMES),
            drawn_at: Vec::new(),
            frames: 0,
            direct: false,
            vrr: false,
            presenter,
            pending_inputs: VecDeque::new(),
            pending_presentations: PresentationLedger::new(session_id),
            input_latency: InputLatency::default(),
            vblank: VblankStats::default(),
            session_id,
            timing: crate::mode::HostReport::default(),
            switches: crate::mode::Switches::default(),
            tint: Vec::new(),
            timeline: crate::mode::Timeline::default(),
            missed_marked: 0,
            degraded: 0,
        }
    }

    /// Re-arm the hardware cursor after the Floor has reset the DRM plane
    /// during a VT/seat resume. The Floor deliberately hides its cursor
    /// until it receives a fresh position; returning `Some(None)` makes the
    /// next `move_cursor` call send the current logical pointer position.
    fn cursor_state_after_resume(hardware_pointer: bool) -> Option<Option<(i32, i32)>> {
        hardware_pointer.then_some(None)
    }

    /// A retired cursor plane is no longer part of the host protocol. The
    /// pointer view must become visible before the next primary-frame draw.
    fn cursor_state_after_disable() -> Option<Option<(i32, i32)>> {
        None
    }

    /// Tell the Floor where the pointer is, when the cursor plane shows
    /// it and it moved (hidden while an app locks it).
    fn move_cursor(&mut self, app: &App, sender: &livspeil_floor::session::SessionSender) {
        let Some(last) = self.cursor else {
            return;
        };
        #[allow(clippy::cast_possible_truncation)]
        let at = (app.pointer_grab() != PointerGrab::Locked).then(|| {
            let p = self.input.pointer();
            (
                (p.x * self.scale).round() as i32,
                (p.y * self.scale).round() as i32,
            )
        });
        if at != last {
            self.cursor = Some(at);
            sender.send(ToSession::CursorAt(at));
        }
    }

    /// Take in one of the session's messages at host time `now`. What the
    /// screen says about a frame goes to the books and the output controller
    /// first ([`Self::apply_screen_event`]), then the message's own effect.
    fn handle(
        &mut self,
        message: FromSession,
        sender: &livspeil_floor::session::SessionSender,
        app: &mut App,
        now: Duration,
        (live, pointer_view): (Model<Live>, Option<EntityId>),
    ) -> Result<(), String> {
        if let FromSession::Shown {
            screen, sequence, ..
        } = &message
        {
            self.vblank.record(*screen, *sequence);
        }
        if let Some(event) = self.screen_event(&message) {
            self.apply_screen_event(event, now)?;
        }
        match message {
            FromSession::Gpu { render_node } => self.gpu_offered(render_node, sender)?,
            FromSession::Screen(info) => {
                self.screen_connected(info, sender, app, (live, pointer_view), now)?;
            }
            FromSession::CursorDisabled => {
                self.cursor = Self::cursor_state_after_disable();
                live.update(app, |l, _| l.set_hardware_pointer(false));
                if let Some(view) = pointer_view {
                    app.notify(view);
                }
                app.request_frame();
                tracing::warn!(
                    session_id = self.session_id,
                    "hardware cursor disabled; using software cursor"
                );
            }
            FromSession::Key(_) | FromSession::Pointer(_) => self.input(&message, app, now),
            FromSession::Stopped(reason) => return Err(format!("session stopped: {reason}")),
            FromSession::Paused => self.paused(app, now, &live)?,
            message => self.screen_message(&message, app, now, &live),
        }
        Ok(())
    }

    /// What `message` says about a frame of the current screen, if anything.
    /// The screen filters it: a message of another screen, a buffer it does
    /// not hold, or a `Shown` it did not expect is no event.
    fn screen_event(&mut self, message: &FromSession) -> Option<ScreenEvent> {
        let screen = self.screen.as_mut()?;
        let shown = screen.message(message);
        let refresh_mhz = screen.refresh_mhz();
        let current = Some(screen.serial());
        match message {
            FromSession::Shown { .. } => shown.map(|shown| ScreenEvent::Shown {
                frame: shown.frame,
                time: shown.time,
                sequence: shown.sequence,
                refresh_mhz,
            }),
            FromSession::Free { screen, frame } if screen_event_is_current(current, *screen) => {
                Some(ScreenEvent::Released { frame: *frame })
            }
            FromSession::Refused { screen, id } if screen_event_is_current(current, *screen) => {
                Some(ScreenEvent::Refused { id: *id })
            }
            _ => None,
        }
    }

    /// The one path from a screen's answer about a frame to the books (what
    /// Floor is told was presented or discarded) and to the output controller
    /// (the flight ends). The controller is told whatever the books say: that
    /// is a fact about the screen event, not about the books.
    fn apply_screen_event(&mut self, event: ScreenEvent, now: Duration) -> Result<(), String> {
        match event {
            ScreenEvent::Shown {
                frame,
                time,
                sequence,
                refresh_mhz,
            } => {
                self.shown_presentation(frame, time, sequence, refresh_mhz, now)?;
                self.acknowledge_output(frame, Terminal::Shown)
            }
            ScreenEvent::Released { frame } => {
                self.removed_presentation(frame, ReleaseReason::OutputReleased, "released", now)?;
                self.acknowledge_output(frame, Terminal::Released)
            }
            ScreenEvent::Refused { id } => {
                let frame = Frame::Client(id);
                self.removed_presentation(frame, ReleaseReason::OutputRefused, "refused", now)?;
                self.acknowledge_output(frame, Terminal::Refused)
            }
        }
    }

    /// A frame left the output without being shown: close its books.
    fn removed_presentation(
        &mut self,
        frame: Frame,
        reason: ReleaseReason,
        what: &str,
        now: Duration,
    ) -> Result<(), String> {
        match self.pending_presentations.remove(frame, now, reason) {
            Ok(discarded) => {
                self.discard_presentations(discarded, PresentationDiscardReason::OutputEnded)
            }
            Err(error) => {
                self.degrade_presentations(&format!("{what} presentation trace"), &error, now)
            }
        }
    }

    /// A screen buffer was shown: tell Floor which windows were presented.
    /// When the books fail or know no such frame, nothing is reported.
    fn shown_presentation(
        &mut self,
        frame: Frame,
        time: Option<Duration>,
        sequence: u32,
        refresh_mhz: u32,
        now: Duration,
    ) -> Result<(), String> {
        let taken = self
            .pending_presentations
            .take(frame, time, Some(u64::from(sequence)), now);
        let windows = match taken {
            Ok(windows) => windows.unwrap_or_default(),
            Err(error) => {
                self.degrade_presentations("shown presentation trace", &error, now)?;
                Vec::new()
            }
        };
        if !windows.is_empty() {
            self.floor.send(ToFloor::Presented {
                windows,
                time,
                sequence: u64::from(sequence),
                refresh_mhz,
            });
        }
        Ok(())
    }

    /// The session offered its render node: the host draws with it, once,
    /// and tells the session what it can import.
    fn gpu_offered(
        &mut self,
        render_node: u64,
        sender: &livspeil_floor::session::SessionSender,
    ) -> Result<(), String> {
        if self.gpu.is_some() {
            return Ok(());
        }
        let selected = SessionGpu::for_render_node(render_node)?;
        let message = targets(&selected.adapter, &selected.context.device)
            .ok_or("the selected GPU cannot import session DMA-BUF targets")?;
        sender.send(message);
        self.gpu = Some(selected);
        Ok(())
    }

    /// A screen (newer than the one shown) was connected: its buffers are
    /// imported, the desktop is laid out at its scale, and it is drawn
    /// whole.
    fn screen_connected(
        &mut self,
        screen_info: livspeil_floor::session::Screen,
        sender: &livspeil_floor::session::SessionSender,
        app: &mut App,
        (live, pointer_view): (Model<Live>, Option<EntityId>),
        now: Duration,
    ) -> Result<(), String> {
        let session_id = self.session_id;
        let current_serial = self.screen.as_ref().map(SessionScreen::serial);
        if current_serial.is_some_and(|current| screen_info.serial <= current) {
            tracing::debug!(
                session_id,
                screen = screen_info.serial,
                current = current_serial,
                "ignoring stale session screen"
            );
            return Ok(());
        }
        let selected = self
            .gpu
            .as_ref()
            .ok_or("Floor sent a screen before its GPU")?;
        let size_px = screen_info.size;
        let size_mm = screen_info.size_mm;
        let connector = screen_info.connector.clone();
        let buffer_count = screen_info.buffers.len();
        let cursor_plane = screen_info.cursor;
        let refresh_mhz = screen_info.refresh_mhz;
        let callback_sender = sender.clone();
        let imported = SessionScreen::new(&selected.context.device, screen_info, move |message| {
            callback_sender.send(message);
        })
        .map_err(|e| format!("cannot import session scanout buffers: {e}"))?;
        // The desktop is laid out in logical pixels: the screen's over its
        // scale (`seat.toml`, or the monitor's density). New buffers: each
        // is drawn whole first.
        self.monitor = Some(settings::Monitor {
            size: size_px,
            size_mm,
            cursor_plane,
        });
        self.reset_presentations(now, PresentationDiscardReason::Reset)?;
        self.presenter_step("screen output epoch reset", |presenter| {
            presenter.reset().map(|_| ())
        })?;
        self.drawn_at = vec![None; buffer_count];
        self.apply_scale(sender, app, (live, pointer_view));
        tracing::info!(
            session_id,
            connector = %connector,
            width = size_px.0,
            height = size_px.1,
            size_mm = ?size_mm,
            scale = self.scale,
            "session screen connected",
        );
        if refresh_mhz > 0 {
            let micros = 1_000_000_000 / u64::from(refresh_mhz);
            let interval = Duration::from_micros(micros);
            self.scheduler.set_interval(interval);
            self.presenter_step("screen refresh interval", |presenter| {
                presenter.set_refresh_interval(interval)
            })?;
        }
        // Input timestamps belong to the output epoch that was active when
        // they were received. A hotplug or modeset must not attribute them
        // to the first vblank of a new screen.
        self.pending_inputs.clear();
        app.request_frame();
        self.screen = Some(imported);
        Ok(())
    }

    /// Put the pointer on the screen's cursor plane, when there is one
    /// and the arrow fits it (moves then draw nothing); otherwise Live
    /// draws it.
    fn arm_cursor_plane(
        &mut self,
        cursor_plane: Option<(u32, u32)>,
        sender: &livspeil_floor::session::SessionSender,
        app: &mut App,
        (live, pointer_view): (Model<Live>, Option<EntityId>),
    ) {
        let scale = self.scale;
        let colors = *app.theme().colors();
        let image = cursor_plane.and_then(|plane| {
            pointer::cursor_image(scale, colors.surface[0], colors.text_primary, plane)
                .map(|(pixels, hotspot)| (pixels, plane, hotspot))
        });
        let hardware = image.is_some();
        if let Some((pixels, size, hotspot)) = image {
            sender.send(ToSession::CursorImage {
                pixels,
                size,
                hotspot,
            });
        }
        self.cursor = hardware.then_some(None);
        live.update(app, |l, _| l.set_hardware_pointer(hardware));
        if let Some(view) = pointer_view {
            app.notify(view);
        }
    }

    /// A key or pointer event: dispatched to the desktop, its time kept
    /// for the input-to-photon latency, and relative motion sent on to the
    /// app under the pointer.
    fn input(&mut self, message: &FromSession, app: &mut App, now: Duration) {
        if let Some(at) = input_time(message) {
            if self.pending_inputs.len() == MAX_PENDING_INPUTS {
                self.pending_inputs.pop_front();
            }
            self.pending_inputs.push_back(at);
        }
        // A game may have taken or let go of the pointer since.
        self.input.set_grab(app.pointer_grab());
        let relative = self.input.relative(message);
        for event in self.input.event(message, now) {
            app.dispatch(event);
        }
        // Relative motion with every move for the app under the pointer
        // (after the move, which gives it the pointer); the Floor drops it
        // over Live's own parts.
        if let Some(((dx, dy), unaccelerated)) = relative {
            self.floor.send(ToFloor::RelativeMotion {
                dx,
                dy,
                unaccelerated: Some(unaccelerated),
            });
        }
    }

    /// The seat went to another console. A VT switch is a focus loss, not
    /// merely a rendering pause: pointer grabs end and hover state clears
    /// before the seat is handed back to the kernel; otherwise a resumed
    /// session can retain a stale lock or drag.
    fn paused(&mut self, app: &mut App, now: Duration, live: &Model<Live>) -> Result<(), String> {
        // Refresh the adapter from App first: a grab request can be made
        // by a frame without a following input event.
        self.input.set_grab(app.pointer_grab());
        live.update(app, |l, _| l.pointer_left());
        for event in self.input.focus_lost(now) {
            app.dispatch(event);
        }
        self.reset_presentations(now, PresentationDiscardReason::Reset)?;
        tracing::info!(session_id = self.session_id, "session host paused");
        self.pending_inputs.clear();
        self.cursor = None;
        Ok(())
    }

    /// The other messages of the session's screen: the seat back from another
    /// console, and the input latency of a shown frame.
    fn screen_message(
        &mut self,
        message: &FromSession,
        app: &mut App,
        now: Duration,
        live: &Model<Live>,
    ) {
        self.input.event(message, now);
        if matches!(message, FromSession::Resumed) {
            tracing::info!(session_id = self.session_id, "session host resumed");
            // Floor reset the kernel cursor plane while the seat was
            // inactive. Re-arm the host-side state so the pointer is
            // sent again before the first resumed frame.
            self.cursor = Self::cursor_state_after_resume(live.read(app).hardware_pointer());
            // Back from another console: draw every buffer whole.
            self.history.clear();
            self.drawn_at.iter_mut().for_each(|d| *d = None);
            app.request_frame();
        }
        if let Some(presented_at) = shown_time(message) {
            self.input_latency
                .record_until(&mut self.pending_inputs, presented_at);
        }
    }
}

/// What a session message says about a frame of the current screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ScreenEvent {
    /// The screen showed `frame`.
    Shown {
        frame: Frame,
        time: Option<Duration>,
        sequence: u32,
        refresh_mhz: u32,
    },
    /// The screen let go of `frame` (a buffer it no longer scans out).
    Released { frame: Frame },
    /// The screen refused the client buffer `id` given to it.
    Refused { id: u64 },
}

fn screen_event_is_current(current_screen: Option<u64>, event_screen: u64) -> bool {
    current_screen == Some(event_screen)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn content_wake_uses_retained_frame_without_drawing_the_app() {
        let mut app = App::new();
        let mut retained = RetainedFrame::default();
        retained.replace(livspeil_ui_core::Frame::default());
        app.request_picture_frame();

        let before = app.frame_count();
        let frame = retained
            .take_content(&mut app)
            .expect("content wake should use the retained frame");

        assert_eq!(frame, livspeil_ui_core::Frame::default());
        assert_eq!(app.frame_count(), before);
        assert!(!app.needs_frame());
    }

    #[test]
    fn retained_scene_still_damages_a_changed_picture() {
        use livspeil_ui_core::{PaintCmd, Scene, SurfaceRun};
        use livspeil_ui_layout::{Corners, Rect, Size};
        use livspeil_ui_theme::Color;

        let scene = Scene {
            commands: vec![PaintCmd::Surface(SurfaceRun {
                element: livspeil_ui_core::ElementId(1),
                rect: Rect::new(10.0, 20.0, 300.0, 200.0),
                radii: Corners::default(),
                surface: livspeil_ui_core::SurfaceId(9),
                placeholder: Color::BLACK,
            })],
        };
        let mut damage = DamageTracker::new();
        let viewport = Size::new(800.0, 600.0);
        assert_eq!(damage.damage(&scene, viewport, |_| false), Damage::Full);
        let changed = damage.damage(&scene, viewport, |surface| {
            surface == livspeil_ui_core::SurfaceId(9)
        });

        assert!(!changed.is_empty(), "changed picture must reach damage");
    }

    #[test]
    fn ui_invalidation_keeps_content_wake_on_the_normal_frame_path() {
        let mut app = App::new();
        let mut retained = RetainedFrame::default();
        retained.replace(livspeil_ui_core::Frame::default());
        app.request_picture_frame();
        app.request_frame();

        assert!(retained.take_content(&mut app).is_none());
        assert!(app.needs_ui_frame());
        assert_eq!(app.frame_count(), 0);

        let frame = app.draw_frame(1.0 / 60.0);
        assert_eq!(app.frame_count(), 1);
        retained.replace(frame);
    }

    fn commit(
        ledger: &mut PresentationLedger,
        frame: Frame,
        windows: Vec<PresentedWindow>,
        at: u64,
    ) -> TraceFrameId {
        let committed_at = Duration::from_millis(at);
        let trace_id = ledger.begin(&windows, committed_at).unwrap();
        ledger.ready(trace_id, committed_at).unwrap();
        ledger
            .submit(
                frame,
                trace_id,
                windows,
                committed_at + Duration::from_millis(1),
            )
            .unwrap();
        trace_id
    }

    fn window(id: u64, generation: u64) -> PresentedWindow {
        PresentedWindow {
            window: WindowId(id),
            generation,
            zero_copy: false,
        }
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
            let trace = ledger.begin(&stack, at).unwrap();
            ledger.ready(trace, at).unwrap();
            ledger
                .submit(Frame::Buffer(index), trace, stack.clone(), at)
                .unwrap();
            let shown = ledger
                .take(Frame::Buffer(index), None, None, at)
                .unwrap()
                .unwrap();
            assert_eq!(shown.len(), stack.len());

            let trace = ledger.begin(&stack, at).unwrap();
            ledger.ready(trace, at).unwrap();
            let discarded = ledger
                .dropped(trace, at, DropReason::NoBuffer, &stack)
                .unwrap();
            assert_eq!(discarded.len(), stack.len());
        }
    }

    fn degraded_state() -> (State, impl Sized) {
        let (floor, receiver) = FloorSender::detached();
        let state = State::new(floor, Size::new(100.0, 100.0), SeatOptions::default(), 7);
        (state, receiver)
    }

    /// One frame through begin, submit and shown on `state`, in `stack`
    /// order; true when the frame's identity came back.
    fn presents(state: &mut State, buffer: usize, stack: &[PresentedWindow], at: u64) -> bool {
        let at = Duration::from_millis(at);
        let trace = state.begin_presentation(stack, at).unwrap();
        state
            .submit_presentation(Frame::Buffer(buffer), trace, stack.to_vec(), at)
            .unwrap();
        state
            .pending_presentations
            .take(Frame::Buffer(buffer), None, None, at)
            .ok()
            .flatten()
            .is_some_and(|shown| shown.len() == stack.len())
    }

    #[test]
    fn a_bookkeeping_error_in_submit_degrades_and_later_frames_present() {
        let (mut state, _floor) = degraded_state();
        let stack = [window(2, 1), window(1, 1)];
        // A frame whose trace was opened for other windows than it submits.
        let at = Duration::from_millis(1);
        let trace = state.begin_presentation(&stack, at).unwrap();
        state
            .submit_presentation(Frame::Buffer(0), trace, vec![window(1, 1)], at)
            .expect("a content mismatch must not be fatal");
        assert_eq!(state.degraded, 1);
        assert_eq!(state.pending_presentations.pending_len(), 0);
        assert_eq!(state.pending_presentations.trace.open_len(), 0);

        assert!(presents(&mut state, 0, &stack, 2));
        assert_eq!(state.degraded, 1);
    }

    #[test]
    fn a_bookkeeping_error_in_drop_or_shown_degrades_and_pending_identities_are_discarded_once() {
        let (mut state, _floor) = degraded_state();
        let stack = [window(2, 1), window(1, 1)];
        let at = Duration::from_millis(1);
        // A pending frame, then a drop of a frame the books never saw.
        let trace = state.begin_presentation(&stack, at).unwrap();
        state
            .submit_presentation(Frame::Buffer(0), trace, stack.to_vec(), at)
            .unwrap();
        state
            .drop_presentation(Some(TraceFrameId(99)), DropReason::NoBuffer, &stack, at)
            .expect("an unknown frame must not be fatal");
        assert_eq!(state.degraded, 1);
        assert_eq!(state.pending_presentations.pending_len(), 0);

        // The books lose a submission's trace: shown fails, then recovers.
        let trace = state.begin_presentation(&stack, at).unwrap();
        state
            .submit_presentation(Frame::Buffer(1), trace, stack.to_vec(), at)
            .unwrap();
        state.pending_presentations.trace_by_submission.clear();
        let error = state
            .pending_presentations
            .take(Frame::Buffer(1), None, None, at)
            .unwrap_err();
        state.degrade_presentations("test", &error, at).unwrap();
        assert_eq!(state.degraded, 2);
        assert_eq!(state.pending_presentations.pending_len(), 0);
        assert!(presents(&mut state, 1, &stack, 3));
    }

    #[test]
    fn recovering_inconsistent_books_returns_each_identity_once() {
        let mut ledger = PresentationLedger::default();
        let shared = window(1, 1);
        commit(&mut ledger, Frame::Buffer(0), vec![shared, window(2, 1)], 1);
        commit(&mut ledger, Frame::Buffer(1), vec![shared], 2);
        ledger.trace_by_submission.clear();
        assert!(ledger.clear(Duration::from_millis(3)).is_err());
        let discarded = ledger.recover(Duration::from_millis(3));
        assert_eq!(discarded, vec![shared, window(2, 1)]);
        assert_eq!(ledger.pending_len(), 0);
        assert!(ledger.recover(Duration::from_millis(4)).is_empty());
    }

    fn plan_compose(state: &State, at: Duration) -> OutputPlan {
        state
            .presenter
            .decide(PresenterInput {
                now: at,
                screen_ready: true,
                needs_frame: true,
                buffer_available: true,
                covering: None,
                scanout_allowed: false,
                no_scanout: false,
            })
            .unwrap()
    }

    #[test]
    fn a_degraded_frame_is_still_acknowledged_by_the_screen_event() {
        for lost_books in [false, true] {
            let (mut state, _floor) = degraded_state();
            let stack = [window(2, 1), window(1, 1)];
            let at = Duration::from_millis(1);
            let plan = plan_compose(&state, at);
            assert!(plan.decision.route().is_some());
            // The frame is drawn and reaches the output, whatever the books say.
            let trace = state.begin_presentation(&stack, at).unwrap();
            let submitted = if lost_books {
                vec![window(1, 1)]
            } else {
                stack.to_vec()
            };
            state
                .submit_presentation(Frame::Buffer(0), trace, submitted, at)
                .unwrap();
            state
                .submitted_to("test", Some(plan), Frame::Buffer(0))
                .unwrap();
            if lost_books {
                state.pending_presentations.trace_by_submission.clear();
            }
            assert!(state.presenter.in_flight().unwrap());

            state
                .apply_screen_event(shown(Frame::Buffer(0)), Duration::from_millis(2))
                .unwrap();
            assert!(
                !state.presenter.in_flight().unwrap(),
                "lost_books={lost_books}"
            );
            let plan = plan_compose(&state, Duration::from_millis(20));
            assert!(plan.decision.route().is_some());
        }
    }

    #[test]
    fn a_presenter_error_degrades_and_the_next_frame_is_planned() {
        let (mut state, _floor) = degraded_state();
        // No plan to submit under is refused.
        state
            .submitted_to("test", None, Frame::Buffer(0))
            .expect("a presenter error must not be fatal");
        // A plan submitted twice is a bookkeeping error too.
        let plan = plan_compose(&state, Duration::from_millis(1));
        state
            .submitted_to("test", Some(plan), Frame::Buffer(0))
            .unwrap();
        state
            .submitted_to("test", Some(plan), Frame::Buffer(0))
            .expect("a presenter error must not be fatal");
        assert_eq!(state.degraded, 2);
        let plan = plan_compose(&state, Duration::from_millis(1));
        assert!(plan.decision.route().is_some());
        // A stale acknowledgement with nothing in flight is not an error.
        state
            .acknowledge_output(Frame::Buffer(0), Terminal::Shown)
            .unwrap();
        assert_eq!(state.degraded, 2);
    }

    fn shown(frame: Frame) -> ScreenEvent {
        ScreenEvent::Shown {
            frame,
            time: None,
            sequence: 1,
            refresh_mhz: 60_000,
        }
    }

    /// A frame is in flight on `frame`, planned and submitted as the host does.
    fn in_flight_on(state: &mut State, frame: Frame, at: u64) {
        let plan = plan_compose(state, Duration::from_millis(at));
        state.submitted_to("test", Some(plan), frame).unwrap();
        assert!(state.presenter.in_flight().unwrap());
    }

    #[test]
    fn a_late_answer_about_an_earlier_frame_does_not_acknowledge_the_next() {
        // Direct-scanout frame A is queued in the output; a degrade resets
        // the controller; composed frame B is submitted; then A's Shown, its
        // Refused and its Free arrive late, through the one path a screen
        // answer takes.
        let (mut state, _floor) = degraded_state();
        let at = Duration::from_millis(5);
        in_flight_on(&mut state, Frame::Client(5), 1);
        state
            .presenter_step("test", |p| p.reset().map(|_| ()))
            .unwrap();
        in_flight_on(&mut state, Frame::Buffer(0), 2);

        for late in [
            shown(Frame::Client(5)),
            ScreenEvent::Refused { id: 5 },
            ScreenEvent::Released {
                frame: Frame::Client(5),
            },
        ] {
            state.apply_screen_event(late, at).unwrap();
            assert!(
                state.presenter.in_flight().unwrap(),
                "{late:?} acked B early"
            );
        }
        state
            .apply_screen_event(shown(Frame::Buffer(0)), at)
            .unwrap();
        assert!(!state.presenter.in_flight().unwrap());
        assert_eq!(state.degraded, 0, "a late answer is not an error");
        // A duplicate of the answer that did match changes nothing either.
        state
            .apply_screen_event(shown(Frame::Buffer(0)), at)
            .unwrap();
        assert_eq!(state.degraded, 0);
    }

    #[test]
    fn a_refusal_or_release_ends_the_flight_whatever_the_books_know() {
        for event in [
            ScreenEvent::Refused { id: 9 },
            ScreenEvent::Released {
                frame: Frame::Client(9),
            },
        ] {
            let (mut state, _floor) = degraded_state();
            in_flight_on(&mut state, Frame::Client(9), 1);
            // The books never saw this frame.
            state
                .apply_screen_event(event, Duration::from_millis(2))
                .unwrap();
            assert!(!state.presenter.in_flight().unwrap(), "{event:?}");
            assert_eq!(state.degraded, 0);
        }
    }

    #[test]
    fn messages_without_a_current_screen_do_not_acknowledge_the_output() {
        // Through the real handler: no screen is connected, so a Shown, a
        // Refused and a Free are not for the current screen (a stale screen's
        // answers are filtered the same way).
        let (mut state, _floor) = degraded_state();
        let (sender, _session) = livspeil_floor::session::SessionSender::detached();
        let mut app = App::new();
        let live = app.new_model(Live::new(livspeil_desk::Rect::new(0.0, 0.0, 800.0, 600.0)));
        in_flight_on(&mut state, Frame::Buffer(0), 1);
        let messages = [
            FromSession::Shown {
                screen: 3,
                frame: Frame::Buffer(0),
                sequence: 1,
                time: None,
            },
            FromSession::Refused { screen: 3, id: 0 },
            FromSession::Free {
                screen: 3,
                frame: Frame::Buffer(0),
            },
        ];
        for message in messages {
            state
                .handle(
                    message,
                    &sender,
                    &mut app,
                    Duration::from_millis(2),
                    (live, None),
                )
                .unwrap();
            assert!(state.presenter.in_flight().unwrap());
        }
        assert_eq!(state.degraded, 0);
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
        ledger.open_traces.insert(TraceFrameId(999));
        let discarded = ledger.recover(Duration::from_millis(3));
        assert_eq!(discarded, vec![a, b]);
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
        let replacement_trace = ledger.begin(&[second], Duration::from_millis(3)).unwrap();
        ledger
            .ready(replacement_trace, Duration::from_millis(3))
            .unwrap();
        assert_eq!(
            ledger
                .submit(
                    Frame::Buffer(0),
                    replacement_trace,
                    vec![second],
                    Duration::from_millis(4),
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
        let pending = ledger
            .begin(&[dropped_content], Duration::from_millis(6))
            .unwrap();
        ledger.ready(pending, Duration::from_millis(7)).unwrap();
        assert!(
            ledger
                .dropped(
                    pending,
                    Duration::from_millis(8),
                    DropReason::RenderFailure,
                    &[]
                )
                .unwrap_err()
                .to_string()
                .contains("content changed")
        );
        assert_eq!(
            ledger
                .dropped(
                    pending,
                    Duration::from_millis(8),
                    DropReason::RenderFailure,
                    &[dropped_content]
                )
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
        let replacement = ledger.begin(&[shared], Duration::from_millis(3)).unwrap();
        ledger.ready(replacement, Duration::from_millis(3)).unwrap();
        assert!(
            ledger
                .submit(
                    Frame::Buffer(0),
                    replacement,
                    vec![shared],
                    Duration::from_millis(4),
                )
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
        let first = ledger.begin(&[shared], Duration::from_millis(1)).unwrap();
        let second = ledger.begin(&[shared], Duration::from_millis(2)).unwrap();
        ledger.ready(first, Duration::from_millis(3)).unwrap();
        ledger.ready(second, Duration::from_millis(4)).unwrap();

        assert!(
            ledger
                .dropped(
                    first,
                    Duration::from_millis(5),
                    DropReason::RenderFailure,
                    &[shared],
                )
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            ledger
                .dropped(
                    second,
                    Duration::from_millis(6),
                    DropReason::RenderFailure,
                    &[shared],
                )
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
    fn terminal_paths_preflight_trace_mapping_before_consuming_the_ledger() {
        let window = PresentedWindow {
            window: WindowId(13),
            generation: 1,
            zero_copy: false,
        };
        let mut ledger = PresentationLedger::default();
        commit(&mut ledger, Frame::Buffer(2), vec![window], 1);
        ledger.trace_by_submission.clear();

        assert!(matches!(
            ledger.take(Frame::Buffer(2), None, None, Duration::from_millis(2)),
            Err(PresentationLedgerError::MissingTrace(_))
        ));
        assert_eq!(ledger.pending_len(), 1);
        assert!(matches!(
            ledger.remove(
                Frame::Buffer(2),
                Duration::from_millis(2),
                ReleaseReason::OutputReleased,
            ),
            Err(PresentationLedgerError::MissingTrace(_))
        ));
        assert_eq!(ledger.pending_len(), 1);
        assert!(matches!(
            ledger.clear(Duration::from_millis(2)),
            Err(PresentationLedgerError::MissingTrace(_))
        ));
        assert_eq!(ledger.pending_len(), 1);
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
        assert!(ledger.open_traces.is_empty());
        assert!(ledger.trace_by_submission.is_empty());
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
        let pending = ledger
            .begin(&[open_content], Duration::from_millis(5))
            .unwrap();
        ledger.ready(pending, Duration::from_millis(6)).unwrap();
        assert_eq!(
            ledger.clear(Duration::from_millis(7)).unwrap(),
            vec![open_content]
        );
        assert_eq!(ledger.trace_stats().dropped, 1);
        assert!(ledger.open_traces.is_empty());
        assert!(ledger.trace_by_submission.is_empty());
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
        let open_trace = ledger.begin(&[open], Duration::from_millis(8)).unwrap();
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
    fn frame_trace_open_state_is_bounded() {
        let mut ledger = PresentationLedger::default();
        for index in 0..MAX_OPEN_FRAMES {
            let at = Duration::from_millis(u64::try_from(index).unwrap_or(0));
            ledger.begin(&[], at).unwrap();
        }
        assert_eq!(ledger.trace.open_len(), MAX_OPEN_FRAMES);
        assert!(matches!(
            ledger.begin(&[], Duration::from_secs(1)),
            Err(PresentationLedgerError::Trace(TraceError::TooManyOpen))
        ));
    }

    #[test]
    fn the_seats_pointer_defaults_are_the_floors() {
        assert_eq!(
            input_settings(&SeatOptions::default()),
            livspeil_floor::session::InputSettings::default()
        );
        let mut seat = SeatOptions::default();
        seat.mouse.acceleration = Acceleration::Flat;
        seat.touchpad.natural_scroll = true;
        let sent = input_settings(&seat);
        assert_eq!(
            sent.mouse.acceleration,
            livspeil_floor::session::Acceleration::Flat
        );
        assert!(sent.touchpad.natural_scroll && !sent.mouse.natural_scroll);
    }

    #[test]
    fn seat_refresh_modes_map_without_changing_fullscreen_policy() {
        assert_eq!(refresh_mode(Vrr::Off), RefreshMode::Off);
        assert_eq!(refresh_mode(Vrr::Auto), RefreshMode::Auto);
        assert_eq!(refresh_mode(Vrr::Fullscreen), RefreshMode::Fullscreen);
    }

    #[test]
    fn physical_damage_rounds_out_and_clips_to_the_screen() {
        let damage = Damage::Rects(vec![livspeil_ui_layout::Rect::new(-1.0, 1.25, 3.1, 2.1)]);
        assert_eq!(
            physical_damage(&damage, 2.0, (4, 5)),
            Some(vec![DamageRect {
                x: 0,
                y: 2,
                width: 4,
                height: 3,
            }])
        );
        assert_eq!(physical_damage(&Damage::Full, 2.0, (4, 5)), None);
    }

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

    #[test]
    fn gpu_poll_failure_is_latched_without_replacing_the_first_cause() {
        let mut signal = PollSignal::default();
        signal.record_failure("device lost".to_owned());
        signal.record_failure("poll failed".to_owned());
        assert_eq!(signal.error.as_deref(), Some("device lost"));
    }

    #[test]
    fn resume_rearms_only_a_real_hardware_cursor() {
        // Keep this invariant at the host/Floor boundary: software cursors
        // must not send CursorAt messages, while hardware cursors must send
        // one fresh position after the kernel plane was reset.
        assert_eq!(
            State::cursor_state_after_resume(true),
            Some(None),
            "hardware cursor must be sent again after resume"
        );
        assert_eq!(
            State::cursor_state_after_resume(false),
            None,
            "software cursor must remain host-rendered"
        );
    }

    #[test]
    fn retired_hardware_cursor_switches_to_software_rendering() {
        assert_eq!(State::cursor_state_after_disable(), None);
    }
}
