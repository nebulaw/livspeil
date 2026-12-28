// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! What is in the dock: the apps that are kept, the others that are open, and
//! what a press on one does. No drawing.

use std::collections::BTreeSet;

use livspeil_desk::SurfaceId;
use livspeil_shell_messages::{State, Window};

use crate::apps::Apps;

/// What a thing in the row is, the same as long as it is there.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) enum Key {
    /// An installed app, by its desktop file id.
    App(String),
    /// An app that is open and has no desktop file: what its windows say.
    Unknown(String),
    /// A window whose app does not say what it is.
    Window(SurfaceId),
    /// Opens the search.
    Find,
    /// Expands the dock to the board, and back.
    Expand,
}

impl Key {
    /// The installed app it is.
    pub(crate) fn app(&self) -> Option<&str> {
        match self {
            Key::App(id) => Some(id),
            _ => None,
        }
    }
}

/// A window of an app in the dock.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Its {
    pub(crate) id: SurfaceId,
    pub(crate) title: String,
    pub(crate) minimized: bool,
    /// The number of its workspace, if that is not the shown one.
    pub(crate) elsewhere: Option<usize>,
    pub(crate) focused: bool,
    last_used: u64,
    attention: bool,
}

/// An app in the dock.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Cell {
    pub(crate) key: Key,
    pub(crate) name: String,
    /// In the order they were opened.
    pub(crate) windows: Vec<Its>,
    pub(crate) kept: bool,
    /// It was started, and has no new window yet.
    pub(crate) starting: bool,
}

/// What a press on an app does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Press {
    Start,
    Show(SurfaceId),
    /// Its one window has the keyboard already.
    Nothing,
}

impl Cell {
    /// It is started, or its window used last is shown; with that one in use
    /// already, the next one in the order they were opened.
    pub(crate) fn press(&self) -> Press {
        if let Some(at) = self.windows.iter().position(|w| w.focused) {
            let next = &self.windows[(at + 1) % self.windows.len()];
            return if next.focused {
                Press::Nothing
            } else {
                Press::Show(next.id)
            };
        }
        // One that is put away only if they all are.
        let last = (self.windows.iter()).max_by_key(|w| (!w.minimized, w.last_used));
        last.map_or(Press::Start, |w| Press::Show(w.id))
    }

    /// All that is seen of it in the row: a window's title is only in its
    /// menu.
    pub(crate) fn look(&self) -> impl PartialEq + use<> {
        (
            (self.key.clone(), self.name.clone(), self.starting),
            (self.windows.len(), self.is_in_use(), self.is_put_away()),
            self.wants_attention(),
        )
    }

    pub(crate) fn is_in_use(&self) -> bool {
        self.windows.iter().any(|w| w.focused)
    }

    pub(crate) fn is_put_away(&self) -> bool {
        !self.windows.is_empty() && self.windows.iter().all(|w| w.minimized)
    }

    pub(crate) fn wants_attention(&self) -> bool {
        self.windows.iter().any(|w| w.attention)
    }
}

/// What the dock shows of `state`: the installed apps of `kept`, then every
/// other app that is open or `starting`, in the order they were opened.
pub(crate) fn cells(
    state: &State,
    apps: &mut Apps,
    kept: &[String],
    starting: &BTreeSet<String>,
) -> Vec<Cell> {
    let mut cells: Vec<Cell> = Vec::new();
    for id in kept {
        if let Some(name) = apps.title_of(id) {
            cells.push(Cell {
                key: Key::App(id.clone()),
                name,
                windows: Vec::new(),
                kept: true,
                starting: starting.contains(id),
            });
        }
    }
    for window in &state.windows {
        let key = key_of(window, apps);
        let at = cells.iter().position(|c| c.key == key);
        let at = at.unwrap_or_else(|| {
            let name = if window.app.is_empty() && !window.title.is_empty() {
                window.title.clone()
            } else {
                apps.name_of(&window.app)
            };
            let starting = key.app().is_some_and(|id| starting.contains(id));
            cells.push(Cell {
                key,
                name,
                windows: Vec::new(),
                kept: false,
                starting,
            });
            cells.len() - 1
        });
        cells[at].windows.push(its(window, state));
    }
    for id in starting {
        let key = Key::App(id.clone());
        if !cells.iter().any(|c| c.key == key)
            && let Some(name) = apps.title_of(id)
        {
            cells.push(Cell {
                key,
                name,
                windows: Vec::new(),
                kept: false,
                starting: true,
            });
        }
    }
    cells
}

fn key_of(window: &Window, apps: &mut Apps) -> Key {
    if window.app.is_empty() {
        return Key::Window(window.id);
    }
    match apps.id_of(&window.app) {
        Some(id) => Key::App(id),
        None => Key::Unknown(window.app.clone()),
    }
}

fn its(window: &Window, state: &State) -> Its {
    let workspace = (state.workspaces.iter()).position(|w| w.id == window.workspace);
    Its {
        id: window.id,
        title: window.title.clone(),
        minimized: window.minimized,
        elsewhere: workspace
            .filter(|_| window.workspace != state.shown)
            .map(|at| at + 1),
        focused: state.focus == Some(window.id),
        last_used: window.last_used,
        attention: window.attention && state.focus != Some(window.id),
    }
}
