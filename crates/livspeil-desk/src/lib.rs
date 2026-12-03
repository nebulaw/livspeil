// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The Livspeil desktop as a headless model (`specs/livspeil-desk-spec-v0.md`).
//!
//! The same model runs in `livspeil-live`, which shows it in a window, and
//! later in the Floor, which shows it on outputs. It knows no UI, window
//! system or GPU.
//!
//! - [`Desktop`]: layers, clients, surfaces and focus.
//! - Trusted actors change it with [`Command`]s; clients only with
//!   [`Request`]s about their own surfaces. Policy checks both and refuses
//!   with a [`Refused`], leaving the desktop as it was.
//! - Handles ([`ClientId`], [`SurfaceId`]) are generation-counted and made
//!   only here: a stale or foreign handle is refused, never reused.
//! - What happened is read with [`Desktop::take_events`]; what was applied,
//!   with [`Desktop::journal`].
//!
//! The trusted band (lock screen, permission prompts) is above every layer
//! and is not part of the stack; nothing here can place a surface in it.

#![forbid(unsafe_code)]

mod arrange;
mod command;
mod desktop;
mod dwindle;
mod error;
mod geometry;
mod id;
mod layer;
mod rules;
mod surface;
mod text;
mod workspace;

pub use arrange::{Arrangement, Direction, GAP, place, toward};
pub use command::{Actor, Change, Command, Entry, Event, Launch, Origin, Reply, Request};
pub use desktop::{Desktop, limits};
pub use error::Refused;
pub use geometry::{Point, Rect, Size};
pub use id::{ClientId, SurfaceId};
pub use layer::{Layer, LayerId, LayerKind};
pub use rules::{
    ARRANGE_MENU_DELAY, Actions, Match, Pattern, Placement, RULES_FILE, Rule, Rules, RulesError,
};
pub use surface::{Role, Surface, WindowState};
pub use text::clean_text;
pub use workspace::{Layout, Workspace, WorkspaceId};
