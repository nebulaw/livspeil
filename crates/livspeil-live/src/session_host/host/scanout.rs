// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Direct scanout: an opaque app covering the screen goes to it as it is,
//! when the controller selects it and the picture can be imported.

use std::time::Duration;

use livspeil_floor::session::Frame;
use livspeil_ui_compositor::{
    ContentKind as PresentContentKind, Covering, DropReason, NodeId, OutputPlan, PresentDecision,
};
use livspeil_ui_core::covering_surface;
use livspeil_ui_host_winit::SceneRenderer;
use livspeil_ui_layout::Size;

use super::super::state::composed_plan;
use super::Host;
use crate::nested::server::WindowId;
use crate::pictures::Direct;
use crate::session::SessionScreen;

/// How a turn's scanout attempt ended.
pub(super) enum ScanOut {
    /// An app's buffer went to the screen as it is.
    Presented,
    /// Compose the scene, under this plan (none: not allowed this turn).
    Compose(Option<OutputPlan>),
}

impl<R: SceneRenderer> Host<R> {
    /// Present one opaque covering app directly when Presenter selects
    /// scanout and the Pictures adapter confirms the candidate is eligible.
    pub(super) fn scan_out_directly(
        &mut self,
        scene: &livspeil_ui_core::Scene,
        viewport: Size,
        trace_at: Duration,
    ) -> Result<ScanOut, String> {
        let covering = self
            .live
            .read(&self.app)
            .hardware_pointer()
            .then(|| covering_surface(scene, viewport))
            .flatten();
        // Whether the covering app brought this frame, before scanout
        // takes it: a redraw of something else is not a frame of the app.
        let Some(screen_size) = self.st.screen.as_ref().map(SessionScreen::size) else {
            return Ok(ScanOut::Presented);
        };
        let new_frame = covering.is_some_and(|surface| self.pictures.changed(surface));
        let covering_facts = covering.map(|surface| Covering {
            surface: NodeId(surface.0),
            content: match self.pictures.content(surface) {
                livspeil_floor::server::ContentKind::None => PresentContentKind::Unknown,
                livspeil_floor::server::ContentKind::Photo => PresentContentKind::Photo,
                livspeil_floor::server::ContentKind::Video => PresentContentKind::Video,
                livspeil_floor::server::ContentKind::Game => PresentContentKind::Game,
            },
            new_frame,
        });
        let no_scanout = self.st.switches.is_on(crate::mode::Switch::NoScanout);
        let scanout_allowed = covering.is_some_and(|surface| {
            !no_scanout
                && self.st.seat.scanout.allows(self.pictures.content(surface))
                && self.pictures.scanout_eligible(surface, screen_size)
        });
        let decided =
            self.presenter_decision(trace_at, true, true, covering_facts, scanout_allowed);
        let decision = decided.decision;
        // The plan to compose under, when this turn ends in composition.
        let mut compose = decided.plan.and_then(composed_plan);
        let direct = match decision {
            PresentDecision::Scanout { surface, .. }
                if scanout_allowed
                    && !no_scanout
                    && covering == Some(livspeil_ui_core::SurfaceId(surface.0)) =>
            {
                self.pictures
                    .scanout(livspeil_ui_core::SurfaceId(surface.0), screen_size)
                    .map(|direct| (WindowId(surface.0), direct))
            }
            _ => None,
        };
        if matches!(decision, PresentDecision::Scanout { .. }) && direct.is_none() {
            tracing::debug!(
                session_id = self.st.session_id,
                frame_id = self.st.frames,
                "scanout candidate unavailable at transfer; selecting composition"
            );
            compose = self.select_composition(self.start.elapsed(), covering_facts);
        }
        if direct.is_some() != self.st.direct {
            self.st.direct = direct.is_some();
            tracing::info!(
                session_id = self.st.session_id,
                frame_id = self.st.frames,
                direct = self.st.direct,
                "direct scanout state changed"
            );
        }
        let direct_presented = match direct {
            None => false,
            Some((window, Direct::Showing)) => {
                self.refresh_now(scene, Some(window));
                true
            }
            Some((window, Direct::Present { id, plane, size })) => {
                let visible = self.pictures.visible(scene, Some(window));
                let trace_id = self.st.begin_presentation(&visible, trace_at)?;
                if self
                    .st
                    .screen
                    .as_mut()
                    .is_some_and(|screen| screen.scanout(id, plane, size))
                {
                    self.st.frame_submitted(
                        "direct output submission",
                        Frame::Client(id),
                        trace_id,
                        decided.plan,
                        self.start.elapsed(),
                    )?;
                } else {
                    self.st.drop_presentation(
                        trace_id,
                        DropReason::NoBuffer,
                        self.start.elapsed(),
                    )?;
                    self.pictures.off_screen(id, false);
                    self.refresh_now(scene, None);
                    let compose = self.select_composition(self.start.elapsed(), covering_facts);
                    return Ok(ScanOut::Compose(compose));
                }
                true
            }
        };
        Ok(if direct_presented {
            ScanOut::Presented
        } else {
            ScanOut::Compose(compose)
        })
    }
}
