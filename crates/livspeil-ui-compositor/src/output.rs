// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: MPL-2.0

//! The bounded boundary between scene facts and output policy.
//!
//! [`OutputController`] is the first concrete Stage 2 output boundary. It
//! owns the mutable [`super::Presenter`]: the host plans one immutable
//! snapshot at a time with [`OutputController::decide`] and acknowledges the
//! plan its route came from. (A one-slot mailbox for an output worker is not
//! here: nothing used it. Stage 3 adds it when a worker exists.)
//!
//! Every plan carries an output epoch and a sequence. Epoch changes
//! invalidate all work and acknowledgements, so a pause, screen replacement
//! or worker restart cannot apply an old response to a newer output; a plan
//! is submitted at most once, and sequences only move forward. All methods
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

struct State {
    presenter: Presenter,
    epoch: OutputEpoch,
    next_sequence: u64,
    submitted_through: u64,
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

/// A `Send + Sync` owner of output policy: planning and queries never wait,
/// events from the output wait for the lock and are never lost.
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
                submitted_through: 0,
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
                submitted_through: 0,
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

    /// Plan one snapshot without waiting for another owner (`Busy` when the
    /// output holds the controller).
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
        Ok(plan)
    }

    /// Acknowledge that the frame planned by `plan` was submitted on
    /// `target`. The plan must be the one the route came from: of the current
    /// epoch, carrying a route, newer than every plan already submitted, and
    /// nothing may be in flight.
    pub fn submitted(&self, plan: OutputPlan, target: OutputTarget) -> Result<(), OutputError> {
        let mut state = self.lock_wait()?;
        Self::ensure_open(&state)?;
        Self::ensure_epoch(&state, plan.epoch)?;
        if plan.decision.route().is_none() || state.presenter.in_flight() {
            return Err(OutputError::InvalidEvent);
        }
        if plan.sequence <= state.submitted_through {
            return Err(OutputError::StalePlan {
                epoch: state.epoch,
                received: plan.sequence,
            });
        }
        state.presenter.submitted(target);
        state.submitted_through = plan.sequence;
        Ok(())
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

    /// No frame was submitted at `now`: rest until the next refresh.
    pub fn kept(&self, now: Duration) -> Result<(), OutputError> {
        let mut state = self.lock_wait()?;
        Self::ensure_open(&state)?;
        if state.presenter.in_flight() {
            return Err(OutputError::InvalidEvent);
        }
        state.presenter.kept(now)?;
        Ok(())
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
        Ok(state.epoch)
    }

    /// Stop accepting work and discard all pending or in-flight policy state.
    pub fn shutdown(&self) -> Result<(), OutputError> {
        let mut state = self.lock_wait()?;
        state.closed = true;
        state.presenter.reset();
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
    use crate::{ContentId, ContentKind, NodeId, PresenterInput, Route, WaitReason};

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

    fn submitted(output: &OutputController, now: u64, target: OutputTarget) -> OutputPlan {
        let plan = output.decide(input(now)).unwrap();
        output.submitted(plan, target).unwrap();
        plan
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
        output.submitted(second, BUFFER).unwrap();
        assert!(output.in_flight().unwrap());
        assert_eq!(output.settle(BUFFER, Terminal::Shown), Ok(Settled::Applied));
        assert!(!output.in_flight().unwrap());
    }

    #[test]
    fn the_plan_a_route_came_from_is_acknowledged_whatever_was_planned_since() {
        // The host decides several times a turn; a later wait must not
        // invalidate the earlier plan whose route is being submitted.
        let output = OutputController::standard();
        let routed = output.decide(input(1)).unwrap();
        let waiting = output
            .decide(PresenterInput {
                needs_frame: false,
                ..input(2)
            })
            .unwrap();
        assert!(waiting.decision.route().is_none());
        assert_eq!(
            output.submitted(waiting, BUFFER),
            Err(OutputError::InvalidEvent)
        );
        output.submitted(routed, BUFFER).unwrap();
        assert!(output.in_flight().unwrap());
    }

    #[test]
    fn plans_are_submitted_once_and_only_forwards() {
        let output = OutputController::standard();
        let first = submitted(&output, 1, BUFFER);
        output.settle(BUFFER, Terminal::Shown).unwrap();
        let received = first.sequence;
        // Duplicate or reordered acknowledgement of a submitted plan.
        assert_eq!(
            output.submitted(first, BUFFER),
            Err(OutputError::StalePlan {
                epoch: first.epoch,
                received
            })
        );
        let second = output.decide(input(30)).unwrap();
        let third = output.decide(input(31)).unwrap();
        output.submitted(third, BUFFER).unwrap();
        output.settle(BUFFER, Terminal::Shown).unwrap();
        assert!(matches!(
            output.submitted(second, BUFFER),
            Err(OutputError::StalePlan { .. })
        ));
        // A second submission while one is in flight.
        let fourth = output.decide(input(60)).unwrap();
        output.submitted(fourth, BUFFER).unwrap();
        let fifth = output.decide(input(61)).unwrap();
        assert_eq!(
            output.submitted(fifth, BUFFER),
            Err(OutputError::InvalidEvent)
        );
    }

    #[test]
    fn reset_rejects_late_response_from_the_old_epoch() {
        let output = OutputController::standard();
        let plan = submitted(&output, 1, BUFFER);
        let epoch = output.reset().unwrap();
        assert_ne!(plan.epoch, epoch);
        assert_eq!(
            output.submitted(plan, BUFFER),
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
        let direct = OutputTarget::Client(ContentId(5));
        submitted(&output, 1, direct);
        output.reset().unwrap();
        submitted(&output, 2, BUFFER);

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
    fn a_shown_with_nothing_in_flight_is_ignored_and_counted() {
        let output = OutputController::standard();
        assert_eq!(
            output.settle(BUFFER, Terminal::Shown),
            Ok(Settled::NotInFlight)
        );
        assert_eq!(
            output.settle(BUFFER, Terminal::Released),
            Ok(Settled::NotInFlight)
        );
        let stats = output.stats().unwrap();
        assert_eq!(stats.ignored_events, 1, "an ordinary Free is not counted");
    }

    #[test]
    fn output_events_wait_for_the_lock_and_are_not_lost() {
        use std::sync::Arc;
        let output = Arc::new(OutputController::standard());
        submitted(&output, 1, BUFFER);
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
        submitted(&output, 1, BUFFER);
        let waiting = output.decide(input(100)).unwrap();
        let PresentDecision::Wait {
            reason: WaitReason::InFlight,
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
            submitted(&output, 1, BUFFER);
            assert_eq!(output.settle(BUFFER, how), Ok(Settled::Applied));
            assert!(!output.in_flight().unwrap(), "{how:?}");
        }
    }

    #[test]
    fn kept_rests_the_presenter_and_is_refused_while_a_frame_is_in_flight() {
        let output = OutputController::standard();
        submitted(&output, 1, BUFFER);
        assert_eq!(
            output.kept(Duration::from_millis(2)),
            Err(OutputError::InvalidEvent)
        );
        output.settle(BUFFER, Terminal::Shown).unwrap();
        output.kept(Duration::from_millis(3)).unwrap();
        let plan = output.decide(input(4)).unwrap();
        assert!(matches!(
            plan.decision,
            PresentDecision::Wait {
                reason: WaitReason::Rest,
                ..
            }
        ));
    }

    #[test]
    fn shutdown_is_terminal_and_drops_in_flight_work() {
        let output = OutputController::standard();
        let plan = submitted(&output, 1, BUFFER);
        output.shutdown().unwrap();
        assert!(!output.in_flight().unwrap());
        assert_eq!(output.decide(input(2)), Err(OutputError::Closed));
        assert_eq!(output.submitted(plan, BUFFER), Err(OutputError::Closed));
        assert_eq!(
            output.settle(BUFFER, Terminal::Shown),
            Err(OutputError::Closed)
        );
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
        let mut facts = input(1);
        facts.covering = Some(super::super::Covering {
            surface: NodeId(3),
            content: ContentKind::Video,
            new_frame: true,
        });
        let plan = output.decide(facts).unwrap();
        assert!(plan.decision.variable_refresh());
    }
}
