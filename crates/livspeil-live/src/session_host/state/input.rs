// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The seat's input: its devices, the pointer on the cursor plane, and the input
//! no frame has answered yet.

use std::collections::VecDeque;
use std::time::Duration;

use livspeil_floor::session::{SessionSender, ToSession};
use livspeil_ui_core::PointerGrab;
use livspeil_ui_layout::Size;

use super::super::stats::MAX_PENDING_INPUTS;
use crate::session_input::SessionInput;

/// What the seat's devices did, until a frame shows it.
pub(in crate::session_host) struct SeatInput {
    /// The devices: held keys and buttons, the pointer's place, key repeat.
    pub(in crate::session_host) devices: SessionInput,
    /// The cursor plane shows the pointer: where it was last told to be.
    pub(in crate::session_host) cursor: Option<Option<(i32, i32)>>,
    /// When the input was heard that waits for the first vblank after it.
    pub(super) waiting: VecDeque<Duration>,
}

impl SeatInput {
    pub(super) fn new(viewport: Size) -> Self {
        Self {
            devices: SessionInput::new(viewport),
            cursor: None,
            waiting: VecDeque::new(),
        }
    }

    /// Input was heard at `at`.
    pub(super) fn heard_at(&mut self, at: Duration) {
        if self.waiting.len() == MAX_PENDING_INPUTS {
            self.waiting.pop_front();
        }
        self.waiting.push_back(at);
    }

    /// Re-arm the hardware cursor after the Floor has reset the DRM plane
    /// during a VT/seat resume. The Floor deliberately hides its cursor
    /// until it receives a fresh position; returning `Some(None)` makes the
    /// next `move_cursor` call send the current logical pointer position.
    pub(super) fn cursor_after_resume(hardware_pointer: bool) -> Option<Option<(i32, i32)>> {
        hardware_pointer.then_some(None)
    }

    /// Tell the Floor where the pointer is on a screen of `scale`, when the
    /// cursor plane shows it and it moved (hidden while an app locks it).
    pub(in crate::session_host) fn move_cursor(
        &mut self,
        grab: PointerGrab,
        scale: f32,
        sender: &SessionSender,
    ) {
        let Some(last) = self.cursor else {
            return;
        };
        #[allow(clippy::cast_possible_truncation)]
        let at = (grab != PointerGrab::Locked).then(|| {
            let p = self.devices.pointer();
            ((p.x * scale).round() as i32, (p.y * scale).round() as i32)
        });
        if at != last {
            self.cursor = Some(at);
            sender.send(ToSession::CursorAt(at));
        }
    }
}
