// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The output controller as the host drives it, and what the Floor is told of the
//! frames that end without being shown. The controller cannot fail and neither
//! can this: bookkeeping never ends a session (D97).

use std::time::Duration;

use livspeil_floor::session::Frame;
use livspeil_ui_compositor::{Draft, PresentedContent};

use super::super::presentations::{sampled, target, windows};
use super::State;
use crate::nested::server::{PresentationDiscardReason, ToFloor};

impl State {
    /// Tell the Floor that `content` will not be shown by any frame on its way.
    /// A Floor that does not take it has stopped: it is logged (sampled) and
    /// left to `Host::pump`, which reads why from the Floor itself and ends the
    /// session on that.
    pub(super) fn discard_presentations(
        &mut self,
        content: &[PresentedContent],
        reason: PresentationDiscardReason,
    ) {
        let refused = windows(content).into_iter().find_map(|content| {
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

    /// The output starts afresh (a pause, a resume, a new screen): nothing on
    /// its way is asked about any more.
    pub(super) fn restart_output(&mut self) {
        let ended = self.presenter.reset();
        self.discard_presentations(&ended, PresentationDiscardReason::Reset);
        self.compose_next = false;
    }

    /// What the screen's buffers hold says nothing about the screen any more:
    /// each is drawn whole next.
    pub(in crate::session_host) fn forget_drawn(&mut self) {
        self.drawn_at.iter_mut().for_each(|drawn| *drawn = None);
    }

    /// The frame `draft` was put on the output as `frame` at `now`.
    pub(super) fn frame_submitted(&mut self, draft: Draft, frame: Frame, now: Duration) {
        self.identities
            .note(self.session_id, frame, draft.content(), "submitted");
        let ended = self.presenter.submitted(draft, target(frame), now);
        self.discard_presentations(&ended, PresentationDiscardReason::Replaced);
    }
}
