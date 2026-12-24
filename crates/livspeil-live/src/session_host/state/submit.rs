// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The one sequence by which a frame reaches the output: put it on the screen,
//! then the output controller awaits it, or it is abandoned.

use std::time::Duration;

use livspeil_floor::session::Frame;

use super::super::end::GpuFailure;
use super::super::presentations::draft;
use super::State;
use crate::nested::server::{PresentationDiscardReason, PresentedWindow};

/// A frame about to be put on the output.
pub(in crate::session_host) struct Outgoing<'a> {
    /// The windows it shows.
    pub(in crate::session_host) visible: &'a [PresentedWindow],
    /// Should the screen not take it, the same content goes another way in this
    /// turn: it is not lost.
    pub(in crate::session_host) or_composed: bool,
}

impl State {
    /// Give the output the frame `put_on_output` produces. That answers the
    /// frame it put on the screen, `None` when the screen did not take it, or
    /// the GPU's failure, which goes on to end the session (D107). `clock` tells
    /// the time once that is done. True when a frame was put on the output.
    pub(in crate::session_host) fn submit_frame(
        &mut self,
        outgoing: Outgoing<'_>,
        clock: impl FnOnce() -> Duration,
        put_on_output: impl FnOnce(&mut Self) -> Result<Option<Frame>, GpuFailure>,
    ) -> Result<bool, GpuFailure> {
        let draft = draft(outgoing.visible);
        let put = put_on_output(self);
        if let Ok(Some(frame)) = put {
            self.frame_submitted(draft, frame, clock());
            return Ok(true);
        }
        if put.is_err() || !outgoing.or_composed {
            let ended = self.presenter.abandoned(&draft);
            self.discard_presentations(&ended, PresentationDiscardReason::Dropped);
        }
        put.map(|_| false)
    }
}
