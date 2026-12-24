// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! What the session host keeps between frames: the screen, its GPU, the
//! input, the damage history and the output controller, and how each of the
//! Floor's messages changes them.
//!
//! One owner per part: [`OutputState`] everything of the output (`output`; what
//! the screen says of a frame, `answers`; the one sequence by which a frame
//! reaches it, `submit`), [`SeatInput`] what the devices did (`input`), and
//! [`Diagnostics`] what is measured. `messages` takes in the Floor's messages for
//! them. The output and the input can each move to a thread of their own.

mod answers;
mod diagnostics;
mod input;
mod messages;
mod output;
mod submit;
#[cfg(test)]
mod tests;

#[cfg(test)]
use answers::ScreenEvent;
pub(super) use diagnostics::Diagnostics;
pub(super) use input::SeatInput;
pub(super) use output::OutputState;
pub(super) use submit::{Buffers, Outgoing};

use std::time::Duration;

use livspeil_ui_compositor::RefreshMode;
use livspeil_ui_core::{DamageTracker, FrameScheduler};
use livspeil_ui_layout::Size;

use super::settings;
use crate::nested::MouseMove;
use crate::nested::server::FloorSender;
use crate::seat::{SeatOptions, Vrr};
use livspeil_floor::session::PointerIn;

pub(super) fn refresh_mode(mode: Vrr) -> RefreshMode {
    match mode {
        Vrr::Off => RefreshMode::Off,
        Vrr::Fullscreen => RefreshMode::Fullscreen,
        Vrr::Auto => RefreshMode::Auto,
    }
}

/// Who shows the pointer with a frame drawn now: the cursor plane while the
/// host puts it there (`cursor`, [`SeatInput::cursor`]), else the frame.
pub(super) fn pointer_in(cursor: Option<Option<(i32, i32)>>) -> PointerIn {
    match cursor {
        Some(_) => PointerIn::Plane,
        None => PointerIn::Frame,
    }
}

/// What the loop keeps between frames: the parts, and what they share.
pub(super) struct State {
    pub(super) output: OutputState,
    pub(super) input: SeatInput,
    pub(super) diagnostics: Diagnostics,
    /// The Wayland server, for the apps' relative motion.
    pub(super) floor: FloorSender,
    /// The move being dispatched, for the window the pointer is over.
    pub(super) mouse: MouseMove,
    pub(super) scheduler: FrameScheduler,
    /// What each frame of the scene changed.
    pub(super) damage: DamageTracker,
    pub(super) seat: SeatOptions,
    /// The monitor of the screen connected, which the scale is for.
    pub(super) monitor: Option<settings::Monitor>,
    /// The screen's scale: physical pixels per logical one.
    pub(super) scale: f32,
    /// The Debug mode's switches this host implements (no scanout, show
    /// damage).
    pub(super) switches: crate::mode::Switches,
    /// Stable identifier shared by all records from this host run.
    pub(super) session_id: u64,
}

impl Drop for State {
    fn drop(&mut self) {
        self.diagnostics.input_latency.log(self.session_id);
        self.diagnostics.vblank.log(self.session_id);
        self.output.end();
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
        Self {
            output: OutputState::new(floor.clone(), session_id, refresh_mode(seat.vrr)),
            input: SeatInput::new(viewport),
            diagnostics: Diagnostics::default(),
            floor,
            mouse,
            scheduler: FrameScheduler::new(Duration::from_micros(16_667)),
            damage: DamageTracker::new(),
            seat,
            monitor: None,
            scale: 1.0,
            switches: crate::mode::Switches::default(),
            session_id,
        }
    }
}
