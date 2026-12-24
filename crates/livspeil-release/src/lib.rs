// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Local releases of Livspeil (D93): the owner's desktop runs an installed
//! release, never the development tree, and moves to a newer one only when
//! the owner says so.
//!
//! # What a release is called, and whether it is good (D108)
//!
//! A release is a numbered candidate of a [`Version`]: "Eden 0.1.2,
//! candidate 1" ([`Manifest::title`]). It stays one until the owner decides,
//! and where it stands is its [`Standing`]. A rejected release is never
//! offered, and neither an update nor a rollback leads to it.
//!
//! The developer's side works on the source repository, a [`Checkout`]:
//! [`Checkout::bump`] raises the version, [`Build`] checks what `make
//! release` builds and writes its manifest, and [`Store::approve`] and
//! [`Store::reject`] decide. Only `git` is run, through [`Git`], never a
//! shell.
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
//! releases/<id>/started                           a session started from it
//! releases/<id>/verdict.toml                      approved, or rejected and why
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
//! - A manifest is written once. The two files beside it are separate
//!   records, each replaced whole; programs older than D108 do not read
//!   them, so a rejected release is in `skipped` as well.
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

mod approval;
mod bump;
mod candidate;
mod cargo_files;
mod checkout;
mod date;
mod error;
mod files;
mod fonts;
mod git;
mod manifest;
mod notes;
mod store;
mod text;
mod verdict;
mod version;

pub use approval::{AfterRejection, Approval, Rejection};
pub use bump::{Bump, Raise};
pub use candidate::Build;
pub use checkout::Checkout;
pub use date::{date_seconds, normalize_date, short_date, stamp, utc_date, utc_now};
pub use error::{ReleaseError, SourceError};
pub use fonts::{FONTS_DIR, Fonts, font_link};
pub use git::Git;
pub use manifest::{
    MAX_CHANGES, MAX_MANIFEST, Manifest, is_valid_id, looks_like_release, release_id,
};
pub use notes::{HEADINGS, MAX_POINT, Notes};
pub use store::{
    COMMAND, CURRENT_LINK, Install, Installed, LIVE, LinkOutcome, LinkState, MANIFEST_FILE,
    NEWEST_FILE, RELEASES_DIR, Release, SKIPPED_FILE, Store, Switch, command_link, data_home,
};
pub use text::shown_path;
pub use verdict::{MAX_REASON, Reason, STARTED_FILE, Standing, VERDICT_FILE};
pub use version::{Product, StageName, Version};
