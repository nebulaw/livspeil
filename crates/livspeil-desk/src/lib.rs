// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The Livspeil desktop as a headless model (`specs/desk.md`).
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
//!   only here (or read back from a message): a stale or foreign handle is
//!   refused, never reused.
//! - What happened is read with [`Desktop::take_events`]; what was applied,
//!   with [`Desktop::journal`].
//! - Placement: workspaces each have a [`Layout`], floating or dwindle
//!   tiling (splits keep their direction, D85; a new tile splits the
//!   largest one and is refused with [`Refused::TilesFull`] below the
//!   smallest window). [`Arrangement`]s and [`place`] give halves,
//!   quarters and centre; [`toward`] finds the window a direction key
//!   means. Every window has a floating place from the moment it opens,
//!   tile or not, and keeps where it last floated; each app's last
//!   floating place is remembered ([`Places`]), so its next window opens
//!   at that size (and, with [`OpenPosition::Remembered`], there). A window
//!   the app opens tiny opens at a default size instead. A window can be
//!   fullscreen (over [`Desktop::output`], in front, without a frame):
//!   only the focused one, one per workspace, and the focus moving to
//!   another window of its workspace ends it.
//! - Window rules ([`Rules`], parsed strictly from `rules.toml`) apply when
//!   a window opens or retitles, as [`Actor::Rule`].
//!
//! Rules it keeps, after every command, request and disconnect: the focus
//! is on a shown window when there is one; a floating window fits the area
//! and stays reachable; titles and app ids are cleaned where they enter
//! (control and bidi override characters) and within [`limits`]. The
//! random test (`tests/invariants.rs`) checks these on thousands of
//! sequences.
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
mod inspect;
mod layer;
mod places;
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
pub use places::Places;
pub use rules::{
    ARRANGE_MENU_DELAY, Actions, Match, OpenPosition, Pattern, Placement, RULES_FILE, Rule, Rules,
    RulesError, WindowButtons,
};
pub use surface::{MenuPlace, Role, Surface, WindowState, WindowStyle};
pub use text::clean_text;
pub use workspace::{Layout, Workspace, WorkspaceId};
