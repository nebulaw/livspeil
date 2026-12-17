// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: MPL-2.0

//! The boundary between scene facts and output policy.
//!
//! [`OutputController`] is a plain value with one owner, which drives one
//! output with it: [`OutputController::decide`] answers one snapshot of facts
//! with one decision, the owner acknowledges the frame it put on the output
//! for it in the same turn, and every answer of the output goes through
//! [`OutputController::settle`], which matches it by its target. It holds no
//! lock and no queue; it is `Send`, so the thread that owns the output can
//! own it (stage 3).

use std::time::Duration;

use super::{
    OutputTarget, PresentDecision, Presenter, PresenterConfig, PresenterError, PresenterInput,
};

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

/// Why a submission could not be acknowledged.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OutputError {
    /// The decision submits no frame.
    NoRoute,
    /// A frame is in flight already.
    InFlight,
}

impl std::fmt::Display for OutputError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self:?}")
    }
}

impl std::error::Error for OutputError {}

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
    /// Times that went backwards and refresh intervals no screen has, which
    /// the presenter replaced.
    pub clamped: u64,
}

/// The single owner of one output's policy: what to do at each refresh, and
/// which frame the output still owes an answer about.
#[derive(Debug)]
pub struct OutputController {
    presenter: Presenter,
    ignored_events: u64,
    refused: u64,
    released: u64,
}

impl OutputController {
    /// Create a controller with a validated presenter configuration.
    pub fn new(config: PresenterConfig) -> Result<Self, PresenterError> {
        Ok(Self::with(Presenter::new(config)?))
    }

    /// Create a controller with Livspeil's standard presenter policy.
    #[must_use]
    pub fn standard() -> Self {
        Self::with(Presenter::standard())
    }

    fn with(presenter: Presenter) -> Self {
        Self {
            presenter,
            ignored_events: 0,
            refused: 0,
            released: 0,
        }
    }

    /// Change refresh policy without exposing presenter ownership.
    pub fn set_refresh_mode(&mut self, mode: super::RefreshMode) {
        self.presenter.set_refresh_mode(mode);
    }

    /// Follow the active output's interval for no-op refresh rests; one no
    /// screen has is not taken as it is, and counted.
    pub fn set_refresh_interval(&mut self, interval: Duration) {
        self.presenter.set_refresh_interval(interval);
    }

    /// Decide one snapshot.
    pub fn decide(&mut self, input: PresenterInput) -> PresentDecision {
        self.presenter.decide(input)
    }

    /// Acknowledge that the frame `decision` allowed was submitted on
    /// `target`. The decision must have a route, and nothing may be in
    /// flight. The frame may have taken another route than the decided one: a
    /// scanout the output did not take is composed under the same decision.
    pub fn submitted(
        &mut self,
        decision: PresentDecision,
        target: OutputTarget,
    ) -> Result<(), OutputError> {
        if decision.route().is_none() {
            return Err(OutputError::NoRoute);
        }
        if self.presenter.in_flight() {
            return Err(OutputError::InFlight);
        }
        self.presenter.submitted(target);
        Ok(())
    }

    /// The output ended the flight of the frame on `target`. Only the frame
    /// in flight is affected: an event for an earlier frame (after a reset
    /// that left it queued in the output) is ignored, so it cannot
    /// acknowledge the frame submitted since on another target.
    ///
    /// Every terminal answer ends the flight the same way; `how` is kept
    /// only in the counters, so refusals and losses stay visible.
    pub fn settle(&mut self, target: OutputTarget, how: Terminal) -> Settled {
        if self.presenter.settle(target) {
            match how {
                Terminal::Shown => {}
                Terminal::Refused => self.refused = self.refused.saturating_add(1),
                Terminal::Released => self.released = self.released.saturating_add(1),
            }
            Settled::Applied
        } else {
            // A buffer's ordinary `Free` after its `Shown` is a `Released`
            // that matches nothing; that is not an anomaly worth counting.
            if how != Terminal::Released {
                self.ignored_events = self.ignored_events.saturating_add(1);
            }
            Settled::NotInFlight
        }
    }

    /// The output boundary's counters.
    #[must_use]
    pub const fn stats(&self) -> OutputStats {
        OutputStats {
            watchdog_expirations: self.presenter.watchdog_expirations(),
            ignored_events: self.ignored_events,
            refused: self.refused,
            released: self.released,
            clamped: self.presenter.clamped(),
        }
    }

    /// A turn at `now` is over: rest until the next refresh if it put no
    /// frame in flight.
    pub fn kept(&mut self, now: Duration) {
        self.presenter.kept(now);
    }

    /// Start afresh (a pause, a resume, a new screen): whatever was in flight
    /// is no longer awaited.
    pub fn reset(&mut self) {
        self.presenter.reset();
    }

    /// The current covering fact used to fill a later snapshot.
    #[must_use]
    pub fn covering(&self) -> Option<super::Covering> {
        self.presenter.covering()
    }

    /// Whether a frame is waiting for the output boundary.
    #[must_use]
    pub const fn in_flight(&self) -> bool {
        self.presenter.in_flight()
    }

    /// The current variable-refresh request.
    #[must_use]
    pub const fn variable_refresh(&self) -> bool {
        self.presenter.variable_refresh()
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

    fn submitted(output: &mut OutputController, now: u64, target: OutputTarget) -> PresentDecision {
        let plan = output.decide(input(now));
        output.submitted(plan, target).unwrap();
        plan
    }

    #[test]
    fn the_decision_a_route_came_from_is_acknowledged_whatever_was_decided_since() {
        // The host decides several times a turn; a later wait must not
        // invalidate the earlier plan whose route is being submitted.
        let mut output = OutputController::standard();
        let routed = output.decide(input(1));
        let waiting = output.decide(PresenterInput {
            needs_frame: false,
            ..input(2)
        });
        assert!(waiting.route().is_none());
        assert_eq!(output.submitted(waiting, BUFFER), Err(OutputError::NoRoute));
        output.submitted(routed, BUFFER).unwrap();
        assert!(output.in_flight());
        assert_eq!(output.settle(BUFFER, Terminal::Shown), Settled::Applied);
        assert!(!output.in_flight());
    }

    #[test]
    fn a_second_submission_while_one_is_in_flight_is_refused() {
        let mut output = OutputController::standard();
        let second = output.decide(input(1));
        submitted(&mut output, 2, BUFFER);
        assert_eq!(
            output.submitted(second, OutputTarget::Buffer(1)),
            Err(OutputError::InFlight)
        );
        assert_eq!(output.settle(BUFFER, Terminal::Shown), Settled::Applied);
    }

    #[test]
    fn a_planned_scanout_may_be_composed_instead() {
        let mut output = OutputController::standard();
        let direct = output.decide(PresenterInput {
            covering: Some(super::super::Covering {
                surface: NodeId(3),
                content: ContentKind::Game,
                new_frame: true,
            }),
            scanout_allowed: true,
            ..input(1)
        });
        assert_eq!(direct.route(), Some(Route::Scanout));
        output.submitted(direct, BUFFER).unwrap();
        assert!(output.in_flight());
    }

    #[test]
    fn a_reset_awaits_nothing() {
        let mut output = OutputController::standard();
        submitted(&mut output, 1, BUFFER);
        output.reset();
        assert!(!output.in_flight());
        assert_eq!(output.settle(BUFFER, Terminal::Shown), Settled::NotInFlight);
    }

    #[test]
    fn a_late_event_for_an_earlier_frame_does_not_acknowledge_the_next() {
        // A (direct scanout) is in flight; a degrade resets the controller;
        // composed frame B is submitted; A's late Shown arrives.
        let mut output = OutputController::standard();
        let direct = OutputTarget::Client(ContentId(5));
        submitted(&mut output, 1, direct);
        output.reset();
        submitted(&mut output, 2, BUFFER);

        for how in [Terminal::Shown, Terminal::Refused] {
            assert_eq!(output.settle(direct, how), Settled::NotInFlight);
        }
        assert!(output.in_flight(), "B is still in flight");
        assert_eq!(output.settle(BUFFER, Terminal::Shown), Settled::Applied);
        assert_eq!(output.settle(BUFFER, Terminal::Shown), Settled::NotInFlight);
        assert!(!output.in_flight());
    }

    #[test]
    fn a_shown_with_nothing_in_flight_is_ignored_and_counted() {
        let mut output = OutputController::standard();
        for how in [Terminal::Shown, Terminal::Released] {
            assert_eq!(output.settle(BUFFER, how), Settled::NotInFlight);
        }
        assert_eq!(
            output.stats().ignored_events,
            1,
            "an ordinary Free is not counted"
        );
    }

    #[test]
    fn a_lost_answer_is_given_up_at_the_deadline_and_counted() {
        let mut output = OutputController::standard();
        submitted(&mut output, 1, BUFFER);
        let waiting = output.decide(input(100));
        let PresentDecision::Wait {
            reason: WaitReason::InFlight,
            retry_at: Some(deadline),
            ..
        } = waiting
        else {
            panic!("expected a bounded in-flight wait, got {waiting:?}");
        };
        let at = u64::try_from(deadline.as_millis()).unwrap();
        let planned = output.decide(input(at));
        assert_eq!(planned.route(), Some(Route::Composed));
        assert_eq!(output.stats().watchdog_expirations, 1);
        // The answer that finally arrives matches nothing.
        assert_eq!(output.settle(BUFFER, Terminal::Shown), Settled::NotInFlight);
        assert_eq!(output.stats().ignored_events, 1);
    }

    #[test]
    fn a_refused_or_released_target_ends_its_flight() {
        for how in [Terminal::Refused, Terminal::Released] {
            let mut output = OutputController::standard();
            submitted(&mut output, 1, BUFFER);
            assert_eq!(output.settle(BUFFER, how), Settled::Applied);
            assert!(!output.in_flight(), "{how:?}");
        }
    }

    #[test]
    fn what_the_presenter_clamped_is_counted() {
        let mut output = OutputController::standard();
        output.set_refresh_interval(Duration::ZERO);
        let _ = output.decide(input(5));
        let _ = output.decide(input(4));
        assert_eq!(output.stats().clamped, 2);
    }

    #[test]
    fn the_controller_can_move_to_the_outputs_thread() {
        fn assert_send<T: Send>() {}
        assert_send::<OutputController>();
    }

    #[test]
    fn snapshot_keeps_content_facts_immutable() {
        let mut output = OutputController::standard();
        let mut facts = input(1);
        facts.covering = Some(super::super::Covering {
            surface: NodeId(3),
            content: ContentKind::Video,
            new_frame: true,
        });
        let plan = output.decide(facts);
        assert!(plan.variable_refresh());
    }
}
