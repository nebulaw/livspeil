// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Why the desktop refused a change.

use serde::{Deserialize, Serialize};
use std::fmt;

use crate::id::{ClientId, SurfaceId};

/// A refused command or request. The desktop is unchanged.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Refused {
    /// The client is not connected (or its handle is stale).
    UnknownClient(ClientId),
    /// The surface does not exist (or its handle is stale).
    UnknownSurface(SurfaceId),
    /// The surface belongs to another client.
    NotOwner {
        /// Who asked.
        client: ClientId,
        /// What it named.
        surface: SurfaceId,
    },
    /// The desktop already has as many clients as it allows.
    TooManyClients,
    /// The client already has as many surfaces as it may.
    TooManySurfaces(ClientId),
    /// A title or application id is longer than allowed.
    TextTooLong {
        /// Its length in bytes.
        len: usize,
        /// The limit.
        max: usize,
    },
    /// A size or position that is not finite, or not above zero.
    InvalidGeometry,
    /// A filled window cannot be moved; restore it first.
    Filled(SurfaceId),
    /// A tiled window is placed by its layout; float it first.
    Tiled(SurfaceId),
    /// A fullscreen window is placed by being fullscreen; it leaves
    /// fullscreen first.
    Fullscreen(SurfaceId),
    /// A minimized window is not shown; it is given the focus first.
    Minimized(SurfaceId),
    /// Only the window with the keyboard focus may go fullscreen.
    NotFocused(SurfaceId),
    /// There is no workspace at this position.
    UnknownWorkspace(usize),
    /// The last workspace cannot be removed.
    LastWorkspace,
    /// The desktop already has as many workspaces as it allows.
    TooManyWorkspaces,
    /// No layer can take a window.
    NoWindowLayer,
    /// No tile of the workspace has room to be split in two tiles of at
    /// least [`limits::MIN_WINDOW`](crate::limits::MIN_WINDOW).
    TilesFull,
    /// The layout is locked (a debugging aid): windows stay where they
    /// are until it is unlocked.
    LayoutLocked,
}

impl fmt::Display for Refused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Refused::UnknownClient(c) => write!(f, "{c} is not connected"),
            Refused::UnknownSurface(s) => write!(f, "{s} does not exist"),
            Refused::NotOwner { client, surface } => {
                write!(f, "{surface} does not belong to {client}")
            }
            Refused::TooManyClients => write!(f, "too many clients"),
            Refused::TooManySurfaces(c) => write!(f, "{c} has too many surfaces"),
            Refused::TextTooLong { len, max } => {
                write!(f, "text of {len} bytes is longer than {max}")
            }
            Refused::InvalidGeometry => write!(f, "size or position is not valid"),
            Refused::Filled(s) => write!(f, "{s} fills the workspace"),
            Refused::Tiled(s) => write!(f, "{s} is tiled"),
            Refused::Fullscreen(s) => write!(f, "{s} is fullscreen"),
            Refused::Minimized(s) => write!(f, "{s} is minimized"),
            Refused::NotFocused(s) => write!(f, "{s} does not have the focus"),
            Refused::UnknownWorkspace(i) => write!(f, "there is no workspace {}", i + 1),
            Refused::LastWorkspace => write!(f, "the last workspace stays"),
            Refused::TooManyWorkspaces => write!(f, "too many workspaces"),
            Refused::NoWindowLayer => write!(f, "no layer takes windows"),
            Refused::TilesFull => write!(f, "no room for another tile on this workspace"),
            Refused::LayoutLocked => write!(f, "the layout is locked"),
        }
    }
}

impl std::error::Error for Refused {}
