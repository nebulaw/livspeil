// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! What can change the desktop (desk spec, section 5).
//!
//! Trusted actors send [`Command`]s; clients send only [`Request`]s. The
//! two are separate types, so a client cannot express a command at all.

use crate::arrange::{Arrangement, Direction};
use crate::geometry::{Point, Rect, Size};
use crate::id::{ClientId, SurfaceId};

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
    /// Fill the workspace with the window.
    Fill(SurfaceId),
    /// Return a filled window to where it was.
    Restore(SurfaceId),
    /// Fill, or restore if filled.
    ToggleFill(SurfaceId),
    /// Ask the window's client to close it.
    Close(SurfaceId),
    /// Remove the window without asking its client.
    ForceClose(SurfaceId),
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
    /// Ask for another size for one of its windows.
    AskSize {
        /// The window.
        surface: SurfaceId,
        /// The size it would like.
        size: Size,
    },
    /// Ask for the person's attention. Never gives focus.
    AskAttention(SurfaceId),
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
}

/// What the journal keeps of a change.
#[derive(Clone, Debug, PartialEq)]
pub enum Change {
    /// A command.
    Command(Command),
    /// A request.
    Request(Request),
}

/// One applied change and where it came from.
#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    /// Where it came from.
    pub origin: Origin,
    /// What it was.
    pub change: Change,
}
