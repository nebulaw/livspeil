// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The one sequence by which a frame reaches the output: open its
//! presentation trace, put the frame on the screen, then either book it as
//! submitted or end its trace as dropped.

use std::time::Duration;

use livspeil_floor::session::Frame;
use livspeil_ui_compositor::{DropReason, OutputPlan};
use livspeil_ui_host_winit::SceneRenderer;

use super::Host;
use crate::nested::server::PresentedWindow;

impl<R: SceneRenderer> Host<R> {
    /// Give the output the frame `put_on_output` produces, with the
    /// presentation bookkeeping around it. `visible` are the windows the
    /// frame shows. `put_on_output` answers the frame it put on the screen,
    /// `None` when the screen had no buffer for it (the trace ends as
    /// dropped, the frame stays out), or an error when rendering failed (the
    /// trace ends as dropped and the error goes on to end the session).
    /// True when a frame was submitted. A bookkeeping failure degrades and
    /// never ends the session (D97).
    pub(super) fn submit_frame(
        &mut self,
        visible: &[PresentedWindow],
        trace_at: Duration,
        context: &str,
        plan: Option<OutputPlan>,
        put_on_output: impl FnOnce(&mut Self) -> Result<Option<Frame>, String>,
    ) -> Result<bool, String> {
        let trace = self.st.begin_presentation(visible, trace_at)?;
        match put_on_output(self) {
            Ok(Some(frame)) => {
                self.st
                    .frame_submitted(context, frame, trace, plan, self.start.elapsed())?;
                Ok(true)
            }
            Ok(None) => {
                self.st
                    .drop_presentation(trace, DropReason::NoBuffer, self.start.elapsed())?;
                Ok(false)
            }
            Err(error) => {
                self.st.drop_presentation(
                    trace,
                    DropReason::RenderFailure,
                    self.start.elapsed(),
                )?;
                Err(error)
            }
        }
    }
}
