// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Local releases of Livspeil (D93): the owner's desktop runs an installed
//! release, never the development tree, and moves to a newer one only when
//! the owner says so.
//!
//! # The store
//!
//! [`Store`] is a folder, `$XDG_DATA_HOME/livspeil` (default
//! `~/.local/share/livspeil`, [`Store::from_env`]):
//!
//! ```text
//! releases/<id>/bin/livspeil, bin/livspeil-live   the programs
//! releases/<id>/manifest.toml                     what it is (Manifest)
//! releases/<id>/share/fonts/<family>/             the type families (D99)
//! current -> releases/<id>                        the release in use
//! newest                                          the newest id (Live watches it)
//! skipped                                         ids `rollback` left
//! .rollback.pending                               an interrupted rollback
//! ```
//!
//! and `~/.local/bin/livspeil` is a link to `current/bin/livspeil`
//! ([`command_link`]), made when missing and never put in place of a file
//! that is not a link into the store. `$XDG_DATA_HOME/fonts/livspeil` is a
//! link to `current/share/fonts` under the same rule ([`font_link`]).
//!
//! - [`Store::install`] puts a release in: copied into a hidden folder of
//!   the store, then renamed to its id, so a release is whole or absent.
//!   The first one becomes current; later ones do not (the owner
//!   confirms, with `livspeil update` or the prompt in Live).
//! - [`Store::make_current`], [`Store::update`] and [`Store::rollback`]
//!   switch `current` atomically: a new link, renamed over the old.
//! - Mutating operations take an advisory lock on `.lock` in the store, so
//!   concurrent installers and switchers cannot publish stale shared metadata.
//! - [`Store::releases`] lists them oldest first, by the moment they were
//!   built; a folder whose manifest is missing or broken is not a
//!   release.
//! - [`Store::of_executable`] says which release a program is part of
//!   (none when it runs from a cargo build), and [`Store::offer`] which
//!   newer one to offer it.
//!
//! Nothing here deletes a release or touches a file outside the store
//! other than those two links.

#![forbid(unsafe_code)]

mod date;
mod error;
mod files;
mod fonts;
mod manifest;
mod store;

pub use date::{date_seconds, normalize_date, short_date, stamp, utc_date};
pub use error::ReleaseError;
pub use fonts::{FONTS_DIR, Fonts, font_link};
pub use manifest::{MAX_CHANGES, MAX_MANIFEST, Manifest, is_valid_id, release_id};
pub use store::{
    COMMAND, CURRENT_LINK, Install, Installed, LIVE, LinkOutcome, LinkState, MANIFEST_FILE,
    NEWEST_FILE, RELEASES_DIR, Release, SKIPPED_FILE, Store, Switch, command_link, data_home,
};
