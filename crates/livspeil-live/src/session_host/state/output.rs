// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The presentation books and the output controller, as the host drives
//! them: each bookkeeping or controller error degrades (log, count, reset)
//! and the session goes on (D97); only a dead Floor channel or a controller
//! that cannot reset is an error.

use std::time::Duration;

use livspeil_floor::session::Frame;
use livspeil_ui_compositor::{
    DropReason, OutputController, OutputError, OutputPlan, Route, Terminal, TraceFrameId,
};

use super::super::presentation_ledger::{PresentationLedger, sampled};
use super::State;
use crate::nested::server::{PresentationDiscardReason, PresentedWindow, ToFloor};

impl State {
    /// Send each bounded exact-generation terminal identity to Floor. A
    /// channel failure aborts the host path instead of implying success.
    pub(super) fn discard_presentations(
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
    pub(super) fn reset_presentations(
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
    pub(super) fn degrade_presentations(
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
    pub(super) fn presenter_step(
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

    /// A frame reached the output: its books first (what Floor is told
    /// later comes from them), then the controller, under the plan its
    /// route came from. Either failing degrades and never ends the session.
    pub(in crate::session_host) fn frame_submitted(
        &mut self,
        context: &str,
        frame: Frame,
        trace: Option<TraceFrameId>,
        plan: Option<OutputPlan>,
        at: Duration,
    ) -> Result<(), String> {
        self.submit_presentation(frame, trace, at)?;
        self.submitted_to(context, plan, frame)
    }

    /// Rest until the next refresh when nothing is in flight. A query the
    /// controller cannot answer (`Busy`) is not "nothing in flight": the
    /// frame may be real, so nothing is kept and nothing is reset.
    pub(in crate::session_host) fn keep_if_idle(&mut self, at: Duration) -> Result<(), String> {
        if !idle(self.presenter.in_flight()) {
            return Ok(());
        }
        self.presenter_step("kept-frame time", |presenter| presenter.kept(at))
    }

    /// Start a fresh output epoch (pause, resume, a new screen): whatever
    /// was in flight is no longer awaited.
    pub(in crate::session_host) fn restart_output(&mut self, context: &str) -> Result<(), String> {
        self.presenter_step(context, |presenter| presenter.reset().map(|_| ()))
    }

    /// The frame on `frame` reached the output: it is now in flight.
    pub(super) fn submitted_to(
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
    pub(super) fn acknowledge_output(&mut self, frame: Frame, how: Terminal) -> Result<(), String> {
        let target = PresentationLedger::target(frame);
        self.presenter_step("output acknowledgement", |presenter| {
            presenter.settle(target, how).map(|_| ())
        })
    }

    pub(super) fn note_degraded(&mut self, context: &str, error: &dyn std::fmt::Display) {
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
    pub(in crate::session_host) fn begin_presentation(
        &mut self,
        visible: &[PresentedWindow],
        at: Duration,
    ) -> Result<Option<TraceFrameId>, String> {
        let begun = self
            .pending_presentations
            .begin(visible, at)
            .and_then(|(id, evicted)| {
                self.pending_presentations.ready(id, at)?;
                Ok((id, evicted))
            });
        match begun {
            Ok((id, evicted)) => {
                self.discard_presentations(evicted, PresentationDiscardReason::Dropped)?;
                Ok(Some(id))
            }
            Err(error) => {
                self.degrade_presentations("frame trace begin", &error, at)?;
                Ok(None)
            }
        }
    }

    /// Record that the frame reached an output, and tell Floor what it
    /// replaced. A bookkeeping failure degrades; the frame stays out.
    pub(super) fn submit_presentation(
        &mut self,
        frame: Frame,
        trace: Option<TraceFrameId>,
        at: Duration,
    ) -> Result<(), String> {
        let Some(trace) = trace else {
            return Ok(());
        };
        match self.pending_presentations.submit(frame, trace, at) {
            Ok(replaced) => {
                self.discard_presentations(replaced, PresentationDiscardReason::Replaced)
            }
            Err(error) => self.degrade_presentations("frame submit", &error, at),
        }
    }

    /// End the trace of a frame that never reached an output.
    pub(in crate::session_host) fn drop_presentation(
        &mut self,
        trace: Option<TraceFrameId>,
        reason: DropReason,
        at: Duration,
    ) -> Result<(), String> {
        let Some(trace) = trace else {
            return Ok(());
        };
        match self.pending_presentations.dropped(trace, at, reason) {
            Ok(discarded) => {
                self.discard_presentations(discarded, PresentationDiscardReason::Dropped)
            }
            Err(error) => self.degrade_presentations("frame drop", &error, at),
        }
    }
}

/// Whether nothing is in flight, from a query that may fail: only a definite
/// answer of "no" counts.
pub(super) fn idle(in_flight: Result<bool, OutputError>) -> bool {
    in_flight == Ok(false)
}

/// The plan, when its route composes the scene (the plan a composed frame is
/// submitted under); a scanout or a wait is not one.
pub(in crate::session_host) fn composed_plan(plan: OutputPlan) -> Option<OutputPlan> {
    (plan.decision.route() == Some(Route::Composed)).then_some(plan)
}
