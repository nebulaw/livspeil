// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Composing the damaged part of a frame into a free screen buffer and
//! submitting it.

use std::time::Duration;

use livspeil_floor::session::{DamageRect, Frame};
use livspeil_ui_compositor::{DropReason, OutputPlan};
use livspeil_ui_core::Damage;
use livspeil_ui_host_winit::{SceneRenderer, SurfaceSource};
use livspeil_ui_layout::Size;

use super::Host;
use crate::session::SessionScreen;

impl<R: SceneRenderer> Host<R> {
    /// Draw what the free buffer missed since it was last drawn (frame
    /// `now`) into it, and queue the windows it shows for presentation
    /// feedback.
    /// Compose the damaged part of the frame into a free buffer and submit
    /// it; true when a frame was submitted.
    pub(super) fn draw_damage(
        &mut self,
        scene: &livspeil_ui_core::Scene,
        viewport: Size,
        now: u64,
        trace_at: Duration,
        plan: Option<OutputPlan>,
    ) -> Result<bool, String> {
        // Composition needs the plan its route came from; without one the
        // controller did not allow a frame this turn.
        if plan.is_none() {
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
        let trace_id = self.st.begin_presentation(&visible, trace_at)?;
        let (Some(gpu), Some(screen)) = (self.st.gpu.as_ref(), self.st.screen.as_mut()) else {
            self.st
                .drop_presentation(trace_id, DropReason::NoBuffer, self.start.elapsed())?;
            return Ok(false);
        };
        let output_damage = physical_damage(&damage, self.st.scale, screen.size());
        let (pictures, app, renderer) = (&mut self.pictures, &mut self.app, &mut self.renderer);
        pictures.begin_frame();
        let drawn_result =
            screen.render_damaged(&gpu.context.queue, self.st.scale, output_damage, |target| {
                let mut source = |request| pictures.picture(app, request);
                renderer
                    .render_damaged(&gpu.context, target, scene, &mut source, &damage)
                    .map_err(|e| e.to_string())
            });
        pictures.end_frame();
        let buffer = match drawn_result {
            Ok(Some(buffer)) => buffer,
            Ok(None) => {
                self.st
                    .drop_presentation(trace_id, DropReason::NoBuffer, self.start.elapsed())?;
                return Ok(false);
            }
            Err(error) => {
                self.st.drop_presentation(
                    trace_id,
                    DropReason::RenderFailure,
                    self.start.elapsed(),
                )?;
                return Err(format!("session frame failed: {error}"));
            }
        };
        if let Some(slot) = self.st.drawn_at.get_mut(buffer) {
            *slot = Some(now);
        }
        self.st.frame_submitted(
            "composed output submission",
            Frame::Buffer(buffer),
            trace_id,
            plan,
            self.start.elapsed(),
        )?;
        // "Present" and buffer releases go out from completion callbacks.
        // The dedicated poller waits for them without blocking input.
        if let Some(poller) = &self.gpu_poller {
            poller.submitted();
        }
        Ok(true)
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
