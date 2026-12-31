// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The desktop's keys (desk spec, section 8). `mod` is Alt (Option on a Mac
//! keyboard) in the app on every system (D82): the desktop the app runs
//! inside keeps Cmd on macOS and Super on Linux (Hyprland, GNOME, KDE take
//! Super for themselves). Super is for the Floor, which owns the session.

use livspeil_desk::{Arrangement, Command, Desktop, Direction, SurfaceId};
use livspeil_ui_core::{Keymap, Keystroke};

use crate::HostMode;

/// Fill the focused window, or restore it.
pub(crate) const FILL: &str = "desk.fill";
/// Close the focused window.
pub(crate) const CLOSE: &str = "desk.close";
/// Float the focused window, or tile it.
pub(crate) const FLOAT: &str = "desk.float";
/// Make the focused window fullscreen, or end its fullscreen.
pub(crate) const FULLSCREEN: &str = "desk.fullscreen";
/// Open a new window (a test client).
pub(crate) const LAUNCH: &str = "desk.launch";
/// Open the app launcher, or close it.
pub(crate) const LAUNCHER: &str = "desk.launcher";
/// Leave the session, back to the console (only on the seat).
pub(crate) const QUIT: &str = "desk.quit";
/// Enter the Debug mode, or leave it (A27).
pub(crate) const DEBUG: &str = "mode.debug";
/// In the Debug mode, fit the desktop's frame to the canvas (A29).
pub(crate) const DEBUG_FIT: &str = "mode.debug.fit";
/// In the Debug mode, zoom the canvas in a step.
pub(crate) const DEBUG_ZOOM_IN: &str = "mode.debug.zoom_in";
/// In the Debug mode, zoom the canvas out a step.
pub(crate) const DEBUG_ZOOM_OUT: &str = "mode.debug.zoom_out";

/// The desktop modifier, as `keymap.toml` writes it: `alt` (Option on a
/// Mac keyboard), on every system the app runs on.
pub const MOD: &str = "alt";

/// What a key does to the desktop.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Act {
    /// A command about no window in particular.
    Desktop(Command),
    /// A command about the focused window.
    Focused(fn(SurfaceId) -> Command),
    /// Move the focused window a step, or trade tiles that way.
    Nudge(Direction),
    /// Put the focused window at an arrangement's place.
    Arrange(Arrangement),
    /// Send the focused window to the workspace at this position.
    ToWorkspace(usize),
    /// Give the shown workspace its next layout.
    NextLayout,
    /// Move an edge of the focused window by this many pixels, outwards.
    Resize(Direction, f32),
}

impl Act {
    /// The command this is on `desktop` now, if there is one.
    pub(crate) fn command(self, desktop: &Desktop) -> Option<Command> {
        let focus = desktop.focus();
        match self {
            Act::Desktop(cmd) => Some(cmd),
            Act::Focused(make) => focus.map(make),
            Act::Nudge(direction) => focus.map(|surface| Command::Nudge { surface, direction }),
            Act::Arrange(to) => focus.map(|surface| Command::Arrange { surface, to }),
            Act::ToWorkspace(index) => focus.map(|surface| Command::ToWorkspace { surface, index }),
            Act::NextLayout => {
                let shown = desktop.workspaces().get(desktop.shown_workspace())?;
                Some(Command::SetLayout(shown.layout().next()))
            }
            Act::Resize(side, by) => focus.map(|surface| Command::Resize { surface, side, by }),
        }
    }

    /// The way the focused window would go: where a refusal bumps it.
    pub(crate) fn direction(self) -> Option<Direction> {
        match self {
            Act::Nudge(d) | Act::Desktop(Command::FocusToward(d)) => Some(d),
            Act::Resize(side, by) if by < 0.0 => Some(match side {
                Left => Right,
                Right => Left,
                Up => Down,
                Down => Up,
            }),
            Act::Resize(side, _) => Some(side),
            _ => None,
        }
    }

    /// Whether the act is about moving the focused window, so one that
    /// leaves it where it was was refused in effect (a tile with no
    /// neighbour that way, an edge at its limit).
    pub(crate) fn moves_focused(self) -> bool {
        matches!(self, Act::Nudge(_) | Act::Resize(..))
    }
}

/// How far one press of a resize key moves an edge.
pub(crate) const RESIZE_STEP: f32 = 64.0;

use Act::{Arrange, Desktop as D, Nudge, ToWorkspace};
use Arrangement as A;
use Direction::{Down, Left, Right, Up};

/// Every desktop action: its name, its keys after `mod`, its words (as
/// Settings lists it), and what it does.
pub(crate) const ACTIONS: &[(&str, &str, &str, Act)] = &[
    (
        FILL,
        "f",
        "Fill or restore",
        Act::Focused(Command::ToggleFill),
    ),
    (
        FULLSCREEN,
        "shift-f",
        "Fullscreen or back",
        Act::Focused(Command::ToggleFullscreen),
    ),
    (
        "desk.minimize",
        "m",
        "Minimise",
        Act::Focused(Command::Minimize),
    ),
    (CLOSE, "q", "Close", Act::Focused(Command::Close)),
    (
        FLOAT,
        "v",
        "Float or tile",
        Act::Focused(Command::ToggleFloat),
    ),
    ("desk.layout.next", "l", "Next layout", Act::NextLayout),
    (
        "desk.focus.left",
        "left",
        "Focus the window to the left",
        D(Command::FocusToward(Left)),
    ),
    (
        "desk.focus.right",
        "right",
        "Focus the window to the right",
        D(Command::FocusToward(Right)),
    ),
    (
        "desk.focus.up",
        "up",
        "Focus the window above",
        D(Command::FocusToward(Up)),
    ),
    (
        "desk.focus.down",
        "down",
        "Focus the window below",
        D(Command::FocusToward(Down)),
    ),
    (
        "desk.move.left",
        "shift-left",
        "Move the window left",
        Nudge(Left),
    ),
    (
        "desk.move.right",
        "shift-right",
        "Move the window right",
        Nudge(Right),
    ),
    ("desk.move.up", "shift-up", "Move the window up", Nudge(Up)),
    (
        "desk.move.down",
        "shift-down",
        "Move the window down",
        Nudge(Down),
    ),
    (
        "desk.cycle",
        "tab",
        "Next window",
        D(Command::Cycle { back: false }),
    ),
    (
        "desk.cycle_back",
        "shift-tab",
        "Previous window",
        D(Command::Cycle { back: true }),
    ),
    (
        "desk.arrange.left",
        "ctrl-left",
        "Left half",
        Arrange(A::LeftHalf),
    ),
    (
        "desk.arrange.right",
        "ctrl-right",
        "Right half",
        Arrange(A::RightHalf),
    ),
    (
        "desk.arrange.top_left",
        "ctrl-u",
        "Top left",
        Arrange(A::TopLeft),
    ),
    (
        "desk.arrange.top_right",
        "ctrl-i",
        "Top right",
        Arrange(A::TopRight),
    ),
    (
        "desk.arrange.bottom_left",
        "ctrl-j",
        "Bottom left",
        Arrange(A::BottomLeft),
    ),
    (
        "desk.arrange.bottom_right",
        "ctrl-k",
        "Bottom right",
        Arrange(A::BottomRight),
    ),
    (
        "desk.arrange.centre",
        "ctrl-c",
        "Centre",
        Arrange(A::Centre),
    ),
    (
        "desk.resize.wider",
        "ctrl-shift-right",
        "Wider",
        Act::Resize(Right, RESIZE_STEP),
    ),
    (
        "desk.resize.narrower",
        "ctrl-shift-left",
        "Narrower",
        Act::Resize(Right, -RESIZE_STEP),
    ),
    (
        "desk.resize.taller",
        "ctrl-shift-down",
        "Taller",
        Act::Resize(Down, RESIZE_STEP),
    ),
    (
        "desk.resize.shorter",
        "ctrl-shift-up",
        "Shorter",
        Act::Resize(Down, -RESIZE_STEP),
    ),
    (
        "desk.workspace.add",
        "n",
        "Add a workspace",
        D(Command::AddWorkspace),
    ),
    (
        "desk.workspace.remove",
        "shift-n",
        "Remove the workspace",
        D(Command::RemoveWorkspace),
    ),
    (
        "desk.workspace.next",
        "]",
        "Next workspace",
        D(Command::StepWorkspace { back: false }),
    ),
    (
        "desk.workspace.prev",
        "[",
        "Previous workspace",
        D(Command::StepWorkspace { back: true }),
    ),
    (
        "desk.workspace.1",
        "1",
        "Show workspace 1",
        D(Command::ShowWorkspace(0)),
    ),
    (
        "desk.workspace.2",
        "2",
        "Show workspace 2",
        D(Command::ShowWorkspace(1)),
    ),
    (
        "desk.workspace.3",
        "3",
        "Show workspace 3",
        D(Command::ShowWorkspace(2)),
    ),
    (
        "desk.workspace.4",
        "4",
        "Show workspace 4",
        D(Command::ShowWorkspace(3)),
    ),
    (
        "desk.workspace.5",
        "5",
        "Show workspace 5",
        D(Command::ShowWorkspace(4)),
    ),
    (
        "desk.workspace.6",
        "6",
        "Show workspace 6",
        D(Command::ShowWorkspace(5)),
    ),
    (
        "desk.workspace.7",
        "7",
        "Show workspace 7",
        D(Command::ShowWorkspace(6)),
    ),
    (
        "desk.workspace.8",
        "8",
        "Show workspace 8",
        D(Command::ShowWorkspace(7)),
    ),
    (
        "desk.workspace.9",
        "9",
        "Show workspace 9",
        D(Command::ShowWorkspace(8)),
    ),
    (
        "desk.to_workspace.1",
        "shift-1",
        "Send to workspace 1",
        ToWorkspace(0),
    ),
    (
        "desk.to_workspace.2",
        "shift-2",
        "Send to workspace 2",
        ToWorkspace(1),
    ),
    (
        "desk.to_workspace.3",
        "shift-3",
        "Send to workspace 3",
        ToWorkspace(2),
    ),
    (
        "desk.to_workspace.4",
        "shift-4",
        "Send to workspace 4",
        ToWorkspace(3),
    ),
    (
        "desk.to_workspace.5",
        "shift-5",
        "Send to workspace 5",
        ToWorkspace(4),
    ),
    (
        "desk.to_workspace.6",
        "shift-6",
        "Send to workspace 6",
        ToWorkspace(5),
    ),
    (
        "desk.to_workspace.7",
        "shift-7",
        "Send to workspace 7",
        ToWorkspace(6),
    ),
    (
        "desk.to_workspace.8",
        "shift-8",
        "Send to workspace 8",
        ToWorkspace(7),
    ),
    (
        "desk.to_workspace.9",
        "shift-9",
        "Send to workspace 9",
        ToWorkspace(8),
    ),
];

/// Whether holding the keys of `action` repeats it: moving the focus or a
/// window, stepping through workspaces and resizing do; everything else
/// (fill, close, float, layout, adding a workspace, opening a window...)
/// happens once per press.
pub(crate) fn repeats(action: &str) -> bool {
    ["desk.focus.", "desk.move.", "desk.resize."]
        .iter()
        .any(|p| action.starts_with(p))
        || matches!(
            action,
            "desk.workspace.next" | "desk.workspace.prev" | DEBUG_ZOOM_IN | DEBUG_ZOOM_OUT
        )
}

/// The actions Live does itself: their names, keys after `mod`, and words.
const LIVE_ACTIONS: &[(&str, &str, &str)] = &[
    (LAUNCH, "enter", "Open a blank window"),
    (LAUNCHER, "space", "Open or close the launcher"),
    (QUIT, "shift-q", "Leave the session"),
    (DEBUG, "shift-d", "Enter or leave the Debug mode"),
    (DEBUG_FIT, "0", "Fit the desktop to the canvas"),
    (DEBUG_ZOOM_IN, "=", "Zoom the canvas in"),
    (DEBUG_ZOOM_OUT, "-", "Zoom the canvas out"),
];

/// Every action the desktop binds, the launch and launcher keys included.
pub(crate) fn actions() -> impl Iterator<Item = &'static str> {
    named().map(|(action, _, _)| action)
}

/// Every action the desktop binds: its name, its keys after `mod`, its
/// words.
fn named() -> impl Iterator<Item = (&'static str, &'static str, &'static str)> {
    let desktop = ACTIONS.iter().map(|&(a, k, w, _)| (a, k, w));
    desktop.chain(LIVE_ACTIONS.iter().copied())
}

/// The words of the action `action`, as Settings lists it.
pub(crate) fn words(action: &str) -> Option<&'static str> {
    named().find(|(a, _, _)| *a == action).map(|(_, _, w)| w)
}

/// The desktop action `key` is bound to, if any.
pub(crate) fn live_action(
    app: &livspeil_ui_core::App,
    key: &livspeil_ui_core::KeyEvent,
) -> Option<&'static str> {
    let action = app.keymap().action_for(&key.keystroke(), &[])?;
    actions().find(|a| *a == &*action)
}

/// Whether `action` is the Debug mode's own: it keeps working while the
/// mode locks input or Live's keys, so the mode can always be left.
pub(crate) fn is_debug_action(action: &str) -> bool {
    action == DEBUG || action.starts_with("mode.debug.")
}

/// Whether `action` is one of the Debug mode's tools: no key of the desktop's
/// while the mode is not shown.
pub(crate) fn is_debug_tool(action: &str) -> bool {
    is_debug_action(action) && action != DEBUG
}

/// The desktop's bindings in `mode`: on its modifier, a sample window
/// where it has them, a way out on the seat.
pub(crate) fn host_keymap(mode: HostMode) -> Keymap {
    keymap(
        mode.modifier(),
        mode.has_sample(),
        matches!(mode, HostMode::Session),
    )
}

/// The desktop's bindings, on `modifier` (Alt in a window, Super on the
/// real seat, D82); mod+Enter opens a sample window only when `sample`,
/// mod+Shift+Q leaves the session only `on_seat`.
pub(crate) fn keymap(modifier: &str, sample: bool, on_seat: bool) -> Keymap {
    let mut km = Keymap::default();
    for (action, keys, _) in named() {
        if (action == LAUNCH && !sample) || (action == QUIT && !on_seat) {
            continue;
        }
        if let Ok(k) = Keystroke::parse(&format!("{modifier}-{keys}")) {
            km.bind(k, action, None);
        }
    }
    km
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_seat_uses_super_has_the_launcher_and_a_way_out_but_no_samples() {
        let key = |km: &Keymap, k: &str| km.action_for(&Keystroke::parse(k).unwrap(), &[]);
        let session = keymap("super", false, true);
        assert_eq!(key(&session, "super-f").as_deref(), Some(FILL));
        assert_eq!(key(&session, "super-space").as_deref(), Some(LAUNCHER));
        assert!(key(&session, "super-enter").is_none(), "no sample windows");
        assert_eq!(key(&session, "super-shift-q").as_deref(), Some(QUIT));
        let nested = keymap("alt", true, false);
        assert!(
            key(&nested, "alt-shift-q").is_none(),
            "a window closes as windows do"
        );
        assert_eq!(key(&nested, "alt-space").as_deref(), Some(LAUNCHER));
        assert_eq!(key(&nested, "alt-enter").as_deref(), Some(LAUNCH));
    }
}
