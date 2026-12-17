// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The presentation books and the output controller, as the host drives
//! them: each bookkeeping or controller error degrades (log, count, reset)
//! and the session goes on (D97). Nothing here returns an error, so nothing
//! here can end the session or hide what did.

use std::time::Duration;

use livspeil_floor::session::Frame;
use livspeil_ui_compositor::{DropReason, PresentDecision, TraceFrameId};

use super::super::presentation_ledger::{PresentationLedger, sampled};
use super::State;
use crate::nested::server::{PresentationDiscardReason, PresentedWindow, ToFloor};

impl State {
    /// Send each bounded exact-generation terminal identity to Floor. A
    /// Floor that does not take them has stopped: it is logged (sampled) and
    /// left to `Host::pump`, which reads why from the Floor itself and ends
    /// the session on that.
    pub(super) fn discard_presentations(
        &mut self,
        contents: Vec<PresentedWindow>,
        reason: PresentationDiscardReason,
    ) {
        let refused = contents.into_iter().find_map(|content| {
            self.floor
                .try_send(ToFloor::PresentationDiscarded { content, reason })
                .err()
        });
        let Some(error) = refused else {
            return;
        };
        self.floor_refusals = self.floor_refusals.saturating_add(1);
        if sampled(self.floor_refusals) {
            tracing::warn!(
                session_id = self.session_id,
                %error,
                ?reason,
                refusals = self.floor_refusals,
                "the Floor did not take a presentation discard"
            );
        }
    }

    /// Reset the presentation books and tell Floor each identity that was
    /// pending, once.
    pub(super) fn reset_presentations(&mut self, now: Duration, reason: PresentationDiscardReason) {
        let discarded = self.pending_presentations.recover(now);
        self.discard_presentations(discarded, reason);
    }

    /// The output starts afresh (a pause, a resume, a new screen): whatever
    /// was in flight is no longer awaited, and its books end with it.
    pub(super) fn restart_output(&mut self, now: Duration) {
        self.reset_presentations(now, PresentationDiscardReason::Reset);
        self.presenter.reset();
        self.compose_next = false;
    }

    /// What the screen's buffers hold says nothing about the screen any more:
    /// each is drawn whole next.
    pub(in crate::session_host) fn forget_drawn(&mut self) {
        self.drawn_at.iter_mut().for_each(|drawn| *drawn = None);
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
    ) {
        self.note_degraded(context, error);
        self.reset_presentations(now, PresentationDiscardReason::Reset);
    }

    /// A frame reached the output: its books first (what Floor is told
    /// later comes from them), then the controller, under the decision its
    /// route came from. Either failing degrades and never ends the session.
    pub(super) fn frame_submitted(
        &mut self,
        context: &str,
        frame: Frame,
        trace: Option<TraceFrameId>,
        decision: PresentDecision,
        at: Duration,
    ) {
        self.submit_presentation(frame, trace, at);
        self.submitted_to(context, decision, frame);
    }

    /// The frame on `frame` reached the output: it is now in flight. The
    /// same rule as the books' for a frame the controller does not take (none
    /// was decided, or one is in flight): log, count, start the output
    /// afresh and continue.
    pub(super) fn submitted_to(&mut self, context: &str, decision: PresentDecision, frame: Frame) {
        let target = PresentationLedger::target(frame);
        if let Err(error) = self.presenter.submitted(decision, target) {
            self.note_degraded(context, &error);
            self.presenter.reset();
        }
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
    pub(super) fn begin_presentation(
        &mut self,
        visible: &[PresentedWindow],
        at: Duration,
    ) -> Option<TraceFrameId> {
        let begun = self
            .pending_presentations
            .begin(visible, at)
            .and_then(|(id, evicted)| {
                self.pending_presentations.ready(id, at)?;
                Ok((id, evicted))
            });
        match begun {
            Ok((id, evicted)) => {
                self.discard_presentations(evicted, PresentationDiscardReason::Dropped);
                Some(id)
            }
            Err(error) => {
                self.degrade_presentations("frame trace begin", &error, at);
                None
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
    ) {
        let Some(trace) = trace else {
            return;
        };
        match self.pending_presentations.submit(frame, trace, at) {
            Ok(replaced) => {
                self.discard_presentations(replaced, PresentationDiscardReason::Replaced)
            }
            Err(error) => self.degrade_presentations("frame submit", &error, at),
        }
    }

    /// End the trace of a frame that never reached an output.
    pub(super) fn drop_presentation(
        &mut self,
        trace: Option<TraceFrameId>,
        reason: DropReason,
        at: Duration,
    ) {
        let Some(trace) = trace else {
            return;
        };
        match self.pending_presentations.dropped(trace, at, reason) {
            Ok(discarded) => {
                self.discard_presentations(discarded, PresentationDiscardReason::Dropped)
            }
            Err(error) => self.degrade_presentations("frame drop", &error, at),
        }
    }
}
