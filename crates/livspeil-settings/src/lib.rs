// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Livspeil's settings as data (F14.5, `specs/desk.md` 5d; D113's schema).
//!
//! Every setting is one constant [`Setting`]: its dotted key
//! (`display.vrr`), the [`File`] and path that store it, its [`Kind`]
//! (switch, choice, number with its range, step and scale, the accent, a
//! list of tables or of keys), its default, its words, the [`Hosts`] that
//! apply it, and while it is not built, the plan's deliverable that builds
//! it. The settings
//! stand in the rows of the [`PANES`], in the order and groups of the
//! Settings app; every setting is in exactly one pane, and another pane
//! that mentions it links to it ([`Row::Link`]). The app, its search, the
//! configuration page's test and later `livspeil settings` read this one
//! list.
//!
//! Until D113's store exists, the store is today's files (D100):
//! [`read`], [`set`] and [`reset`] read and change one setting in its
//! file's text with `toml_edit`, keeping the person's other keys, tables,
//! order and comments. A list ([`ListOf`]) is set as a whole, and only
//! the entries that differ change in the file, so adding, changing or
//! removing one rule or one binding keeps the others and their comments.
//! They do not check the file as a whole: the writer
//! in Live gives the new text to the file's own parser and writes only
//! text it accepts.
//!
//! The crate is headless: it knows no UI, window system or GPU.

mod edit;
mod panes;
mod schema;
mod value;

pub use edit::{EditError, read, reset, set};
pub use panes::{PANES, pane, pane_of, plan_note, setting, settings};
pub use schema::{
    ChoiceStyle, Control, File, Group, Host, Hosts, Kind, ListOf, Lit, Pane, Pick, Row, Scale,
    Section, Setting, Unit,
};
pub use value::Value;
