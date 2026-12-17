// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! One due frame: take the UI's frame (or the retained one), work out its
//! damage, offer the screen to a covering app, else compose.

use std::time::{Duration, Instant};

use livspeil_ui_host_winit::SceneRenderer;

use super::super::{overlay, timing};
use super::Host;
use super::scanout::ScanOut;
use crate::mode::{Drawn, FrameMark};
use crate::nested::server::WindowId;

impl<R: SceneRenderer> Host<R> {
    /// Draw a frame when one is due and a buffer is free: an app covering
    /// the screen goes to it as it is, else the damage is drawn into the
    /// free buffer.
    pub(in crate::session_host) fn draw(&mut self) -> Result<(), String> {
        let buffer_free = self
            .st
            .screen
            .as_ref()
            .is_some_and(|screen| screen.free_buffer().is_some());
        let needs = self.st.scheduler.should_draw(&self.app);
        let decision = self.presenter_decision(
            self.start.elapsed(),
            needs,
            buffer_free,
            self.st.presenter.covering().unwrap_or(None),
            false,
        );
        if self.st.gpu.is_none() || decision.decision.route().is_none() {
            return Ok(());
        }
        let content_only = !self.app.needs_ui_frame()
            && self.app.picture_frame_requested()
            && self.retained_frame.is_some();
        let drawn = self.draw_now(content_only);
        self.st.keep_if_idle(self.start.elapsed())?;
        drawn
    }

    /// Draw the due frame: see [`Self::draw`].
    pub(super) fn draw_now(&mut self, content_only: bool) -> Result<(), String> {
        if self.st.timing.wanted() {
            let answer = livspeil_inspect::Inspection::of(&timing::Timing {
                st: &self.st,
                presenter: &self.st.presenter,
            });
            self.st.timing.answer(answer);
        }
        let began = Instant::now();
        let dt = self.st.scheduler.begin(self.start.elapsed());
        let mut frame = if content_only {
            // The retained scene is moved out for this output transaction so
            // damage tinting cannot clone it or mutate the copy kept for a
            // future content-only wake. It is restored on every successful
            // path below.
            self.retained_frame
                .take_content(&mut self.app)
                .ok_or("content-only output has no retained UI frame")?
        } else {
            self.app.draw_frame(dt)
        };
        self.st.scheduler.end(frame.needs_next_frame);
        // Damage: what this frame changed, then what the buffer it goes
        // into missed since it was last drawn.
        let viewport = self.app.viewport();
        let pictures = &mut self.pictures;
        let changed = self
            .st
            .damage
            .damage(&frame.scene, viewport, |s| pictures.changed(s));
        let show = self.st.switches.is_on(crate::mode::Switch::ShowDamage);
        let (changed, tint) = overlay::damage_with_tint(changed, &self.st.tint, show, viewport);
        let damaged = crate::mode::damaged_share(&changed, viewport);
        self.st.tint = tint;
        self.st.history.push(changed);
        let now = self.st.frames;
        self.st.frames += 1;
        if let Some(screen) = self.st.screen.as_mut() {
            for id in self.pictures.take_gone_scanouts() {
                screen.forget(id);
            }
        }
        // From here on the frame goes to the screen.
        let composing = Instant::now();
        let trace_at = self.start.elapsed();
        let ScanOut::Compose(plan) = self.scan_out_directly(&frame.scene, viewport, trace_at)?
        else {
            self.retained_frame.replace(frame);
            self.mark(began, composing, dt, Drawn::Scanout, damaged);
            return Ok(());
        };
        // The tint goes on top for this frame only.
        let own = frame.scene.commands.len();
        frame
            .scene
            .commands
            .extend(overlay::tint_commands(&self.st.tint));
        let drawn = self.draw_damage(&frame.scene, viewport, now, trace_at, plan);
        frame.scene.commands.truncate(own);
        let drawn = drawn?;
        if !drawn {
            self.refresh_now(&frame.scene, None);
        }
        self.mark(
            began,
            composing,
            dt,
            if drawn { Drawn::Composed } else { Drawn::Kept },
            damaged,
        );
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

    /// The Debug mode's timeline: this frame, begun at `began` `dt` seconds
    /// after the last, while the mode records.
    pub(super) fn mark(
        &mut self,
        began: Instant,
        composing: Instant,
        dt: f32,
        drawn: Drawn,
        damaged: f32,
    ) {
        let timeline = &self.st.timeline;
        if !timeline.recording() {
            return;
        }
        let missed = self.st.vblank.missed.saturating_sub(self.st.missed_marked);
        self.st.missed_marked = self.st.vblank.missed;
        timeline.set_budget(self.st.scheduler.interval());
        timeline.push(FrameMark {
            interval: Duration::from_secs_f32(dt.max(0.0)),
            work: Some(began.elapsed()),
            compose: Some(composing.elapsed()),
            drawn: Some(drawn),
            damaged: Some(damaged),
            missed: u32::try_from(missed).unwrap_or(u32::MAX),
        });
    }
}
