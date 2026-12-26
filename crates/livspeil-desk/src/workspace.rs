// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Workspaces: each has its own windows and its own layout. There is one by
//! default (D83); the person adds and removes more.

use crate::dwindle::Dwindle;
use crate::id::SurfaceId;
use serde::{Deserialize, Serialize};

/// A workspace, stable for the life of the desktop.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct WorkspaceId(pub(crate) u32);

/// How a workspace places its windows (desk spec, section 6).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum Layout {
    /// Where they are put, at their own size (macOS).
    #[default]
    Floating,
    /// Tiled: each new window splits the space of the focused one
    /// (Hyprland's dwindle).
    Dwindle,
}

impl Layout {
    /// The layout after this one, for the key that cycles them.
    #[must_use]
    pub fn next(self) -> Layout {
        match self {
            Layout::Floating => Layout::Dwindle,
            Layout::Dwindle => Layout::Floating,
        }
    }
}

/// One workspace.
#[derive(Clone, Debug)]
pub struct Workspace {
    pub(crate) id: WorkspaceId,
    pub(crate) layout: Layout,
    pub(crate) tiles: Dwindle,
    /// The window that had the keyboard when the workspace was left.
    pub(crate) last_focus: Option<SurfaceId>,
}

impl Workspace {
    pub(crate) fn new(id: WorkspaceId) -> Self {
        Workspace {
            id,
            layout: Layout::default(),
            tiles: Dwindle::default(),
            last_focus: None,
        }
    }

    /// Its id.
    #[must_use]
    pub fn id(&self) -> WorkspaceId {
        self.id
    }

    /// How it places its windows.
    #[must_use]
    pub fn layout(&self) -> Layout {
        self.layout
    }
}
