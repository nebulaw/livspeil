// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! One due frame: take the UI's frame (or the retained one), work out its
//! damage, offer the screen to a covering app, else compose.

use livspeil_ui_host_winit::SceneRenderer;

use super::super::end::GpuFailure;
use super::Host;
use super::scanout::ScanOut;
use crate::nested::server::WindowId;

impl<R: SceneRenderer> Host<R> {
    /// Draw a frame when one is due and a buffer is free: an app covering
    /// the screen goes to it as it is, else the damage is drawn into the
    /// free buffer.
    pub(in crate::session_host) fn draw(&mut self) -> Result<(), GpuFailure> {
        let buffer_free = self
            .st
            .output
            .screen
            .as_ref()
            .is_some_and(|screen| screen.free_buffer().is_some());
        let needs = self.st.scheduler.should_draw(&self.app);
        let decision = self.presenter_decision(
            self.start.elapsed(),
            needs,
            buffer_free,
            self.st.output.presenter.covering(),
            false,
        );
        if self.st.output.gpu.is_none() || decision.route().is_none() {
            return Ok(());
        }
        let drawn = self.draw_now();
        self.st.output.presenter.kept(self.start.elapsed());
        drawn
    }

    /// Draw the due frame: see [`Self::draw`].
    fn draw_now(&mut self) -> Result<(), GpuFailure> {
        let dt = self.st.scheduler.begin(self.start.elapsed());
        // The frame is moved out for this output transaction so nothing can
        // mutate the copy kept for a future content-only wake. It is put
        // back on every successful path below.
        let frame = self.retained_frame.take_or_draw(&mut self.app, dt);
        self.st.scheduler.end(frame.needs_next_frame);
        // Damage: what this frame changed, then what the buffer it goes
        // into missed since it was last drawn.
        let viewport = self.app.viewport();
        let pictures = &mut self.pictures;
        let changed = self
            .st
            .damage
            .damage(&frame.scene, viewport, |s| pictures.changed(s));
        self.st.output.history.push(changed);
        let now = self.st.output.frames;
        self.st.output.frames += 1;
        if let Some(screen) = self.st.output.screen.as_mut() {
            for id in self.pictures.take_gone_scanouts() {
                screen.forget(id);
            }
        }
        // From here on the frame goes to the screen.
        let ScanOut::Compose(decision) =
            self.scan_out_directly(&frame.scene, viewport, self.start.elapsed())?
        else {
            self.retained_frame.replace(frame);
            return Ok(());
        };
        let drawn = self.draw_damage(&frame.scene, viewport, now, decision)?;
        if !drawn {
            self.refresh_now(&frame.scene, None);
        }
        self.retained_frame.replace(frame);
        Ok(())
    }

    /// A draw that put nothing new on the screen: its refresh goes to the
    /// Floor now, with no flip to wait for, and answers frame callbacks only
    /// (the feedback of a frame still in flight is not its to end).
    /// Presenter keeps such draws to one a refresh, so a client committing
    /// only callbacks gets one answer a refresh; Presenter owns that rest
    /// interval.
    pub(super) fn refresh_now(&self, scene: &livspeil_ui_core::Scene, direct: Option<WindowId>) {
        let windows = self.pictures.visible(scene, direct);
        self.pictures.refreshed_without_flip(&windows);
    }
}
