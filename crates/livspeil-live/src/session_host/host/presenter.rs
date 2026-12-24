// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Asking the output controller what to do with a snapshot of the host, and
//! telling the Floor when variable refresh changes.

use std::time::Duration;

use livspeil_floor::session::ToSession;
use livspeil_ui_compositor::{Covering, PresentDecision, PresenterInput};
use livspeil_ui_host_winit::SceneRenderer;

use super::Host;

impl<R: SceneRenderer> Host<R> {
    /// Reconcile policy after input and app events, including idle VRR expiry.
    pub(in crate::session_host) fn reconcile_presenter(&mut self) {
        let buffer_free = self
            .st
            .output
            .screen
            .as_ref()
            .is_some_and(|screen| screen.free_buffer().is_some());
        self.presenter_decision(
            self.start.elapsed(),
            self.st.scheduler.should_draw(&self.app),
            buffer_free,
            self.st.output.presenter.covering(),
            false,
        );
    }

    /// The output controller's decision for this snapshot, with the Floor told
    /// the variable refresh it wants.
    pub(super) fn presenter_decision(
        &mut self,
        now: Duration,
        needs_frame: bool,
        buffer_available: bool,
        covering: Option<Covering>,
        scanout_allowed: bool,
    ) -> PresentDecision {
        let decision = self.st.output.presenter.decide(PresenterInput {
            now,
            screen_ready: self.st.output.screen.is_some(),
            needs_frame,
            buffer_available,
            covering,
            scanout_allowed,
            no_scanout: self.st.switches.is_on(crate::mode::Switch::NoScanout),
        });
        self.ask_vrr(decision.variable_refresh());
        decision
    }

    /// Ask the Floor for variable refresh `on`, when that changes.
    pub(super) fn ask_vrr(&mut self, on: bool) {
        if on != self.st.output.vrr {
            self.st.output.vrr = on;
            self.sender.send(ToSession::Vrr(on));
        }
    }
}
