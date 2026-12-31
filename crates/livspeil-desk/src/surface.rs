// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Surfaces: what the desktop shows for a client.

use serde::{Deserialize, Serialize};

use crate::geometry::Rect;
use crate::id::{ClientId, SurfaceId};
use crate::layer::LayerId;
use crate::workspace::WorkspaceId;

/// What a surface is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Role {
    /// An application window, with a frame drawn by the desktop.
    Window,
}

/// Who draws a window's bar (D126). More styles may come (an app that
/// draws its own bar and buttons, A136), so a match needs a fallback.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum WindowStyle {
    /// The desktop draws its title bar and buttons.
    #[default]
    Framed,
    /// The app's content fills the window and its own toolbar is the bar:
    /// the desktop draws only its buttons, over the toolbar's end.
    Unified,
}

/// How a window is placed.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum WindowState {
    /// Where it was put, at its own size.
    Floating,
    /// A tile of its workspace's layout.
    Tiled,
    /// Filling the workspace.
    Filled {
        /// The rectangle a floating window returns to.
        restore: Rect,
        /// Whether it returns to its tile instead.
        tiled: bool,
    },
    /// Covering the whole output, the workspace strip included, without a
    /// frame and above the other windows of its workspace (its app asked,
    /// or the person). It returns to the state it left: a tile keeps its
    /// tile meanwhile, a filled window fills again.
    Fullscreen {
        /// The rectangle a floating window returns to (a filled one's
        /// `restore`).
        restore: Rect,
        /// Whether it returns to its tile.
        tiled: bool,
        /// Whether it returns to filling the workspace.
        filled: bool,
    },
}

/// Where the menus of a window are to be looked for. The desktop keeps it with
/// the window for who shows them, and never looks there itself.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum MenuPlace {
    /// Where its app said.
    Address {
        /// A name on the session bus (`:1.42`, `org.mozilla.firefox`).
        service: String,
        /// The path of an object there (`/MenuBar/1`).
        path: String,
    },
    /// With the menus this process has registered, if it has.
    Process(u32),
    /// With the menus registered for the X11 window of this number.
    X11 {
        /// The number.
        window: u32,
        /// The process that may register them, if it is known.
        process: Option<u32>,
    },
}

/// A surface on the desktop.
#[derive(Clone, Debug)]
pub struct Surface {
    pub(crate) id: SurfaceId,
    pub(crate) owner: ClientId,
    pub(crate) role: Role,
    pub(crate) layer: LayerId,
    pub(crate) workspace: WorkspaceId,
    pub(crate) rect: Rect,
    pub(crate) state: WindowState,
    pub(crate) title: String,
    pub(crate) app_id: String,
    pub(crate) style: WindowStyle,
    pub(crate) menu: Option<MenuPlace>,
    pub(crate) attention: bool,
    pub(crate) closing: bool,
    /// It is put away. `state` is how it is placed when it is shown again, as
    /// its workspace's layout has it now; it has no tile meanwhile.
    pub(crate) minimized: bool,
    /// The rules that matched it when rules last ran on it.
    pub(crate) ruled: Vec<usize>,
    /// Where it floats: where it last floated, or where it would have
    /// opened floating; it goes there when it stops being a tile.
    pub(crate) floated: Rect,
    /// The desktop's clock when it opened.
    pub(crate) born: u64,
    /// The desktop's clock when it last took the focus (0 if never).
    pub(crate) focused: u64,
}

impl Surface {
    /// Its handle.
    #[must_use]
    pub fn id(&self) -> SurfaceId {
        self.id
    }

    /// The client that shows it.
    #[must_use]
    pub fn owner(&self) -> ClientId {
        self.owner
    }

    /// What it is for.
    #[must_use]
    pub fn role(&self) -> Role {
        self.role
    }

    /// Who draws its bar: chosen by its app when it opened.
    #[must_use]
    pub fn style(&self) -> WindowStyle {
        self.style
    }

    /// The layer it is in.
    #[must_use]
    pub fn layer(&self) -> LayerId {
        self.layer
    }

    /// The workspace it is on.
    #[must_use]
    pub fn workspace(&self) -> WorkspaceId {
        self.workspace
    }

    /// Where it is, frame included, in output coordinates.
    #[must_use]
    pub fn rect(&self) -> Rect {
        self.rect
    }

    /// How it is placed.
    #[must_use]
    pub fn state(&self) -> WindowState {
        self.state
    }

    /// Whether it is a tile (and not filling the workspace, nor minimized).
    #[must_use]
    pub fn is_tiled(&self) -> bool {
        self.state == WindowState::Tiled && !self.minimized
    }

    /// Whether it fills the workspace.
    #[must_use]
    pub fn is_filled(&self) -> bool {
        matches!(self.state, WindowState::Filled { .. })
    }

    /// Whether it is fullscreen: the whole output, no frame.
    #[must_use]
    pub fn is_fullscreen(&self) -> bool {
        matches!(self.state, WindowState::Fullscreen { .. })
    }

    /// The title its client gave it.
    #[must_use]
    pub fn title(&self) -> &str {
        &self.title
    }

    /// The application id its client gave it, for rules.
    #[must_use]
    pub fn app_id(&self) -> &str {
        &self.app_id
    }

    /// Where its menus are to be looked for, if its client knows.
    #[must_use]
    pub fn menu(&self) -> Option<&MenuPlace> {
        self.menu.as_ref()
    }

    /// Where it floats: where it last floated, or where it would have
    /// opened floating.
    #[must_use]
    pub fn floated(&self) -> Rect {
        self.floated
    }

    /// Whether its client asked for attention since it last had focus.
    #[must_use]
    pub fn wants_attention(&self) -> bool {
        self.attention
    }

    /// Whether it is put away: on its workspace, and not shown.
    #[must_use]
    pub fn is_minimized(&self) -> bool {
        self.minimized
    }

    /// The desktop's clock when it opened: of two windows the one with the
    /// smaller number was there first.
    #[must_use]
    pub fn opened(&self) -> u64 {
        self.born
    }

    /// The desktop's clock when it last had the focus: of two windows the one
    /// with the larger number was used last (0 if it never had it).
    #[must_use]
    pub fn last_used(&self) -> u64 {
        self.focused
    }

    /// Whether its client was asked to close it and has not answered.
    #[must_use]
    pub fn is_closing(&self) -> bool {
        self.closing
    }
}
