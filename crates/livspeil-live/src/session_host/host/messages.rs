// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Taking in one of the session's messages: the apps' buffers the screen
//! released or refused, then what pause, resume, the first screen and the GPU
//! change in the Floor, the pictures and the environment.

use livspeil_floor::session::{Frame, FromSession};
use livspeil_ui_host_winit::{SceneRenderer, SurfaceSource};

use super::super::end::SessionEnd;
use super::super::gpu_poller::GpuPoller;
use super::Host;
use crate::session::SessionScreen;
use crate::session_environment::SessionEnvironment;

impl<R: SceneRenderer> Host<R> {
    /// Take in one of the session's messages: the apps' buffers the screen
    /// let go of or refused, the state's handling, then the pause, resume,
    /// first screen and GPU that the Floor and the pictures follow.
    pub(in crate::session_host) fn session_message(
        &mut self,
        message: FromSession,
    ) -> Result<(), SessionEnd> {
        let paused = matches!(&message, FromSession::Paused);
        let resumed = matches!(&message, FromSession::Resumed { .. });
        let accepted_screen = matches!(&message, FromSession::Screen(_));
        let prior_screen = self.st.output.screen.as_ref().map(SessionScreen::serial);
        // Apps' buffers the screen showed as they are.
        match &message {
            FromSession::Free {
                frame: Frame::Client(id),
                ..
            } => {
                self.pictures.off_screen(*id, false);
            }
            FromSession::Refused { id, .. } => {
                tracing::info!(
                    session_id = self.st.session_id,
                    buffer = id,
                    "direct scanout refused; drawing buffer"
                );
                self.pictures.off_screen(*id, true);
                self.app.request_frame();
            }
            // A screen `screen_connected` ignores as stale changes nothing:
            // the current screen still scans these buffers out.
            FromSession::Screen(info) if self.st.accepts_screen(info.serial) => {
                self.pictures.all_off_screen();
            }
            _ => {}
        }
        let attach = matches!(message, FromSession::Gpu { .. }) && self.st.output.gpu.is_none();
        self.st.handle(
            message,
            &self.sender,
            &mut self.app,
            self.start.elapsed(),
            (self.live, self.pointer_view),
        )?;
        let new_screen = accepted_screen
            && self.st.output.screen.as_ref().map(SessionScreen::serial) != prior_screen;
        if paused || resumed || new_screen {
            self.ask_vrr(false);
        }
        if paused {
            // Return nested client leases before the Floor is told to
            // withdraw its seat. This ordering keeps a VT pause from racing
            // a new client commit into the renderer boundary.
            self.pictures.pause();
            self.nested.set_paused(true);
        } else if resumed {
            self.nested.set_paused(false);
            self.pictures.resume();
            // Another console's session may have published its display.
            if let Some(environment) = &mut self.session_environment {
                environment.resumed();
            }
        }
        if accepted_screen && self.publish_environment && self.session_environment.is_none() {
            self.session_environment = Some(SessionEnvironment::start(&self.socket));
            crate::releases::record_session_start();
        }
        if attach && let Some(gpu) = &self.st.output.gpu {
            // Apps draw on this GPU: the Floor offers what it imports, then
            // the programs asked for start.
            if self.gpu_poller.is_none() {
                let poller =
                    GpuPoller::start(&gpu.context.device, self.wake.clone(), self.completion_hold)
                        .map_err(SessionEnd::Start)?;
                self.pictures.poll_completions_with(poller.waker());
                self.gpu_poller = Some(poller);
            }
            self.pictures.attach(&gpu.surface_gpu());
        }
        Ok(())
    }
}
