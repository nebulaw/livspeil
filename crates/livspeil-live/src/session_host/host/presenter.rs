// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Asking the output controller what to do with a snapshot of the host, and
//! telling the Floor when variable refresh changes.

use std::time::Duration;

use livspeil_floor::session::ToSession;
use livspeil_ui_compositor::{Covering, OutputPlan, PresentDecision, PresenterInput, WaitReason};
use livspeil_ui_host_winit::SceneRenderer;

use super::super::state::composed_plan;
use super::Host;

/// What the output controller decided for one snapshot, and the plan to
/// acknowledge when the decision's route is taken. `plan` is `None` when the
/// controller refused the snapshot (the decision is then a wait).
#[derive(Clone, Copy, Debug)]
pub(super) struct Decided {
    pub(super) decision: PresentDecision,
    pub(super) plan: Option<OutputPlan>,
}

impl<R: SceneRenderer> Host<R> {
    /// Reconcile policy after input and app events, including idle VRR expiry.
    pub(in crate::session_host) fn reconcile_presenter(&mut self) {
        let buffer_free = self
            .st
            .screen
            .as_ref()
            .is_some_and(|screen| screen.free_buffer().is_some());
        let decision = self.presenter_decision(
            self.start.elapsed(),
            self.st.scheduler.should_draw(&self.app),
            buffer_free,
            self.st.presenter.covering().unwrap_or(None),
            false,
        );
        self.ask_vrr(decision.decision.variable_refresh());
    }

    pub(super) fn presenter_decision(
        &mut self,
        now: Duration,
        needs_frame: bool,
        buffer_available: bool,
        covering: Option<Covering>,
        scanout_allowed: bool,
    ) -> Decided {
        let decided = match self.st.presenter.decide(PresenterInput {
            now,
            screen_ready: self.st.screen.is_some(),
            needs_frame,
            buffer_available,
            covering,
            scanout_allowed,
            no_scanout: self.st.switches.is_on(crate::mode::Switch::NoScanout),
        }) {
            Ok(plan) => Decided {
                decision: plan.decision,
                plan: Some(plan),
            },
            Err(error) => {
                tracing::error!(
                    session_id = self.st.session_id,
                    error = %error,
                    "output controller rejected host snapshot"
                );
                Decided {
                    decision: PresentDecision::Wait {
                        reason: WaitReason::NoBuffer,
                        retry_at: None,
                        variable_refresh: self
                            .st
                            .presenter
                            .variable_refresh()
                            .unwrap_or(self.st.vrr),
                    },
                    plan: None,
                }
            }
        };
        self.ask_vrr(decided.decision.variable_refresh());
        decided
    }

    /// Ask the Floor for variable refresh `on`, when that changes.
    pub(super) fn ask_vrr(&mut self, on: bool) {
        if on != self.st.vrr {
            self.st.vrr = on;
            self.sender.send(ToSession::Vrr(on));
        }
    }

    /// Plan composition after a scanout candidate fell through; the plan to
    /// submit the composed frame under, when the controller allows one.
    pub(super) fn select_composition(
        &mut self,
        now: Duration,
        covering: Option<Covering>,
    ) -> Option<OutputPlan> {
        let covering = covering.map(|mut facts| {
            facts.new_frame = false;
            facts
        });
        self.presenter_decision(now, true, true, covering, false)
            .plan
            .and_then(composed_plan)
    }
}
