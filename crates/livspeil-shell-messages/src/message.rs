// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The messages.

use std::fmt;

use livspeil_desk::{Arrangement, Layout, Refused, SurfaceId, WorkspaceId};
use serde::{Deserialize, Serialize};

use crate::state::{Edge, Screen, State, Window, Workspace};

/// What the core tells the shell, in this order.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Told {
    /// Everything, at the start and after a gap. The change after it has the
    /// next number.
    Snapshot {
        /// The number of the last change in it.
        serial: u64,
        /// The desktop.
        state: State,
    },
    /// What is new, all of it at once.
    Changed {
        /// One more than the message before.
        serial: u64,
        /// The changes.
        changes: Vec<Change>,
    },
    /// The answer to an [`Ask`], after the changes it caused.
    Answer {
        /// Which one.
        ask: AskId,
        /// Whether it was done.
        result: Result<(), Refusal>,
    },
}

/// Something that is different now, as a whole.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Change {
    /// A window opened, or is now like this.
    Window(Window),
    /// A window is gone.
    Closed(SurfaceId),
    /// The workspaces.
    Workspaces {
        /// All of them, in order.
        all: Vec<Workspace>,
        /// The one that is shown.
        shown: WorkspaceId,
    },
    /// The window with the keyboard.
    Focus(Option<SurfaceId>),
    /// The screen.
    Screen(Screen),
    /// Whether the launcher is open.
    Launcher(bool),
    /// Whether apps can be started.
    StartsApps(bool),
}

/// Names one [`Ask`] in its answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct AskId(pub(crate) u64);

/// What the shell may ask. It says what is wanted, never "the other way
/// round", which would do the opposite when the shell's copy is a moment old;
/// and it names windows and workspaces by handle, never by position.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Ask {
    /// About one window.
    Window(SurfaceId, WindowAsk),
    /// Show a workspace.
    ShowWorkspace(WorkspaceId),
    /// Add a workspace after the shown one and show it.
    AddWorkspace,
    /// Remove a workspace, if it is still the one that is shown.
    RemoveWorkspace(WorkspaceId),
    /// Give a workspace a layout, if it is still the one that is shown.
    SetLayout(WorkspaceId, Layout),
    /// Keep this many logical pixels free of windows at an edge of the screen:
    /// at the top for the menubar, at the bottom for the dock. The core gives
    /// at most a quarter of it at each.
    Reserve(Edge, u16),
    /// Ask the app of this window to close all of its windows.
    CloseApp(SurfaceId),
    /// Open the launcher, or close it.
    ShowLauncher(bool),
    /// Start the installed app with this desktop file id (`foot.desktop`).
    /// Never a command: what runs is the core's to look up.
    Start(String),
    /// End the session, as its key does.
    LogOut,
}

/// What the shell may ask about a window.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum WindowAsk {
    /// Show it and give it the keyboard.
    Focus,
    /// Fill its workspace, or no longer.
    Fill(bool),
    /// Float, or be a tile (where its workspace has tiles).
    Float(bool),
    /// Cover the screen, or no longer.
    Fullscreen(bool),
    /// Go to a place on its workspace.
    Arrange(Arrangement),
    /// Go to another workspace.
    SendTo(WorkspaceId),
    /// Put it away; [`WindowAsk::Focus`] shows it again.
    Minimize,
    /// Ask its app to close it.
    Close,
}

/// Why something that was asked is not done.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Refusal {
    /// The window or workspace is no longer there.
    Gone,
    /// Another workspace is shown now.
    NotShown,
    /// Too much was asked that has no answer yet; nothing was sent.
    Busy,
    /// The desktop refused it.
    Desk(Refused),
    /// No app with that id is installed.
    NotInstalled,
    /// Apps cannot be started on this desktop ([`State::starts_apps`]).
    NotHere,
    /// The app did not start; what the system says about it.
    NotStarted(String),
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Refusal::Gone => write!(f, "it is no longer there"),
            Refusal::NotShown => write!(f, "another workspace is shown now"),
            Refusal::Busy => write!(f, "too many requests wait for an answer"),
            Refusal::Desk(refused) => refused.fmt(f),
            Refusal::NotInstalled => write!(f, "it is not installed"),
            Refusal::NotHere => write!(f, "apps cannot be started here"),
            Refusal::NotStarted(why) => why.fmt(f),
        }
    }
}

impl std::error::Error for Refusal {}
