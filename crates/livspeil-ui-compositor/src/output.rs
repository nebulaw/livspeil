// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: MPL-2.0

//! The boundary between scene facts and output policy.
//!
//! [`OutputController`] is a plain value with one owner, which drives one
//! output with it: [`OutputController::decide`] answers one snapshot of facts
//! with one decision, the owner says which frame it put on the output, and every
//! answer of the output goes through [`OutputController::answered`], which
//! matches it by its target. It holds no lock and no queue; it is `Send`, so the
//! thread that owns the output can own it (stage 3).

use std::time::Duration;

use super::{
    Answered, Draft, FlightStats, Flights, OutputTarget, PresentDecision, PresentedContent,
    Presenter, PresenterConfig, PresenterError, PresenterInput, Terminal,
};

/// Bounded counters of the output boundary, for logs and the Debug mode.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct OutputStats {
    /// What became of the frames.
    pub flights: FlightStats,
    /// Times that went backwards and refresh intervals no screen has, which
    /// the presenter replaced.
    pub clamped: u64,
}

/// The single owner of one output's policy: what to do at each refresh, and
/// which frames the output still owes an answer about.
#[derive(Debug)]
pub struct OutputController {
    presenter: Presenter,
    flights: Flights,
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
            flights: Flights::new(presenter.in_flight_timeout()),
            presenter,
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
        self.flights.expire(input.now);
        self.presenter.decide(input, self.flights.awaited_until())
    }

    /// The frame `draft` was put on `target` at `now`: it is awaited. It may
    /// have taken another route than the decided one: a scanout the output did
    /// not take is composed under the same decision. Returns the content of
    /// frames that ended by it and is not on its way any more.
    pub fn submitted(
        &mut self,
        draft: Draft,
        target: OutputTarget,
        now: Duration,
    ) -> Vec<PresentedContent> {
        self.presenter.moved_on();
        self.flights.submit(draft, target, now)
    }

    /// The frame `draft` never reached the output: its content that is not on
    /// its way with another.
    pub fn abandoned(&mut self, draft: &Draft) -> Vec<PresentedContent> {
        self.flights.abandon(draft)
    }

    /// The output says what became of the frame on `target`. Only that frame
    /// ends: a late answer says nothing about a newer frame. `None` for no frame
    /// there.
    pub fn answered(&mut self, target: OutputTarget, how: Terminal) -> Option<Answered> {
        let answered = self.flights.answer(target, how)?;
        if answered.awaited {
            self.presenter.moved_on();
        }
        Some(answered)
    }

    /// The output boundary's counters.
    #[must_use]
    pub const fn stats(&self) -> OutputStats {
        OutputStats {
            flights: self.flights.stats(),
            clamped: self.presenter.clamped(),
        }
    }

    /// A turn at `now` is over: rest until the next refresh if it put no
    /// frame in flight.
    pub fn kept(&mut self, now: Duration) {
        if !self.in_flight() {
            self.presenter.kept(now);
        }
    }

    /// Start afresh (a pause, a resume, a new screen): nothing on its way is
    /// asked about any more. Returns its content.
    pub fn reset(&mut self) -> Vec<PresentedContent> {
        self.presenter.reset();
        self.flights.reset()
    }

    /// The current covering fact used to fill a later snapshot.
    #[must_use]
    pub fn covering(&self) -> Option<super::Covering> {
        self.presenter.covering()
    }

    /// Whether a frame is awaited.
    #[must_use]
    pub fn in_flight(&self) -> bool {
        self.flights.awaited_until().is_some()
    }

    /// How many frames have no answer, those no longer awaited included.
    #[must_use]
    pub fn unanswered(&self) -> usize {
        self.flights.len()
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
    use crate::{ContentKind, NodeId, PresenterInput, Route, WaitReason};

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

    /// A frame decided and put on `target` at `now`.
    fn submitted(output: &mut OutputController, now: u64, target: OutputTarget) {
        assert!(output.decide(input(now)).route().is_some());
        let _ = output.submitted(Draft::default(), target, Duration::from_millis(now));
    }

    #[test]
    fn a_frame_put_on_the_output_holds_the_next_back_until_its_answer() {
        for how in [Terminal::Shown, Terminal::Refused, Terminal::Released] {
            let mut output = OutputController::standard();
            submitted(&mut output, 1, BUFFER);
            assert!(output.in_flight());
            assert!(output.decide(input(2)).route().is_none());
            assert!(output.answered(BUFFER, how).is_some_and(|a| a.awaited));
            assert!(!output.in_flight(), "{how:?}");
            assert!(output.decide(input(2)).route().is_some());
            assert_eq!(output.answered(BUFFER, how), None);
        }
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
        let _ = output.submitted(Draft::default(), BUFFER, Duration::from_millis(1));
        assert!(output.answered(BUFFER, Terminal::Shown).is_some());
    }

    #[test]
    fn a_reset_awaits_nothing_and_a_kept_turn_rests() {
        let mut output = OutputController::standard();
        submitted(&mut output, 1, BUFFER);
        // Kept turns say nothing while a frame is awaited.
        output.kept(Duration::from_millis(2));
        let _ = output.reset();
        assert!(!output.in_flight());
        assert_eq!(output.answered(BUFFER, Terminal::Shown), None);
        assert!(output.decide(input(3)).route().is_some());
        output.kept(Duration::from_millis(3));
        assert!(output.decide(input(4)).route().is_none());
    }

    #[test]
    fn a_lost_answer_is_given_up_at_the_deadline_and_still_heard() {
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
        assert_eq!(output.decide(input(at)).route(), Some(Route::Composed));
        assert_eq!(output.stats().flights.overdue, 1);
        // The answer that finally arrives ends it, and no wait.
        let late = output.answered(BUFFER, Terminal::Shown);
        assert!(late.is_some_and(|late| !late.awaited));
        assert_eq!(output.unanswered(), 0);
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
