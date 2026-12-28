// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The desktop as the shell knows it.

use livspeil_desk::{Layout, MenuPlace, Rect, SurfaceId, WorkspaceId};
use serde::{Deserialize, Serialize};

use crate::message::Change;

/// The desktop as the shell knows it. Both ends hold one: the core's is what
/// the shell was told, so that nothing is told twice.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct State {
    /// The screen, and what is left of it for windows.
    pub screen: Screen,
    /// The workspaces, in order.
    pub workspaces: Vec<Workspace>,
    /// The workspace that is shown.
    pub shown: WorkspaceId,
    /// Every window, in the order they were told.
    pub windows: Vec<Window>,
    /// The window with the keyboard.
    pub focus: Option<SurfaceId>,
    /// The launcher is open. The core says so, because the desktop's keys
    /// open and close it; the shell shows it, and asks for it to be closed
    /// ([`Ask::ShowLauncher`](crate::Ask::ShowLauncher)).
    pub launcher: bool,
    /// The core can start apps ([`Ask::Start`](crate::Ask::Start)). A desktop
    /// with sample clients only cannot.
    pub starts_apps: bool,
}

/// An edge of the screen where the shell has room of its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Edge {
    /// The menubar's.
    Top,
    /// The dock's.
    Bottom,
}

/// The screen, in its logical coordinates.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Screen {
    /// All of it.
    pub output: Rect,
    /// What is left for windows.
    pub area: Rect,
    /// The window that covers all of it now, if one does.
    pub fullscreen: Option<SurfaceId>,
    /// The edge the pointer went to over that window, while it is still in the
    /// room kept there: what lives there may come out.
    pub revealed: Option<Edge>,
}

/// A workspace.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Workspace {
    /// Its handle, the same wherever it moves in the order.
    pub id: WorkspaceId,
    /// How it places its windows.
    pub layout: Layout,
}

/// A window. Not where it is: that changes with each step of a drag, and
/// nothing in the shell shows it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Window {
    /// Its handle.
    pub id: SurfaceId,
    /// The application id its app gave it ("org.mozilla.firefox"), or empty.
    pub app: String,
    /// Its title.
    pub title: String,
    /// The workspace it is on.
    pub workspace: WorkspaceId,
    /// How it is placed.
    pub place: WindowPlace,
    /// It is put away: on its workspace, and not shown.
    pub minimized: bool,
    /// Of two windows the one with the larger number had the keyboard last.
    pub last_used: u64,
    /// Its app asked for attention since it last had the focus.
    pub attention: bool,
    /// Where its app's menus are to be looked for, if that is known.
    pub menu: Option<MenuPlace>,
}

/// How a window is placed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum WindowPlace {
    /// Where it was put, at its own size.
    Floating,
    /// A tile of its workspace.
    Tiled,
    /// Filling its workspace.
    Filled,
    /// Covering the screen.
    Fullscreen,
}

impl State {
    /// The window `id`.
    #[must_use]
    pub fn window(&self, id: SurfaceId) -> Option<&Window> {
        self.windows.iter().find(|w| w.id == id)
    }

    /// The window with the keyboard.
    #[must_use]
    pub fn focused(&self) -> Option<&Window> {
        self.focus.and_then(|id| self.window(id))
    }

    /// Take `change` over; whether it says anything new.
    pub(crate) fn apply(&mut self, change: &Change) -> bool {
        match change {
            Change::Window(now) => match self.windows.iter_mut().find(|w| w.id == now.id) {
                Some(was) => replace(was, now),
                None => {
                    self.windows.push(now.clone());
                    true
                }
            },
            Change::Closed(id) => {
                let before = self.windows.len();
                self.windows.retain(|w| w.id != *id);
                self.windows.len() != before
            }
            Change::Workspaces { all, shown } => {
                // Both, whatever the first says.
                replace(&mut self.workspaces, all) | replace(&mut self.shown, shown)
            }
            Change::Focus(now) => replace(&mut self.focus, now),
            Change::Screen(now) => replace(&mut self.screen, now),
            Change::Launcher(now) => replace(&mut self.launcher, now),
            Change::StartsApps(now) => replace(&mut self.starts_apps, now),
        }
    }
}

/// Put `now` in the place of `was`; whether it is another value.
fn replace<T: Clone + PartialEq>(was: &mut T, now: &T) -> bool {
    let new = was != now;
    if new {
        was.clone_from(now);
    }
    new
}
