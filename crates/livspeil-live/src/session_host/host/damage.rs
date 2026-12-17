// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Composing the damaged part of a frame into a free screen buffer and
//! submitting it.

use std::time::Duration;

use livspeil_floor::session::{DamageRect, Frame};
use livspeil_ui_compositor::PresentDecision;
use livspeil_ui_core::{App, Damage, Scene};
use livspeil_ui_host_winit::{SceneRenderer, SurfaceSource};
use livspeil_ui_layout::Size;

use super::super::end::GpuFailure;
use super::super::state::{Outgoing, State, pointer_in};
use super::Host;
use crate::nested::Pictures;
use crate::session::SessionScreen;

impl<R: SceneRenderer> Host<R> {
    /// Compose what the free buffer missed since it was last drawn (frame
    /// `now`) into it and submit it; true when a frame was submitted.
    pub(super) fn draw_damage(
        &mut self,
        scene: &Scene,
        viewport: Size,
        now: u64,
        trace_at: Duration,
        decision: PresentDecision,
    ) -> Result<bool, GpuFailure> {
        if decision.route().is_none() {
            // The controller allowed no frame this turn.
            return Ok(false);
        }
        let Some(buffer) = self
            .st
            .screen
            .as_ref()
            .filter(|_| self.st.gpu.is_some())
            .and_then(SessionScreen::free_buffer)
        else {
            return Ok(false);
        };
        let age = self
            .st
            .drawn_at
            .get(buffer)
            .copied()
            .flatten()
            .map(|at| usize::try_from(now - at).unwrap_or(usize::MAX));
        let damage = self.st.history.since(age, viewport);
        if damage.is_empty() {
            // Nothing visible changed: the screen keeps what it shows.
            return Ok(false);
        }
        let visible = self.pictures.visible(scene, None);
        let start = self.start;
        let mut painter = Painter {
            pictures: &mut self.pictures,
            app: &mut self.app,
            renderer: &mut self.renderer,
        };
        let submitted = self.st.submit_frame(
            Outgoing {
                visible: &visible,
                begun: trace_at,
                context: "composed output submission",
                decision,
            },
            || start.elapsed(),
            |st| painter.render_damage(st, scene, &damage, now),
        )?;
        // "Present" and buffer releases go out from completion callbacks.
        // The dedicated poller waits for them without blocking input.
        if submitted && let Some(poller) = &self.gpu_poller {
            poller.submitted();
        }
        Ok(submitted)
    }
}

/// What draws a scene: the renderer, the app, and the apps' pictures.
struct Painter<'a, R> {
    pictures: &'a mut Pictures,
    app: &'a mut App,
    renderer: &'a mut R,
}

impl<R: SceneRenderer> Painter<'_, R> {
    /// Render `damage` of `scene` into a free screen buffer, which then
    /// holds frame `now`. `None` when the screen or its GPU is gone or no
    /// buffer is free.
    fn render_damage(
        &mut self,
        st: &mut State,
        scene: &Scene,
        damage: &Damage,
        now: u64,
    ) -> Result<Option<Frame>, GpuFailure> {
        let (Some(gpu), Some(screen)) = (st.gpu.as_ref(), st.screen.as_mut()) else {
            return Ok(None);
        };
        let output_damage = physical_damage(damage, st.scale, screen.size());
        let pointer = pointer_in(st.cursor);
        let Painter {
            pictures,
            app,
            renderer,
        } = self;
        pictures.begin_frame();
        let drawn_result = screen.render_damaged(
            &gpu.context.queue,
            st.scale,
            output_damage,
            pointer,
            |target| {
                let mut source = |request| pictures.picture(app, request);
                renderer
                    .render_damaged(&gpu.context, target, scene, &mut source, damage)
                    .map_err(|e| e.to_string())
            },
        );
        pictures.end_frame();
        let buffer = match drawn_result {
            Ok(Some(buffer)) => buffer,
            Ok(None) => return Ok(None),
            Err(error) => return Err(GpuFailure::Frame(error)),
        };
        if let Some(slot) = st.drawn_at.get_mut(buffer) {
            *slot = Some(now);
        }
        Ok(Some(Frame::Buffer(buffer)))
    }
}

/// Convert logical UI damage into clipped physical-pixel rectangles for DRM.
/// Full damage remains `None`, covering scale and viewport changes safely.
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn physical_damage(damage: &Damage, scale: f32, size: (u32, u32)) -> Option<Vec<DamageRect>> {
    let Damage::Rects(rects) = damage else {
        return None;
    };
    let max_x = size.0.min(i32::MAX as u32) as f32;
    let max_y = size.1.min(i32::MAX as u32) as f32;
    let mut output = Vec::with_capacity(rects.len());
    for rect in rects {
        let x1 = (rect.x * scale).floor().clamp(0.0, max_x) as i32;
        let y1 = (rect.y * scale).floor().clamp(0.0, max_y) as i32;
        let x2 = ((rect.x + rect.width) * scale).ceil().clamp(0.0, max_x) as i32;
        let y2 = ((rect.y + rect.height) * scale).ceil().clamp(0.0, max_y) as i32;
        if x2 > x1 && y2 > y1 {
            output.push(DamageRect {
                x: x1,
                y: y1,
                width: (x2 - x1) as u32,
                height: (y2 - y1) as u32,
            });
        }
    }
    Some(output)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn physical_damage_rounds_out_and_clips_to_the_screen() {
        let damage = Damage::Rects(vec![livspeil_ui_layout::Rect::new(-1.0, 1.25, 3.1, 2.1)]);
        assert_eq!(
            physical_damage(&damage, 2.0, (4, 5)),
            Some(vec![DamageRect {
                x: 0,
                y: 2,
                width: 4,
                height: 3,
            }])
        );
        assert_eq!(physical_damage(&Damage::Full, 2.0, (4, 5)), None);
    }
}
