// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! What the session host keeps between frames: the screen, its GPU, the
//! input, the damage history, the presentation books and the output
//! controller, and how each of the Floor's messages changes them.
//!
//! One owner per file: this one holds the data and its startup and teardown;
//! `messages` takes in the Floor's messages; `output` keeps the presentation
//! books and drives the output controller, under the one rule that a
//! bookkeeping error never ends the session (D97); `submit` is the one
//! sequence by which a frame, composed or direct, reaches the output.

mod messages;
mod output;
mod submit;
#[cfg(test)]
mod tests;

#[cfg(test)]
use messages::ScreenEvent;
#[cfg(test)]
pub(super) use messages::screen_event_is_current;
pub(super) use submit::Outgoing;

use std::collections::VecDeque;
use std::time::Duration;

use livspeil_ui_compositor::{OutputController, RefreshMode};
use livspeil_ui_core::{App, DamageHistory, DamageTracker, FrameScheduler, PointerGrab};
use livspeil_ui_layout::Size;

use super::presentation_ledger::PresentationLedger;
use super::settings;
use super::stats::{InputLatency, VblankStats};
use crate::nested::MouseMove;
use crate::nested::server::{FloorSender, PresentationDiscardReason};
use crate::seat::{SeatOptions, Vrr};
use crate::session::SessionScreen;
use crate::session_gpu::SessionGpu;
use crate::session_input::SessionInput;
use livspeil_floor::session::{PointerIn, ToSession};

/// How many frames of damage are kept: more than buffers, so a buffer
/// left out for a frame or two is still drawn in part.
const DAMAGE_FRAMES: usize = 8;

pub(super) fn refresh_mode(mode: Vrr) -> RefreshMode {
    match mode {
        Vrr::Off => RefreshMode::Off,
        Vrr::Fullscreen => RefreshMode::Fullscreen,
        Vrr::Auto => RefreshMode::Auto,
    }
}

/// Who shows the pointer with a frame drawn now: the cursor plane while the
/// host puts it there (`cursor`, [`State::cursor`]), else the frame.
pub(super) fn pointer_in(cursor: Option<Option<(i32, i32)>>) -> PointerIn {
    match cursor {
        Some(_) => PointerIn::Plane,
        None => PointerIn::Frame,
    }
}

/// What the loop keeps between frames.
pub(super) struct State {
    /// The Wayland server, for the apps' relative motion.
    pub(super) floor: FloorSender,
    /// The move being dispatched, for the window the pointer is over.
    pub(super) mouse: MouseMove,
    pub(super) scheduler: FrameScheduler,
    pub(super) input: SessionInput,
    pub(super) gpu: Option<SessionGpu>,
    pub(super) screen: Option<SessionScreen>,
    pub(super) seat: SeatOptions,
    /// The monitor of the screen connected, which the scale is for.
    pub(super) monitor: Option<settings::Monitor>,
    /// The screen's scale: physical pixels per logical one.
    pub(super) scale: f32,
    /// The cursor plane shows the pointer: where it was last told to be.
    pub(super) cursor: Option<Option<(i32, i32)>>,
    /// What each frame changed, and the frames before.
    pub(super) damage: DamageTracker,
    pub(super) history: DamageHistory,
    /// The frame each screen buffer last got (`None`: none, or its
    /// contents are not known).
    pub(super) drawn_at: Vec<Option<u64>>,
    /// Frames drawn.
    pub(super) frames: u64,
    /// An app's buffer was last shown as it is (direct scanout).
    pub(super) direct: bool,
    /// An app's buffer did not reach the screen: Live composes until a frame
    /// is shown, whatever the app commits meanwhile.
    pub(super) compose_next: bool,
    /// Content identities attached to submitted output frames, awaiting the
    /// driver's `Shown` event. A report is emitted only for that exact frame.
    pub(super) pending_presentations: PresentationLedger,
    /// VRR was asked for.
    pub(super) vrr: bool,
    /// Sole timing, route, and variable-refresh policy owner.
    pub(super) presenter: OutputController,
    /// Input timestamps waiting for the first subsequent vblank.
    pub(super) pending_inputs: VecDeque<Duration>,
    /// Bounded input-to-present diagnostics.
    pub(super) input_latency: InputLatency,
    /// Output vblank sequence diagnostics.
    pub(super) vblank: VblankStats,
    /// Stable identifier shared by all records from this host run.
    pub(super) session_id: u64,
    /// The Debug mode's Timing tab, answered at the next frame drawn.
    pub(super) timing: crate::mode::HostReport,
    /// The Debug mode's switches this host implements (no scanout, show
    /// damage).
    pub(super) switches: crate::mode::Switches,
    /// The damage tint drawn last frame (Show damage), drawn over next.
    pub(super) tint: Vec<livspeil_ui_layout::Rect>,
    /// The Debug mode's timeline, and the missed vblanks counted by the
    /// last mark.
    pub(super) timeline: crate::mode::Timeline,
    pub(super) missed_marked: u64,
    /// Bookkeeping and presenter errors absorbed by [`State::degrade_presentations`].
    pub(super) degraded: u64,
    /// Discards the Floor did not take, which only a stopped Floor does.
    floor_refusals: u64,
}

impl Drop for State {
    fn drop(&mut self) {
        self.input_latency.log(self.session_id);
        if self.degraded > 0 {
            tracing::warn!(
                session_id = self.session_id,
                degraded = self.degraded,
                "presentation errors absorbed this session"
            );
        }
        let stats = self.presenter.stats();
        if stats.watchdog_expirations > 0
            || stats.ignored_events > 0
            || stats.refused > 0
            || stats.clamped > 0
        {
            tracing::warn!(
                session_id = self.session_id,
                watchdog_expirations = stats.watchdog_expirations,
                ignored_events = stats.ignored_events,
                refused = stats.refused,
                released = stats.released,
                clamped = stats.clamped,
                "output boundary counters"
            );
        }
        self.vblank.log(self.session_id);
        let terminal_time = self.pending_presentations.terminal_time();
        match self.pending_presentations.clear(terminal_time) {
            Ok(discarded) => {
                self.discard_presentations(discarded, PresentationDiscardReason::Teardown);
            }
            Err(error) => {
                tracing::warn!(%error, "could not clear presentation ledger during teardown")
            }
        }
        self.pending_presentations.log();
    }
}

impl State {
    /// The state of a session host starting: no GPU, screen or cursor
    /// yet, drawing at 60 Hz until a screen says its refresh.
    pub(in crate::session_host) fn new(
        floor: FloorSender,
        mouse: MouseMove,
        viewport: Size,
        seat: SeatOptions,
        session_id: u64,
    ) -> Self {
        let mut presenter = OutputController::standard();
        presenter.set_refresh_mode(refresh_mode(seat.vrr));
        Self {
            floor,
            mouse,
            scheduler: FrameScheduler::new(Duration::from_micros(16_667)),
            input: SessionInput::new(viewport),
            gpu: None,
            screen: None,
            seat,
            monitor: None,
            scale: 1.0,
            cursor: None,
            damage: DamageTracker::new(),
            history: DamageHistory::new(DAMAGE_FRAMES),
            drawn_at: Vec::new(),
            frames: 0,
            direct: false,
            compose_next: false,
            vrr: false,
            presenter,
            pending_inputs: VecDeque::new(),
            pending_presentations: PresentationLedger::new(session_id),
            input_latency: InputLatency::default(),
            vblank: VblankStats::default(),
            session_id,
            timing: crate::mode::HostReport::default(),
            switches: crate::mode::Switches::default(),
            tint: Vec::new(),
            timeline: crate::mode::Timeline::default(),
            missed_marked: 0,
            degraded: 0,
            floor_refusals: 0,
        }
    }

    /// Re-arm the hardware cursor after the Floor has reset the DRM plane
    /// during a VT/seat resume. The Floor deliberately hides its cursor
    /// until it receives a fresh position; returning `Some(None)` makes the
    /// next `move_cursor` call send the current logical pointer position.
    fn cursor_state_after_resume(hardware_pointer: bool) -> Option<Option<(i32, i32)>> {
        hardware_pointer.then_some(None)
    }

    /// Tell the Floor where the pointer is, when the cursor plane shows
    /// it and it moved (hidden while an app locks it).
    pub(in crate::session_host) fn move_cursor(
        &mut self,
        app: &App,
        sender: &livspeil_floor::session::SessionSender,
    ) {
        let Some(last) = self.cursor else {
            return;
        };
        #[allow(clippy::cast_possible_truncation)]
        let at = (app.pointer_grab() != PointerGrab::Locked).then(|| {
            let p = self.input.pointer();
            (
                (p.x * self.scale).round() as i32,
                (p.y * self.scale).round() as i32,
            )
        });
        if at != last {
            self.cursor = Some(at);
            sender.send(ToSession::CursorAt(at));
        }
    }
}
