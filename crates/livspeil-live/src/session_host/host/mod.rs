// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The host loop's owner: the desktop, its renderer, the nested Floor and the
//! seat session's state, between wake-ups.
//!
//! One responsibility per file: this one holds the data and the sleep and
//! pump steps; `presenter` asks the output controller what to do and tells
//! the Floor about variable refresh; `messages` takes in the Floor's
//! messages; `draw` runs one due frame; `scanout` hands an app's buffer to
//! the screen as it is; `damage` composes the damaged part of the scene
//! into a free buffer. Both put their frame on the output through the one
//! sequence of `OutputState::submit_frame`.

mod damage;
mod draw;
mod messages;
mod presenter;
mod scanout;

use std::sync::mpsc;
use std::time::{Duration, Instant};

use livspeil_ui_compositor::PresentDecision;
use livspeil_ui_core::{App, EntityId, Model};
use livspeil_ui_host_winit::{SceneRenderer, SurfaceSource};

use super::end::{GpuFailure, SessionEnd};
use super::gpu_poller::{CompletionHold, GpuPoller};
use super::retained_frame::RetainedFrame;
use super::settings;
use super::state::State;
use crate::Live;
use crate::session_environment::SessionEnvironment;

/// How long the host sleeps at most when nothing needs drawing.
const IDLE: Duration = Duration::from_millis(500);

/// Whether the session host goes on after the apps were pumped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::session_host) enum Pumped {
    Go,
    Quit,
}

/// The session host's loop: the desktop, its renderer, the nested Floor
/// and the seat session's state, between wake-ups.
pub(in crate::session_host) struct Host<R> {
    pub(super) app: App,
    /// The last UI-produced frame. External surface commits may reuse its
    /// scene, but only while the UI has no invalidation of its own.
    pub(super) retained_frame: RetainedFrame,
    pub(super) renderer: R,
    pub(super) st: State,
    pub(super) pictures: crate::nested::Pictures,
    pub(super) nested: crate::nested::Nested,
    pub(super) gpu_poller: Option<GpuPoller>,
    /// A probe's busy GPU: when the poller holds completions back.
    pub(super) completion_hold: Option<(Instant, CompletionHold)>,
    /// The activation environment, published once the first usable
    /// screen crossed the Floor boundary (see [`super::run`]).
    pub(super) session_environment: Option<SessionEnvironment>,
    /// Whether this session publishes it at all: the seat's does, a
    /// headless screen's never (nothing leaves the process).
    pub(super) publish_environment: bool,
    pub(super) socket: String,
    pub(super) sender: livspeil_floor::session::SessionSender,
    pub(super) wake: mpsc::Sender<()>,
    pub(super) start: Instant,
    pub(super) live: Model<Live>,
    pub(super) pointer_view: Option<EntityId>,
    /// The settings files, applied as they are saved (D100).
    pub(super) settings: settings::Watch,
}

impl<R: SceneRenderer> Host<R> {
    /// How long the loop may sleep: not at all when a frame may be drawn,
    /// else until the held key's next repeat, the interface's next timer, the
    /// presenter's retry or the pictures' next ask for a refused window (at
    /// most [`IDLE`]).
    pub(in crate::session_host) fn wait(&mut self) -> Duration {
        let buffer_free = self
            .st
            .output
            .screen
            .as_ref()
            .is_some_and(|s| s.free_buffer().is_some());
        let needs = self.st.scheduler.should_draw(&self.app);
        let now = self.start.elapsed();
        let covering = self.st.output.presenter.covering();
        let decision = self.presenter_decision(now, needs, buffer_free, covering, false);
        if decision.route().is_some() {
            return Duration::ZERO;
        }
        let repeat = self
            .st
            .input
            .devices
            .next_repeat()
            .map_or(IDLE, |at| at.saturating_sub(now).min(IDLE));
        let retry = match decision {
            PresentDecision::Wait { retry_at, .. } => retry_at.map(|at| at.saturating_sub(now)),
            PresentDecision::Compose { .. } | PresentDecision::Scanout { .. } => None,
        };
        // A window whose picture the GPU refused is asked for again by the
        // pictures' upkeep (`pump`), on time even when nothing draws (D109).
        let pictures = self
            .pictures
            .next_retry()
            .map(|at| at.saturating_duration_since(Instant::now()));
        let timer = (self.app.next_timer()).map(|at| at.saturating_duration_since(Instant::now()));
        [retry, pictures, timer]
            .into_iter()
            .flatten()
            .fold(repeat, Duration::min)
    }

    /// Why the GPU can no longer be used, once it cannot.
    pub(in crate::session_host) fn gpu_failure(&self) -> Option<GpuFailure> {
        self.gpu_poller.as_ref().and_then(GpuPoller::failure)
    }

    /// Key repeats, the pointer, the apps' messages and the pictures'
    /// upkeep; whether the desktop asked to quit.
    pub(in crate::session_host) fn pump(&mut self) -> Result<Pumped, SessionEnd> {
        for event in self.st.input.devices.repeats(self.start.elapsed()) {
            self.app.dispatch(event);
        }
        self.app.run_timers(Instant::now());
        self.st
            .input
            .move_cursor(self.app.pointer_grab(), self.st.scale, &self.sender);
        self.nested.pump(&mut self.app);
        if let Some(session_environment) = &mut self.session_environment {
            session_environment.set_xwayland_display(self.nested.xdisplay().get());
        }
        self.pictures.maintain();
        if self.live.read(&self.app).quit_requested() || crate::stop::asked() {
            return Ok(Pumped::Quit);
        }
        if self.nested.is_stopped() {
            return Err(SessionEnd::Floor);
        }
        Ok(Pumped::Go)
    }
}
