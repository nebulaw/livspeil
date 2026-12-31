// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! What can change the desktop (desk spec, section 5).
//!
//! Trusted actors send [`Command`]s; clients send only [`Request`]s. The
//! two are separate types, so a client cannot express a command at all.

use crate::arrange::{Arrangement, Direction};
use crate::geometry::{Point, Rect, Size};
use crate::id::{ClientId, SurfaceId};
use crate::surface::{MenuPlace, WindowStyle};
use crate::workspace::Layout;

/// A trusted origin of commands.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Actor {
    /// The person, through keys or the pointer.
    User,
    /// The Shell (menubar, launcher, the arrange menu).
    Shell,
    /// A window rule.
    Rule,
    /// An authored desktop, through Dream Mode.
    Author,
}

/// Where a change came from, as the journal records it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Origin {
    /// A trusted actor.
    Actor(Actor),
    /// A client.
    Client(ClientId),
}

/// A change a trusted actor asks for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Command {
    /// Give the window the keyboard and raise it.
    Focus(SurfaceId),
    /// Bring the window to the front of its layer.
    Raise(SurfaceId),
    /// Put a floating window's top-left corner at `to`, kept reachable.
    Move {
        /// The window.
        surface: SurfaceId,
        /// Where its top-left corner goes.
        to: Point,
    },
    /// Put the window at `rect` (fitted and kept reachable), floating.
    Place {
        /// The window.
        surface: SurfaceId,
        /// Where it goes, frame included.
        rect: Rect,
    },
    /// Put the window at an arrangement's place, floating.
    Arrange {
        /// The window.
        surface: SurfaceId,
        /// Where it goes.
        to: Arrangement,
    },
    /// Grow the window's edge on `side` outwards by `by` logical pixels, or
    /// with a negative `by` pull it in. A floating window keeps its other
    /// edges, at least [`limits::MIN_WINDOW`](crate::limits::MIN_WINDOW)
    /// and at most the area, within reach. A tile moves the split on that
    /// side, as a resize by the pointer does. A filled window is refused.
    Resize {
        /// The window.
        surface: SurfaceId,
        /// Which edge.
        side: Direction,
        /// How far, outwards.
        by: f32,
    },
    /// Move a floating window one step in a direction.
    Nudge {
        /// The window.
        surface: SurfaceId,
        /// Which way.
        direction: Direction,
    },
    /// Focus the nearest window in a direction from the focused one.
    FocusToward(Direction),
    /// Focus the next window in the stack (the backmost comes forward), or
    /// with `back`, send the focused one to the back.
    Cycle {
        /// The other way round.
        back: bool,
    },
    /// Exchange two windows' tiles.
    Swap(SurfaceId, SurfaceId),
    /// Float a tiled window, or tile a floating one on a tiling workspace.
    ToggleFloat(SurfaceId),
    /// Give the shown workspace another layout.
    SetLayout(Layout),
    /// Add a workspace after the shown one and show it.
    AddWorkspace,
    /// Remove the shown workspace; its windows go to its neighbour.
    RemoveWorkspace,
    /// Show the workspace at this position (0 is the first).
    ShowWorkspace(usize),
    /// Show the next workspace, or with `back` the previous one.
    StepWorkspace {
        /// The other way round.
        back: bool,
    },
    /// Send a window to the workspace at this position; it is not shown.
    ToWorkspace {
        /// The window.
        surface: SurfaceId,
        /// The workspace's position.
        index: usize,
    },
    /// Fill the workspace with the window.
    Fill(SurfaceId),
    /// Return a filled window to where it was.
    Restore(SurfaceId),
    /// Fill, or restore if filled.
    ToggleFill(SurfaceId),
    /// Make the window fullscreen and give it the focus, or end its
    /// fullscreen (desk spec, slice N3).
    ToggleFullscreen(SurfaceId),
    /// Put the window away: it is not shown and has no tile, and stays on its
    /// workspace, as it was placed, until it is given the focus. A fullscreen
    /// one leaves fullscreen first.
    Minimize(SurfaceId),
    /// Ask the window's client to close it.
    Close(SurfaceId),
    /// Remove the window without asking its client.
    ForceClose(SurfaceId),
}

impl Command {
    /// Whether it changes where windows are: their place, size, state,
    /// tiling or workspace. Focus, stacking, showing a workspace and
    /// closing do not. Refused while the layout is locked
    /// ([`crate::Desktop::set_layout_locked`]).
    #[must_use]
    pub fn changes_layout(&self) -> bool {
        match self {
            Command::Move { .. }
            | Command::Place { .. }
            | Command::Arrange { .. }
            | Command::Resize { .. }
            | Command::Nudge { .. }
            | Command::Swap(..)
            | Command::ToggleFloat(_)
            | Command::SetLayout(_)
            | Command::RemoveWorkspace
            | Command::ToWorkspace { .. }
            | Command::Fill(_)
            | Command::Restore(_)
            | Command::ToggleFill(_)
            | Command::ToggleFullscreen(_)
            | Command::Minimize(_) => true,
            Command::Focus(_)
            | Command::Raise(_)
            | Command::FocusToward(_)
            | Command::Cycle { .. }
            | Command::AddWorkspace
            | Command::ShowWorkspace(_)
            | Command::StepWorkspace { .. }
            | Command::Close(_)
            | Command::ForceClose(_) => false,
        }
    }

    /// The window that has to be shown for it: what a minimized one cannot do.
    pub(crate) fn needs_shown(&self) -> Option<SurfaceId> {
        match *self {
            Command::Raise(id)
            | Command::Move { surface: id, .. }
            | Command::Place { surface: id, .. }
            | Command::Arrange { surface: id, .. }
            | Command::Resize { surface: id, .. }
            | Command::Nudge { surface: id, .. }
            | Command::ToggleFloat(id)
            | Command::Fill(id)
            | Command::Restore(id)
            | Command::ToggleFill(id)
            | Command::ToggleFullscreen(id) => Some(id),
            // A swap says itself which of its two is no tile.
            _ => None,
        }
    }
}

/// A change a client asks for, about itself only.
#[derive(Clone, Debug, PartialEq)]
pub enum Request {
    /// Open a window of about `size`. The desktop answers with
    /// [`Reply::Opened`] and decides where it goes and whether it is
    /// focused.
    OpenWindow {
        /// Its title.
        title: String,
        /// The application id, for rules.
        app_id: String,
        /// The size it would like, frame included.
        size: Size,
        /// Who draws its bar.
        style: WindowStyle,
    },
    /// Retitle one of its windows.
    SetTitle {
        /// The window.
        surface: SurfaceId,
        /// The new title.
        title: String,
    },
    /// Change one of its windows' application id.
    SetAppId {
        /// The window.
        surface: SurfaceId,
        /// The new id.
        app_id: String,
    },
    /// Say where the menus of one of its windows are to be looked for, or
    /// that there are none.
    SetMenu {
        /// The window.
        surface: SurfaceId,
        /// The place.
        menu: Option<MenuPlace>,
    },
    /// Ask for another size for one of its windows.
    AskSize {
        /// The window.
        surface: SurfaceId,
        /// The size it would like.
        size: Size,
    },
    /// Ask for the person's attention. Never gives focus.
    AskAttention(SurfaceId),
    /// Ask for one of its windows to be fullscreen, or not. Only the
    /// focused window may go fullscreen ([`Refused::NotFocused`](crate::Refused::NotFocused));
    /// leaving is always allowed, and asking for the state it has changes
    /// nothing.
    SetFullscreen {
        /// The window.
        surface: SurfaceId,
        /// Whether it wants to be fullscreen.
        fullscreen: bool,
    },
    /// Put one of its windows away, or ask for it to be shown again. A
    /// fullscreen window is not put away: a game does that by itself when it
    /// loses the keyboard, and the person did not ask for it. Shown again it
    /// is by the person only, so that is asked for as attention is.
    SetMinimized {
        /// The window.
        surface: SurfaceId,
        /// Whether it is to be put away.
        minimized: bool,
    },
    /// Close one of its windows.
    Destroy(SurfaceId),
}

/// The desktop's answer to a request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reply {
    /// A window was opened.
    Opened(SurfaceId),
    /// Done.
    Done,
}

/// How a client came to be.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Launch {
    /// The person started it: its first window may take the focus.
    User,
    /// It started by itself: its windows ask for attention instead.
    Background,
}

/// Something that happened, for the backend and the Shell.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    /// A window was opened.
    Opened(SurfaceId),
    /// A window was removed.
    Closed {
        /// The window's client.
        client: ClientId,
        /// The window.
        surface: SurfaceId,
    },
    /// The client should close its window (and send
    /// [`Request::Destroy`] if it agrees).
    CloseRequested {
        /// The window's client.
        client: ClientId,
        /// The window.
        surface: SurfaceId,
    },
    /// The keyboard moved to another window, or to none.
    Focus(Option<SurfaceId>),
    /// A window's place, state, title or marks changed.
    Changed(SurfaceId),
    /// Another workspace is shown, or workspaces were added or removed.
    Workspaces,
}

/// What the journal keeps of a change.
#[derive(Clone, Debug, PartialEq)]
pub enum Change {
    /// A command.
    Command(Command),
    /// A request.
    Request(Request),
    /// Window rules applied to a window.
    Rule {
        /// The window.
        surface: SurfaceId,
        /// The positions of the rules, in `rules.toml` order.
        rules: Vec<usize>,
    },
}

/// One applied change and where it came from.
#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    /// Where it came from.
    pub origin: Origin,
    /// What it was.
    pub change: Change,
}
