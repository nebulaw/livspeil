// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The menus of apps (F14.1, D122): File, Edit and the rest of the app with
//! the keyboard, for the menubar to show.
//!
//! Apps offer them on the session bus, as `com.canonical.dbusmenu`, and only
//! while somebody is the *registrar* there. This crate is that registrar, and
//! the one place that talks to an app about its menus. It does so on a thread
//! of its own, so an app that hangs holds up nothing but its own menus.
//!
//! [`start`] gives an [`AppMenus`]: the way to say which window has the
//! keyboard and what is done in its menus, and to hear what is in them.
//! [`pair`] gives the same without a bus, for a demo and for tests.
//!
//! What an app sends is not trusted: menus are cut to a bounded size, words
//! are cleaned, and an app speaks for its own windows only.

#![forbid(unsafe_code)]

mod address;
mod bus;
mod connection;
mod ends;
mod layout;
mod menu;
mod registrar;
mod service;

pub use connection::{Bus, start};
pub use ends::{AppMenus, Command, Server, pair};
pub use menu::{Item, ItemId, Keys, Row, Rows, WindowMenus};
