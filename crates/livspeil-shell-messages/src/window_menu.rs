// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! What can be done with a window from a menu: one list for the arrange
//! button of its frame, which the core draws, and the Window menu of the
//! menubar, which the shell does.

use livspeil_desk::{Arrangement, Layout};

use crate::message::{Ask, WindowAsk};
use crate::state::{State, Window, WindowPlace};

/// Something a menu offers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Action {
    /// What it is called.
    pub label: String,
    /// The desktop's key action that does the same, for its shortcut.
    pub key: Option<String>,
    /// What it asks.
    pub ask: Ask,
}

/// A row of a menu.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Entry {
    /// An action.
    Do(Action),
    /// A line between groups.
    Separator,
    /// More actions under a name.
    More(&'static str, Vec<Action>),
}

/// Where `window` can go: the arrange button's menu.
#[must_use]
pub fn arrange_entries(state: &State, window: &Window) -> Vec<Entry> {
    let act = |label: &str, key: &str, ask: WindowAsk| {
        Entry::Do(Action {
            label: label.to_owned(),
            key: Some(key.to_owned()),
            ask: Ask::Window(window.id, ask),
        })
    };
    let go = |label, key, to| act(label, key, WindowAsk::Arrange(to));
    let filled = window.place == WindowPlace::Filled;
    let mut entries = vec![
        act(
            if filled { "Restore" } else { "Fill" },
            "desk.fill",
            WindowAsk::Fill(!filled),
        ),
        Entry::Separator,
        go("Left half", "desk.arrange.left", Arrangement::LeftHalf),
        go("Right half", "desk.arrange.right", Arrangement::RightHalf),
        Entry::Separator,
        go("Top left", "desk.arrange.top_left", Arrangement::TopLeft),
        go("Top right", "desk.arrange.top_right", Arrangement::TopRight),
        go(
            "Bottom left",
            "desk.arrange.bottom_left",
            Arrangement::BottomLeft,
        ),
        go(
            "Bottom right",
            "desk.arrange.bottom_right",
            Arrangement::BottomRight,
        ),
        Entry::Separator,
        go("Centre", "desk.arrange.centre", Arrangement::Centre),
    ];
    let tiled = window.place == WindowPlace::Tiled;
    let mut spaces = state.workspaces.iter();
    let tiling = spaces.any(|w| w.id == state.shown && w.layout == Layout::Dwindle);
    if tiled || tiling {
        entries.push(Entry::Separator);
        entries.push(act(
            if tiled { "Float" } else { "Tile" },
            "desk.float",
            WindowAsk::Float(tiled),
        ));
    }
    let others: Vec<Action> = (state.workspaces.iter().enumerate())
        .filter(|(_, w)| w.id != state.shown)
        .map(|(index, w)| Action {
            label: format!("Workspace {}", index + 1),
            key: Some(format!("desk.to_workspace.{}", index + 1)),
            ask: Ask::Window(window.id, WindowAsk::SendTo(w.id)),
        })
        .collect();
    if !others.is_empty() {
        entries.push(Entry::Separator);
        entries.push(Entry::More("Move to workspace", others));
    }
    entries
}

/// The Window menu: where it can go, but for a fullscreen window, which
/// first has to leave the whole screen; then fullscreen and close.
#[must_use]
pub fn window_entries(state: &State, window: &Window) -> Vec<Entry> {
    let fullscreen = window.place == WindowPlace::Fullscreen;
    let mut entries = if fullscreen {
        Vec::new()
    } else {
        let mut entries = arrange_entries(state, window);
        entries.push(Entry::Separator);
        entries
    };
    let act = |label: &str, key: &str, ask| {
        Entry::Do(Action {
            label: label.to_owned(),
            key: Some(key.to_owned()),
            ask: Ask::Window(window.id, ask),
        })
    };
    entries.push(act("Minimise", "desk.minimize", WindowAsk::Minimize));
    entries.push(act(
        if fullscreen {
            "Leave fullscreen"
        } else {
            "Fullscreen"
        },
        "desk.fullscreen",
        WindowAsk::Fullscreen(!fullscreen),
    ));
    entries.push(Entry::Separator);
    entries.push(act("Close window", "desk.close", WindowAsk::Close));
    entries
}
