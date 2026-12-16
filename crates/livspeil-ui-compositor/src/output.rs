// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: MPL-2.0

//! The bounded boundary between scene facts and output policy.
//!
//! [`OutputController`] is the first concrete Stage 2 output boundary. It
//! owns the mutable [`super::Presenter`] and accepts one immutable snapshot at
//! a time. A worker can submit a newer snapshot without waiting for the
//! presenter: the bounded mailbox keeps only the newest one. The current Live
//! host plans synchronously through the same API; a later output worker can
//! call [`OutputController::submit`] and [`OutputController::try_plan`]
//! without changing the policy or its ownership.
//!
//! Every plan carries an output epoch and sequence. Epoch changes invalidate
//! all pending work and acknowledgements, so a pause, screen replacement or
//! worker restart cannot apply an old response to a newer output. All methods
//! The UI side (planning and queries) uses `try_lock` and never waits for
//! the output boundary. Events from the output (a submission, a terminal
//! answer, a reset, shutdown) take a blocking lock: the lock is held only for
//! policy bookkeeping, never across a call out, and losing such an event
//! would leave a frame in flight until its watchdog deadline.

use std::sync::{Mutex, MutexGuard, TryLockError};
use std::time::Duration;

use super::{
    OutputTarget, PresentDecision, Presenter, PresenterConfig, PresenterError, PresenterInput,
};

/// A monotonically increasing output lifetime.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct OutputEpoch(u64);

impl OutputEpoch {
    /// The first output epoch.
    #[must_use]
    pub const fn initial() -> Self {
        Self(1)
    }

    /// The stable numeric value used in traces and logs.
    #[must_use]
    pub const fn get(self) -> u64 {
        self.0
    }
}

/// An exact output plan returned for one immutable snapshot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OutputPlan {
    /// Output lifetime in which this plan is valid.
    pub epoch: OutputEpoch,
    /// Monotonic request sequence within the epoch.
    pub sequence: u64,
    /// The deterministic action selected by the presenter.
    pub decision: PresentDecision,
}

/// The result of placing a snapshot in the one-slot mailbox.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OutputSubmit {
    /// The snapshot was accepted without replacing another pending snapshot.
    Accepted {
        /// Sequence assigned to the accepted snapshot.
        sequence: u64,
    },
    /// The pending snapshot was replaced by this newer snapshot.
    Replaced {
        /// Sequence assigned to the accepted snapshot.
        sequence: u64,
        /// Sequence that was intentionally discarded before planning.
        replaced_sequence: u64,
    },
}

/// A terminal or progress event for an exact output plan.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OutputEvent {
    /// The output accepted a composed or direct frame on `target`.
    Submitted {
        /// The output target that carries the frame.
        target: OutputTarget,
    },
    /// No frame was submitted and the presenter may rest until `now`.
    Kept {
        /// Monotonic time at which the refresh was kept.
        now: Duration,
    },
}

/// How the output ended the flight of a frame it had accepted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Terminal {
    /// The output showed the frame.
    Shown,
    /// The output refused the frame (a direct-scanout candidate it could not use).
    Refused,
    /// The output let go of the frame's target without showing it.
    Released,
}

/// What a terminal event did to the controller.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Settled {
    /// The event ended the flight of the frame in flight.
    Applied,
    /// No frame on that target was in flight (a late, duplicate or already
    /// reset event); nothing changed.
    NotInFlight,
}

/// Why an output-boundary operation could not be applied.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OutputError {
    /// The controller has been shut down and cannot accept more work.
    Closed,
    /// An operation referred to an epoch that is no longer active.
    StaleEpoch {
        /// Active epoch.
        current: OutputEpoch,
        /// Epoch supplied by the caller.
        received: OutputEpoch,
    },
    /// A plan was created before a newer plan became current.
    StalePlan {
        /// Current output epoch.
        epoch: OutputEpoch,
        /// Sequence supplied by the caller.
        received: u64,
    },
    /// The requested acknowledgement is not legal for the plan's state.
    InvalidEvent,
    /// There was no plan to acknowledge.
    NoPlan,
    /// All output sequence values have been consumed.
    SequenceExhausted,
    /// All output epoch values have been consumed.
    EpochExhausted,
    /// The output mutex was contended; callers can retry without blocking.
    Busy,
    /// The output mutex was poisoned after a panic in its owner.
    Poisoned,
    /// The presenter's monotonic policy rejected the snapshot or event.
    Presenter(PresenterError),
}

impl std::fmt::Display for OutputError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self:?}")
    }
}

impl std::error::Error for OutputError {}

impl From<PresenterError> for OutputError {
    fn from(error: PresenterError) -> Self {
        Self::Presenter(error)
    }
}

#[derive(Clone, Copy)]
struct Request {
    epoch: OutputEpoch,
    sequence: u64,
    input: PresenterInput,
}

struct State {
    presenter: Presenter,
    epoch: OutputEpoch,
    next_sequence: u64,
    pending: Option<Request>,
    last_plan: Option<OutputPlan>,
    ignored_events: u64,
    refused: u64,
    released: u64,
    closed: bool,
}

/// Bounded counters of the output boundary, for logs and the Debug mode.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct OutputStats {
    /// Frames in flight that outlived their deadline and were given up.
    pub watchdog_expirations: u64,
    /// Shown or refused answers that matched no frame in flight (late,
    /// duplicate or from before a reset).
    pub ignored_events: u64,
    /// Frames the output refused.
    pub refused: u64,
    /// Frames the output released without showing.
    pub released: u64,
}

/// A `Send + Sync`, non-blocking owner of output policy and its mailbox.
pub struct OutputController {
    state: Mutex<State>,
}

impl std::fmt::Debug for OutputController {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OutputController").finish_non_exhaustive()
    }
}

impl OutputController {
    /// Create a controller with a validated presenter configuration.
    pub fn new(config: PresenterConfig) -> Result<Self, PresenterError> {
        Ok(Self {
            state: Mutex::new(State {
                presenter: Presenter::new(config)?,
                epoch: OutputEpoch::initial(),
                next_sequence: 0,
                pending: None,
                last_plan: None,
                ignored_events: 0,
                refused: 0,
                released: 0,
                closed: false,
            }),
        })
    }

    /// Create a controller with Livspeil's standard presenter policy.
    #[must_use]
    pub fn standard() -> Self {
        Self {
            state: Mutex::new(State {
                presenter: Presenter::standard(),
                epoch: OutputEpoch::initial(),
                next_sequence: 0,
                pending: None,
                last_plan: None,
                ignored_events: 0,
                refused: 0,
                released: 0,
                closed: false,
            }),
        }
    }

    /// The active epoch, or an error if the controller cannot be inspected.
    pub fn epoch(&self) -> Result<OutputEpoch, OutputError> {
        Ok(self.lock()?.epoch)
    }

    /// Change refresh policy without exposing presenter ownership.
    pub fn set_refresh_mode(&self, mode: super::RefreshMode) -> Result<(), OutputError> {
        self.lock_wait()?.presenter.set_refresh_mode(mode);
        Ok(())
    }

    /// Follow the active output's interval for no-op refresh rests.
    pub fn set_refresh_interval(&self, interval: Duration) -> Result<(), OutputError> {
        self.lock_wait()?.presenter.set_refresh_interval(interval)?;
        Ok(())
    }

    /// Place the newest immutable snapshot in the bounded mailbox.
    pub fn submit(
        &self,
        epoch: OutputEpoch,
        input: PresenterInput,
    ) -> Result<OutputSubmit, OutputError> {
        let mut state = self.lock()?;
        Self::ensure_open(&state)?;
        Self::ensure_epoch(&state, epoch)?;
        let sequence = Self::next_sequence(&mut state)?;
        let replaced = state.pending.replace(Request {
            epoch,
            sequence,
            input,
        });
        Ok(match replaced {
            Some(request) => OutputSubmit::Replaced {
                sequence,
                replaced_sequence: request.sequence,
            },
            None => OutputSubmit::Accepted { sequence },
        })
    }

    /// Plan the pending latest snapshot without waiting for another owner.
    pub fn try_plan(&self) -> Result<Option<OutputPlan>, OutputError> {
        let mut state = self.lock()?;
        Self::ensure_open(&state)?;
        let Some(request) = state.pending.take() else {
            return Ok(None);
        };
        let decision = match state.presenter.decide(request.input) {
            Ok(decision) => decision,
            Err(error) => {
                state.pending = Some(request);
                return Err(error.into());
            }
        };
        let plan = OutputPlan {
            epoch: request.epoch,
            sequence: request.sequence,
            decision,
        };
        state.last_plan = Some(plan);
        Ok(Some(plan))
    }

    /// Submit and plan one snapshot in the current owner, without a wait.
    pub fn decide(&self, input: PresenterInput) -> Result<OutputPlan, OutputError> {
        let mut state = self.lock()?;
        Self::ensure_open(&state)?;
        let sequence = Self::next_sequence(&mut state)?;
        let decision = state.presenter.decide(input)?;
        let plan = OutputPlan {
            epoch: state.epoch,
            sequence,
            decision,
        };
        state.pending = None;
        state.last_plan = Some(plan);
        Ok(plan)
    }

    /// Apply an event to the exact plan, rejecting stale output responses.
    pub fn acknowledge(&self, plan: OutputPlan, event: OutputEvent) -> Result<(), OutputError> {
        let mut state = self.lock_wait()?;
        Self::ensure_open(&state)?;
        Self::ensure_epoch(&state, plan.epoch)?;
        match event {
            OutputEvent::Submitted { target } => {
                if state.last_plan != Some(plan)
                    || state.presenter.in_flight()
                    || plan.decision.route().is_none()
                {
                    return Err(OutputError::InvalidEvent);
                }
                state.presenter.submitted(target);
            }
            OutputEvent::Kept { now } => {
                if state.last_plan != Some(plan) || state.presenter.in_flight() {
                    return Err(OutputError::InvalidEvent);
                }
                state.presenter.kept(now)?;
            }
        }
        Ok(())
    }

    /// Acknowledge the latest plan as submitted on `target`.
    pub fn submitted(&self, target: OutputTarget) -> Result<(), OutputError> {
        let plan = self.lock_wait()?.last_plan.ok_or(OutputError::NoPlan)?;
        self.acknowledge(plan, OutputEvent::Submitted { target })
    }

    /// The output ended the flight of the frame on `target`. Only the frame
    /// in flight is affected: an event for an earlier frame (after a reset
    /// that left it queued in the output) is ignored, so it cannot
    /// acknowledge the frame submitted since.
    ///
    /// Every terminal answer ends the flight the same way; `how` is kept
    /// only in the counters, so refusals and losses stay visible.
    pub fn settle(&self, target: OutputTarget, how: Terminal) -> Result<Settled, OutputError> {
        let mut state = self.lock_wait()?;
        Self::ensure_open(&state)?;
        if state.presenter.settle(target) {
            match how {
                Terminal::Shown => {}
                Terminal::Refused => state.refused = state.refused.saturating_add(1),
                Terminal::Released => state.released = state.released.saturating_add(1),
            }
            Ok(Settled::Applied)
        } else {
            // A buffer's ordinary `Free` after its `Shown` is a `Released`
            // that matches nothing; that is not an anomaly worth counting.
            if how != Terminal::Released {
                state.ignored_events = state.ignored_events.saturating_add(1);
            }
            Ok(Settled::NotInFlight)
        }
    }

    /// The output boundary's counters.
    pub fn stats(&self) -> Result<OutputStats, OutputError> {
        let state = self.lock()?;
        Ok(OutputStats {
            watchdog_expirations: state.presenter.watchdog_expirations(),
            ignored_events: state.ignored_events,
            refused: state.refused,
            released: state.released,
        })
    }

    /// Keep the latest plan without submitting a frame.
    pub fn kept(&self, now: Duration) -> Result<(), OutputError> {
        let plan = self.lock_wait()?.last_plan.ok_or(OutputError::NoPlan)?;
        self.acknowledge(plan, OutputEvent::Kept { now })
    }

    /// Start a fresh output lifetime and invalidate all old work.
    pub fn reset(&self) -> Result<OutputEpoch, OutputError> {
        let mut state = self.lock_wait()?;
        Self::ensure_open(&state)?;
        state.epoch = OutputEpoch(
            state
                .epoch
                .0
                .checked_add(1)
                .ok_or(OutputError::EpochExhausted)?,
        );
        state.presenter.reset();
        state.pending = None;
        state.last_plan = None;
        Ok(state.epoch)
    }

    /// Stop accepting work and discard all pending or in-flight policy state.
    pub fn shutdown(&self) -> Result<(), OutputError> {
        let mut state = self.lock_wait()?;
        state.closed = true;
        state.pending = None;
        state.last_plan = None;
        Ok(())
    }

    /// The current covering fact used to fill a later snapshot.
    pub fn covering(&self) -> Result<Option<super::Covering>, OutputError> {
        Ok(self.lock()?.presenter.covering())
    }

    /// Whether a frame is waiting for the output boundary.
    pub fn in_flight(&self) -> Result<bool, OutputError> {
        Ok(self.lock()?.presenter.in_flight())
    }

    /// The current variable-refresh request.
    pub fn variable_refresh(&self) -> Result<bool, OutputError> {
        Ok(self.lock()?.presenter.variable_refresh())
    }

    /// The UI side's lock: never waits; `Busy` when the output holds it.
    fn lock(&self) -> Result<MutexGuard<'_, State>, OutputError> {
        match self.state.try_lock() {
            Ok(guard) => Ok(guard),
            Err(TryLockError::WouldBlock) => Err(OutputError::Busy),
            Err(TryLockError::Poisoned(_)) => Err(OutputError::Poisoned),
        }
    }

    /// The output side's lock: waits for the other owner, which holds it for
    /// bookkeeping only.
    fn lock_wait(&self) -> Result<MutexGuard<'_, State>, OutputError> {
        self.state.lock().map_err(|_| OutputError::Poisoned)
    }

    fn ensure_open(state: &State) -> Result<(), OutputError> {
        if state.closed {
            Err(OutputError::Closed)
        } else {
            Ok(())
        }
    }

    fn ensure_epoch(state: &State, epoch: OutputEpoch) -> Result<(), OutputError> {
        if state.epoch == epoch {
            Ok(())
        } else {
            Err(OutputError::StaleEpoch {
                current: state.epoch,
                received: epoch,
            })
        }
    }

    fn next_sequence(state: &mut State) -> Result<u64, OutputError> {
        state.next_sequence = state
            .next_sequence
            .checked_add(1)
            .ok_or(OutputError::SequenceExhausted)?;
        Ok(state.next_sequence)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ContentKind, NodeId, PresenterInput, Route};

    const BUFFER: OutputTarget = OutputTarget::Buffer(0);

    fn input(now: u64) -> PresenterInput {
        PresenterInput {
            now: Duration::from_millis(now),
            screen_ready: true,
            needs_frame: true,
            buffer_available: true,
            ..PresenterInput::default()
        }
    }

    #[test]
    fn mailbox_is_bounded_and_keeps_only_the_latest_snapshot() {
        let output = OutputController::standard();
        let epoch = output.epoch().unwrap();
        assert_eq!(
            output.submit(epoch, input(1)).unwrap(),
            OutputSubmit::Accepted { sequence: 1 }
        );
        assert_eq!(
            output.submit(epoch, input(2)).unwrap(),
            OutputSubmit::Replaced {
                sequence: 2,
                replaced_sequence: 1
            }
        );
        let plan = output.try_plan().unwrap().unwrap();
        assert_eq!(plan.sequence, 2);
        assert_eq!(plan.decision.route(), Some(Route::Composed));
        assert!(output.try_plan().unwrap().is_none());
    }

    #[test]
    fn plans_are_ordered_and_presenter_state_is_single_owner() {
        let output = OutputController::standard();
        let first = output.decide(input(1)).unwrap();
        let second = output.decide(input(2)).unwrap();
        assert_eq!(first.epoch, second.epoch);
        assert_eq!((first.sequence, second.sequence), (1, 2));
        assert!(matches!(first.decision, PresentDecision::Compose { .. }));
        assert!(matches!(second.decision, PresentDecision::Compose { .. }));
        output
            .acknowledge(second, OutputEvent::Submitted { target: BUFFER })
            .unwrap();
        assert!(output.in_flight().unwrap());
        assert_eq!(output.settle(BUFFER, Terminal::Shown), Ok(Settled::Applied));
        assert!(!output.in_flight().unwrap());
    }

    #[test]
    fn reset_rejects_late_response_from_the_old_epoch() {
        let output = OutputController::standard();
        let plan = output.decide(input(1)).unwrap();
        output
            .acknowledge(plan, OutputEvent::Submitted { target: BUFFER })
            .unwrap();
        let epoch = output.reset().unwrap();
        assert_ne!(plan.epoch, epoch);
        assert_eq!(
            output.acknowledge(plan, OutputEvent::Submitted { target: BUFFER }),
            Err(OutputError::StaleEpoch {
                current: epoch,
                received: plan.epoch
            })
        );
        assert_eq!(
            output.settle(BUFFER, Terminal::Shown),
            Ok(Settled::NotInFlight)
        );
        assert_eq!(output.epoch().unwrap(), epoch);
    }

    #[test]
    fn a_late_event_for_an_earlier_frame_does_not_acknowledge_the_next() {
        // A (direct scanout) is in flight; a degrade resets the controller;
        // composed frame B is submitted; A's late Shown arrives.
        let output = OutputController::standard();
        let direct = OutputTarget::Client(crate::ContentId(5));
        let a = output.decide(input(1)).unwrap();
        output
            .acknowledge(a, OutputEvent::Submitted { target: direct })
            .unwrap();
        output.reset().unwrap();
        let b = output.decide(input(2)).unwrap();
        output
            .acknowledge(b, OutputEvent::Submitted { target: BUFFER })
            .unwrap();

        assert_eq!(
            output.settle(direct, Terminal::Shown),
            Ok(Settled::NotInFlight)
        );
        assert_eq!(
            output.settle(direct, Terminal::Refused),
            Ok(Settled::NotInFlight)
        );
        assert!(output.in_flight().unwrap(), "B is still in flight");
        assert_eq!(output.settle(BUFFER, Terminal::Shown), Ok(Settled::Applied));
        assert_eq!(
            output.settle(BUFFER, Terminal::Shown),
            Ok(Settled::NotInFlight)
        );
        assert!(!output.in_flight().unwrap());
    }

    #[test]
    fn output_events_wait_for_the_lock_and_are_not_lost() {
        use std::sync::Arc;
        let output = Arc::new(OutputController::standard());
        let plan = output.decide(input(1)).unwrap();
        output
            .acknowledge(plan, OutputEvent::Submitted { target: BUFFER })
            .unwrap();
        let guard = output.state.lock().unwrap();
        // The UI side never waits.
        assert_eq!(output.decide(input(2)), Err(OutputError::Busy));
        assert_eq!(output.in_flight(), Err(OutputError::Busy));
        let worker = {
            let output = Arc::clone(&output);
            std::thread::spawn(move || output.settle(BUFFER, Terminal::Released))
        };
        std::thread::sleep(Duration::from_millis(30));
        drop(guard);
        assert_eq!(worker.join().unwrap(), Ok(Settled::Applied));
        assert!(!output.in_flight().unwrap());
    }

    #[test]
    fn a_lost_answer_is_given_up_at_the_deadline_and_counted() {
        let output = OutputController::standard();
        let plan = output.decide(input(1)).unwrap();
        output
            .acknowledge(plan, OutputEvent::Submitted { target: BUFFER })
            .unwrap();
        let waiting = output.decide(input(100)).unwrap();
        let PresentDecision::Wait {
            reason: crate::WaitReason::InFlight,
            retry_at: Some(deadline),
            ..
        } = waiting.decision
        else {
            panic!("expected a bounded in-flight wait, got {waiting:?}");
        };
        let at = u64::try_from(deadline.as_millis()).unwrap();
        let planned = output.decide(input(at)).unwrap();
        assert_eq!(planned.decision.route(), Some(Route::Composed));
        assert_eq!(output.stats().unwrap().watchdog_expirations, 1);
        // The answer that finally arrives matches nothing.
        assert_eq!(
            output.settle(BUFFER, Terminal::Shown),
            Ok(Settled::NotInFlight)
        );
        assert_eq!(output.stats().unwrap().ignored_events, 1);
    }

    #[test]
    fn a_refused_or_released_target_ends_its_flight() {
        for how in [Terminal::Refused, Terminal::Released] {
            let output = OutputController::standard();
            let plan = output.decide(input(1)).unwrap();
            output
                .acknowledge(plan, OutputEvent::Submitted { target: BUFFER })
                .unwrap();
            assert_eq!(output.settle(BUFFER, how), Ok(Settled::Applied));
            assert!(!output.in_flight().unwrap(), "{how:?}");
        }
    }

    #[test]
    fn shutdown_is_terminal_and_drops_pending_work() {
        let output = OutputController::standard();
        let epoch = output.epoch().unwrap();
        output.submit(epoch, input(1)).unwrap();
        output.shutdown().unwrap();
        assert_eq!(output.try_plan(), Err(OutputError::Closed));
        assert_eq!(output.submit(epoch, input(2)), Err(OutputError::Closed));
        assert_eq!(output.reset(), Err(OutputError::Closed));
    }

    #[test]
    fn output_controller_is_send_and_sync() {
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<OutputController>();
    }

    #[test]
    fn snapshot_keeps_content_facts_immutable() {
        let output = OutputController::standard();
        let epoch = output.epoch().unwrap();
        let mut facts = input(1);
        facts.covering = Some(super::super::Covering {
            surface: NodeId(3),
            content: ContentKind::Video,
            new_frame: true,
        });
        output.submit(epoch, facts).unwrap();
        let plan = output.try_plan().unwrap().unwrap();
        assert!(plan.decision.variable_refresh());
    }
}
