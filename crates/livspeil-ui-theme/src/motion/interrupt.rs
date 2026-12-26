// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: MPL-2.0

//! The kinds of change that move, the settings each follows, and what a new
//! change does to a running motion of the same property (`interrupt`,
//! decision D106).

use super::config::MotionClass;

/// Semantic motion categories used to select a configured style and the
/// interrupt rule.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ChangeKind {
    /// A node appeared.
    Open,
    /// A node is leaving.
    Close,
    /// A node moved between groups or workspaces.
    Send,
    /// A node moved.
    Move,
    /// A node changed size.
    Resize,
    /// The shown workspace changed.
    Workspace,
    /// What a key asked for cannot be done: the shown workspace goes a little
    /// that way and comes back.
    Nudge,
    /// Appearance changed.
    Fade,
}

impl ChangeKind {
    /// Every kind, in the order `motion.toml` documents them.
    pub const ALL: [ChangeKind; 8] = [
        Self::Open,
        Self::Close,
        Self::Send,
        Self::Move,
        Self::Resize,
        Self::Workspace,
        Self::Nudge,
        Self::Fade,
    ];

    /// The motion class whose style this kind uses.
    #[must_use]
    pub fn class(self) -> MotionClass {
        match self {
            Self::Fade => MotionClass::Micro,
            Self::Open
            | Self::Close
            | Self::Send
            | Self::Move
            | Self::Resize
            | Self::Workspace
            | Self::Nudge => MotionClass::Window,
        }
    }

    /// The motion scope whose `[overrides.<scope>]` this kind follows.
    #[must_use]
    pub fn scope(self) -> &'static str {
        match self {
            Self::Workspace | Self::Nudge => "workspaces",
            _ => "windows",
        }
    }

    /// How fast this kind moves next to the others of its class when no
    /// person's setting says otherwise: what leaves, closed or sent away,
    /// takes 0.85 of the time, and a nudge half of it (`specs/desk.md`, "How
    /// motion behaves").
    #[must_use]
    pub fn builtin_speed(self) -> f32 {
        match self {
            Self::Close | Self::Send => 1.0 / 0.85,
            Self::Nudge => 2.0,
            _ => 1.0,
        }
    }

    /// The name used in `motion.toml` (`[changes.<name>]`).
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Close => "close",
            Self::Send => "send",
            Self::Move => "move",
            Self::Resize => "resize",
            Self::Workspace => "workspace",
            Self::Nudge => "nudge",
            Self::Fade => "fade",
        }
    }

    /// The kind called `name` in `motion.toml`, if any.
    #[must_use]
    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|k| k.name() == name)
    }

    /// What a new change of this kind does to a running motion when no
    /// person's setting says otherwise: continue, except a workspace switch,
    /// which lands the running one first.
    #[must_use]
    pub fn builtin_interrupt(self) -> Interrupt {
        match self {
            Self::Workspace => Interrupt::Finish,
            _ => Interrupt::Continue,
        }
    }
}

/// What a new change does to a motion that is still running (D106).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Interrupt {
    /// Start the new motion from what is seen, at its speed.
    Continue,
    /// Land the running motion at its end at once; start the new one there.
    Finish,
}

impl Interrupt {
    /// The value written in `motion.toml`.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Continue => "continue",
            Self::Finish => "finish",
        }
    }

    pub(super) fn from_name(name: &str) -> Option<Self> {
        match name {
            "continue" => Some(Self::Continue),
            "finish" => Some(Self::Finish),
            _ => None,
        }
    }
}
