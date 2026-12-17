// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Direct scanout: an opaque app covering the screen goes to it as it is,
//! when the controller selects it and the picture can be imported.

use std::time::Duration;

use livspeil_floor::server::DmabufPlane;
use livspeil_floor::session::Frame;
use livspeil_ui_compositor::{
    ContentKind as PresentContentKind, Covering, NodeId, OutputPlan, PresentDecision,
};
use livspeil_ui_core::{SurfaceId, covering_surface};
use livspeil_ui_host_winit::SceneRenderer;
use livspeil_ui_layout::Size;

use super::super::end::GpuFailure;
use super::super::state::{Outgoing, composed_plan};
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

/// What the scene offers the screen this turn: the app covering it, if any,
/// as the controller sees it, and whether its buffer may go to the screen.
struct Candidate {
    surface: Option<SurfaceId>,
    facts: Option<Covering>,
    allowed: bool,
}

impl<R: SceneRenderer> Host<R> {
    /// Present one opaque covering app directly when Presenter selects
    /// scanout and the Pictures adapter confirms the candidate is eligible.
    pub(super) fn scan_out_directly(
        &mut self,
        scene: &livspeil_ui_core::Scene,
        viewport: Size,
        trace_at: Duration,
    ) -> Result<ScanOut, GpuFailure> {
        let Some(screen_size) = self.st.screen.as_ref().map(SessionScreen::size) else {
            return Ok(ScanOut::Presented);
        };
        let candidate = self.scanout_candidate(scene, viewport, screen_size);
        let decided =
            self.presenter_decision(trace_at, true, true, candidate.facts, candidate.allowed);
        // The plan to compose under, when this turn ends in composition.
        let mut compose = decided.plan.and_then(composed_plan);
        let direct = self.take_direct(decided.decision, &candidate, screen_size);
        if matches!(decided.decision, PresentDecision::Scanout { .. }) && direct.is_none() {
            tracing::debug!(
                session_id = self.st.session_id,
                frame_id = self.st.frames,
                "scanout candidate unavailable at transfer; selecting composition"
            );
            compose = self.select_composition(self.start.elapsed(), candidate.facts);
        }
        self.note_direct(direct.is_some());
        let presented = match direct {
            None => false,
            Some((window, Direct::Showing)) => {
                self.refresh_now(scene, Some(window));
                true
            }
            Some((window, Direct::Present { id, plane, size })) => {
                if self.present_direct(scene, window, (id, plane, size), trace_at, decided.plan)? {
                    true
                } else {
                    self.pictures.off_screen(id, false);
                    self.refresh_now(scene, None);
                    let compose = self.select_composition(self.start.elapsed(), candidate.facts);
                    return Ok(ScanOut::Compose(compose));
                }
            }
        };
        Ok(if presented {
            ScanOut::Presented
        } else {
            ScanOut::Compose(compose)
        })
    }

    /// The covering app of `scene`, when the hardware pointer lets it go to
    /// the screen at all, and whether its buffer may. Whether the app
    /// brought this frame is read before scanout takes it: a redraw of
    /// something else is not a frame of the app.
    fn scanout_candidate(
        &mut self,
        scene: &livspeil_ui_core::Scene,
        viewport: Size,
        screen_size: (u32, u32),
    ) -> Candidate {
        let surface = self
            .live
            .read(&self.app)
            .hardware_pointer()
            .then(|| covering_surface(scene, viewport))
            .flatten();
        let new_frame = surface.is_some_and(|surface| self.pictures.changed(surface));
        let facts = surface.map(|surface| Covering {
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
        let allowed = surface.is_some_and(|surface| {
            !no_scanout
                && self.st.seat.scanout.allows(self.pictures.content(surface))
                && self.pictures.scanout_eligible(surface, screen_size)
        });
        Candidate {
            surface,
            facts,
            allowed,
        }
    }

    /// The buffer to scan out when the controller chose scanout of the
    /// candidate and the Pictures adapter hands it over.
    fn take_direct(
        &mut self,
        decision: PresentDecision,
        candidate: &Candidate,
        screen_size: (u32, u32),
    ) -> Option<(WindowId, Direct)> {
        match decision {
            PresentDecision::Scanout { surface, .. }
                if candidate.allowed && candidate.surface == Some(SurfaceId(surface.0)) =>
            {
                self.pictures
                    .scanout(SurfaceId(surface.0), screen_size)
                    .map(|direct| (WindowId(surface.0), direct))
            }
            _ => None,
        }
    }

    /// Record whether the screen shows an app's buffer as it is (`st.direct`)
    /// and log when that changes.
    fn note_direct(&mut self, direct: bool) {
        if direct == self.st.direct {
            return;
        }
        self.st.direct = direct;
        tracing::info!(
            session_id = self.st.session_id,
            frame_id = self.st.frames,
            direct,
            "direct scanout state changed"
        );
    }

    /// Give the screen buffer `id` of `window` as it is; false when there
    /// is no screen or it is paused (nothing was sent). A plane the Floor
    /// refuses is reported later, as a Floor message.
    fn present_direct(
        &mut self,
        scene: &livspeil_ui_core::Scene,
        window: WindowId,
        (id, plane, size): (u64, DmabufPlane, (u32, u32)),
        trace_at: Duration,
        plan: Option<OutputPlan>,
    ) -> Result<bool, GpuFailure> {
        let visible = self.pictures.visible(scene, Some(window));
        let start = self.start;
        self.st.submit_frame(
            Outgoing {
                visible: &visible,
                begun: trace_at,
                context: "direct output submission",
                plan,
            },
            || start.elapsed(),
            |st| {
                let accepted = st
                    .screen
                    .as_mut()
                    .is_some_and(|screen| screen.scanout(id, plane, size));
                Ok(accepted.then_some(Frame::Client(id)))
            },
        )
    }
}
