// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The desktop's keys (desk spec, section 8). `mod` is Option on macOS,
//! where Cmd belongs to the system, and Super elsewhere (D82).

use livspeil_desk::{Arrangement, Command, Direction, SurfaceId};
use livspeil_ui_core::{Keymap, Keystroke};

/// Fill the focused window, or restore it.
pub(crate) const FILL: &str = "desk.fill";
/// Close the focused window.
pub(crate) const CLOSE: &str = "desk.close";
/// Open a new window (a test client, until there is a launcher).
pub(crate) const LAUNCH: &str = "desk.launch";

/// The desktop modifier, as `keymap.toml` writes it.
const MOD: &str = if cfg!(target_os = "macos") {
    "alt"
} else {
    "super"
};

/// What a key does to the desktop, given the focused window (if any).
#[derive(Clone, Copy, Debug)]
pub(crate) enum Act {
    /// A command about no window in particular.
    Desktop(Command),
    /// A command about the focused window.
    Focused(fn(SurfaceId) -> Command),
}

/// Every desktop action: its name, its keys after `mod`, and what it does.
pub(crate) const ACTIONS: &[(&str, &str, Act)] = &[
    (FILL, "f", Act::Focused(Command::ToggleFill)),
    (CLOSE, "q", Act::Focused(Command::Close)),
    (
        "desk.focus.left",
        "left",
        Act::Desktop(Command::FocusToward(Direction::Left)),
    ),
    (
        "desk.focus.right",
        "right",
        Act::Desktop(Command::FocusToward(Direction::Right)),
    ),
    (
        "desk.focus.up",
        "up",
        Act::Desktop(Command::FocusToward(Direction::Up)),
    ),
    (
        "desk.focus.down",
        "down",
        Act::Desktop(Command::FocusToward(Direction::Down)),
    ),
    (
        "desk.move.left",
        "shift-left",
        Act::Focused(|surface| Command::Nudge {
            surface,
            direction: Direction::Left,
        }),
    ),
    (
        "desk.move.right",
        "shift-right",
        Act::Focused(|surface| Command::Nudge {
            surface,
            direction: Direction::Right,
        }),
    ),
    (
        "desk.move.up",
        "shift-up",
        Act::Focused(|surface| Command::Nudge {
            surface,
            direction: Direction::Up,
        }),
    ),
    (
        "desk.move.down",
        "shift-down",
        Act::Focused(|surface| Command::Nudge {
            surface,
            direction: Direction::Down,
        }),
    ),
    (
        "desk.cycle",
        "tab",
        Act::Desktop(Command::Cycle { back: false }),
    ),
    (
        "desk.cycle_back",
        "shift-tab",
        Act::Desktop(Command::Cycle { back: true }),
    ),
    (
        "desk.arrange.left",
        "ctrl-left",
        Act::Focused(|surface| Command::Arrange {
            surface,
            to: Arrangement::LeftHalf,
        }),
    ),
    (
        "desk.arrange.right",
        "ctrl-right",
        Act::Focused(|surface| Command::Arrange {
            surface,
            to: Arrangement::RightHalf,
        }),
    ),
    (
        "desk.arrange.top_left",
        "ctrl-u",
        Act::Focused(|surface| Command::Arrange {
            surface,
            to: Arrangement::TopLeft,
        }),
    ),
    (
        "desk.arrange.top_right",
        "ctrl-i",
        Act::Focused(|surface| Command::Arrange {
            surface,
            to: Arrangement::TopRight,
        }),
    ),
    (
        "desk.arrange.bottom_left",
        "ctrl-j",
        Act::Focused(|surface| Command::Arrange {
            surface,
            to: Arrangement::BottomLeft,
        }),
    ),
    (
        "desk.arrange.bottom_right",
        "ctrl-k",
        Act::Focused(|surface| Command::Arrange {
            surface,
            to: Arrangement::BottomRight,
        }),
    ),
    (
        "desk.arrange.centre",
        "ctrl-c",
        Act::Focused(|surface| Command::Arrange {
            surface,
            to: Arrangement::Centre,
        }),
    ),
];

/// The desktop's bindings.
pub(crate) fn keymap() -> Keymap {
    let mut km = Keymap::default();
    let launch = [(LAUNCH, "enter")];
    let bound = ACTIONS.iter().map(|&(a, k, _)| (a, k)).chain(launch);
    for (action, keys) in bound {
        if let Ok(k) = Keystroke::parse(&format!("{MOD}-{keys}")) {
            km.bind(k, action, None);
        }
    }
    km
}
