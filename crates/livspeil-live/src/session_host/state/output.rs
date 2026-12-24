// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The output: its screen, what its buffers hold, the controller as the host
//! drives it, and what the Floor is told of the frames that end without being
//! shown. The controller cannot fail and neither
//! can this: bookkeeping never ends a session (D97).

use std::time::Duration;

use livspeil_floor::session::Frame;
use livspeil_ui_compositor::{Draft, OutputController, PresentedContent, RefreshMode};
use livspeil_ui_core::DamageHistory;

use super::super::presentations::{IdentityLog, sampled, target, windows};
use crate::nested::server::{FloorSender, PresentationDiscardReason, ToFloor};
use crate::session::SessionScreen;
use crate::session_gpu::SessionGpu;

/// How many frames of damage are kept: more than buffers, so a buffer
/// left out for a frame or two is still drawn in part.
const DAMAGE_FRAMES: usize = 8;

/// Everything of one output, which one owner drives: the host's thread now, the
/// output's own later (stage 3).
pub(in crate::session_host) struct OutputState {
    pub(super) floor: FloorSender,
    pub(super) session_id: u64,
    pub(in crate::session_host) gpu: Option<SessionGpu>,
    pub(in crate::session_host) screen: Option<SessionScreen>,
    /// What the frames before changed.
    pub(in crate::session_host) history: DamageHistory,
    /// The frame each screen buffer last got (`None`: none, or its
    /// contents are not known).
    pub(in crate::session_host) drawn_at: Vec<Option<u64>>,
    /// Frames drawn.
    pub(in crate::session_host) frames: u64,
    /// An app's buffer was last shown as it is (direct scanout).
    pub(in crate::session_host) direct: bool,
    /// An app's buffer did not reach the screen: Live composes until a frame
    /// is shown, whatever the app commits meanwhile.
    pub(in crate::session_host) compose_next: bool,
    /// VRR was asked for.
    pub(in crate::session_host) vrr: bool,
    /// Sole owner of timing, route and variable refresh, and of which frames the
    /// screen has not answered about.
    pub(in crate::session_host) presenter: OutputController,
    /// The sampled log of the windows in frames.
    pub(super) identities: IdentityLog,
    /// Discards the Floor did not take, which only a stopped Floor does.
    floor_refusals: u64,
}

impl OutputState {
    /// An output with no screen yet, refreshing as `mode` says.
    pub(super) fn new(floor: FloorSender, session_id: u64, mode: RefreshMode) -> Self {
        let mut presenter = OutputController::standard();
        presenter.set_refresh_mode(mode);
        Self {
            floor,
            session_id,
            gpu: None,
            screen: None,
            history: DamageHistory::new(DAMAGE_FRAMES),
            drawn_at: Vec::new(),
            frames: 0,
            direct: false,
            compose_next: false,
            vrr: false,
            presenter,
            identities: IdentityLog::default(),
            floor_refusals: 0,
        }
    }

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
    pub(super) fn restart(&mut self) {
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

    /// The session is over: the Floor hears of what will not be shown, and the
    /// log what became of the frames.
    pub(super) fn end(&mut self) {
        let ended = self.presenter.reset();
        self.discard_presentations(&ended, PresentationDiscardReason::Teardown);
        let stats = self.presenter.stats();
        let flights = stats.flights;
        if flights.submitted > 0 {
            let (windows, not_logged) = self.identities.totals();
            tracing::info!(
                session_id = self.session_id,
                submitted = flights.submitted,
                shown = flights.shown,
                released = flights.released,
                replaced = flights.replaced,
                abandoned = flights.abandoned,
                reset = flights.reset,
                windows,
                not_logged,
                "session frames"
            );
        }
        let odd = [
            flights.overdue,
            flights.overlapped,
            flights.unmatched,
            flights.refused,
            flights.lost,
            stats.clamped,
        ];
        if odd.iter().any(|&count| count > 0) {
            tracing::warn!(
                session_id = self.session_id,
                overdue = flights.overdue,
                overlapped = flights.overlapped,
                unmatched = flights.unmatched,
                refused = flights.refused,
                lost = flights.lost,
                clamped = stats.clamped,
                "output boundary counters"
            );
        }
    }
}
