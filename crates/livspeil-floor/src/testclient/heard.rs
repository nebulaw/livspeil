// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The input the fixture client was sent, in the order it came.

use super::*;

/// One event of the pointer, the keyboard or a drag. `at` is the place in
/// the surface that is in force with it, and `menu` says the surface is the
/// fixture's menu and not its window.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Heard {
    Enter {
        menu: bool,
        at: (f64, f64),
    },
    Leave,
    Motion((f64, f64)),
    Button {
        button: u32,
        pressed: bool,
        at: (f64, f64),
    },
    /// A vertical turn.
    Wheel(f64),
    DragEnter {
        menu: bool,
        at: (f64, f64),
    },
    DragMotion((f64, f64)),
    DragLeave,
    DragDropped,
    /// The client's own drag was not taken.
    DragCancelled,
    KeyboardEnter {
        menu: bool,
    },
    KeyboardLeave,
    /// A key, pressed or let go.
    Key(u32),
}

impl Heard {
    /// `heard` without the motions, of the pointer or a drag, to the place
    /// it was already at.
    pub fn without_repeats(heard: &[Heard]) -> Vec<Heard> {
        let (mut pointer, mut drag) = (None, None);
        let mut kept = heard.to_vec();
        kept.retain(|event| match *event {
            Heard::Enter { at, .. } => {
                pointer = Some(at);
                true
            }
            Heard::Motion(at) => pointer.replace(at) != Some(at),
            Heard::DragEnter { at, .. } => {
                drag = Some(at);
                true
            }
            Heard::DragMotion(at) => drag.replace(at) != Some(at),
            _ => true,
        });
        kept
    }
}

impl TestClient {
    /// Whether `surface` is the fixture's menu.
    pub(super) fn is_menu(&self, surface: &wl_surface::WlSurface) -> bool {
        self.popup
            .as_ref()
            .is_some_and(|popup| popup.wl_surface() == surface)
    }
}
