// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The one sequence by which a frame reaches the output: open its
//! presentation trace, put the frame on the screen, then either book it as
//! submitted or end its trace as dropped.

use std::time::Duration;

use livspeil_floor::session::Frame;
use livspeil_ui_compositor::{DropReason, PresentDecision};

use super::super::end::GpuFailure;
use super::State;
use crate::nested::server::PresentedWindow;

/// A frame about to be put on the output.
pub(in crate::session_host) struct Outgoing<'a> {
    /// The windows it shows.
    pub(in crate::session_host) visible: &'a [PresentedWindow],
    /// When it was begun.
    pub(in crate::session_host) begun: Duration,
    /// What it is, for the log.
    pub(in crate::session_host) context: &'a str,
    /// The turn's decision, which allowed it.
    pub(in crate::session_host) decision: PresentDecision,
}

impl State {
    /// Give the output the frame `put_on_output` produces, with the
    /// presentation bookkeeping around it. `put_on_output` answers the frame
    /// it put on the screen, `None` when the screen had no buffer for it (the
    /// trace ends as dropped, the frame stays out), or the GPU's failure
    /// (the trace ends as dropped and the failure goes on to end the session,
    /// D107). `clock` tells the time once that is done. True when a frame
    /// was submitted. A bookkeeping failure degrades and is never an
    /// error here (D97).
    pub(in crate::session_host) fn submit_frame(
        &mut self,
        outgoing: Outgoing<'_>,
        clock: impl FnOnce() -> Duration,
        put_on_output: impl FnOnce(&mut Self) -> Result<Option<Frame>, GpuFailure>,
    ) -> Result<bool, GpuFailure> {
        let trace = self.begin_presentation(outgoing.visible, outgoing.begun);
        let put = put_on_output(self);
        let at = clock();
        match put {
            Ok(Some(frame)) => {
                self.frame_submitted(outgoing.context, frame, trace, outgoing.decision, at);
                Ok(true)
            }
            Ok(None) => {
                self.drop_presentation(trace, DropReason::NoBuffer, at);
                Ok(false)
            }
            Err(error) => {
                self.drop_presentation(trace, DropReason::RenderFailure, at);
                Err(error)
            }
        }
    }
}
