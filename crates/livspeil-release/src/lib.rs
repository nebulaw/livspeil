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
mod fonts;
mod manifest;
mod store;

use std::fmt;
use std::io::Read;
use std::path::{Path, PathBuf};

pub use date::{date_seconds, normalize_date, short_date, stamp, utc_date};
pub use fonts::{FONTS_DIR, Fonts, font_link};
pub use manifest::{MAX_CHANGES, MAX_MANIFEST, Manifest, is_valid_id, release_id};
pub use store::{
    COMMAND, CURRENT_LINK, Install, Installed, LIVE, LinkOutcome, LinkState, MANIFEST_FILE,
    NEWEST_FILE, RELEASES_DIR, Release, SKIPPED_FILE, Store, Switch, command_link, data_home,
};

/// What went wrong with the store.
#[derive(Debug)]
pub enum ReleaseError {
    /// Reading or writing `path` failed.
    Io {
        /// The file or folder.
        path: PathBuf,
        /// Why.
        source: std::io::Error,
    },
    /// `path` is not a manifest.
    Manifest {
        /// The file.
        path: PathBuf,
        /// What is wrong, with its place when TOML says it.
        message: String,
    },
    /// Not a release id ([`is_valid_id`]).
    BadId(String),
    /// A release with this id is installed already.
    Exists(String),
    /// No release with this id is installed.
    Unknown(String),
    /// No release is installed.
    NoReleases,
    /// No release is current.
    NoCurrent,
    /// The current release is the oldest: there is none before it.
    Oldest(String),
    /// A program to install is missing.
    MissingBinary(PathBuf),
    /// The folder of fonts to install is missing.
    MissingFonts(PathBuf),
    /// `path` is in the way and is not ours to replace.
    Refused {
        /// The file.
        path: PathBuf,
        /// Why it is left alone, and what to do.
        why: String,
    },
}

impl fmt::Display for ReleaseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ReleaseError::Io { path, source } => write!(f, "{}: {source}", path.display()),
            ReleaseError::Manifest { path, message } => {
                write!(f, "{}: not a release manifest: {message}", path.display())
            }
            ReleaseError::BadId(id) => write!(f, "{id:?} is not a release id"),
            ReleaseError::Exists(id) => write!(f, "release {id} is installed already"),
            ReleaseError::Unknown(id) => write!(f, "no release {id} is installed"),
            ReleaseError::NoReleases => write!(f, "no release is installed (make release)"),
            ReleaseError::NoCurrent => write!(f, "no release is current"),
            ReleaseError::Oldest(id) => {
                write!(f, "{id} is the oldest release: there is none before it")
            }
            ReleaseError::MissingBinary(p) => write!(f, "{}: no such program", p.display()),
            ReleaseError::MissingFonts(p) => write!(f, "{}: no such font folder", p.display()),
            ReleaseError::Refused { path, why } => write!(f, "{}: {why}", path.display()),
        }
    }
}

impl std::error::Error for ReleaseError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            ReleaseError::Io { source, .. } => Some(source),
            _ => None,
        }
    }
}

/// An [`ReleaseError::Io`] for `path`.
pub(crate) fn io(path: &Path) -> impl FnOnce(std::io::Error) -> ReleaseError + '_ {
    move |source| ReleaseError::Io {
        path: path.to_owned(),
        source,
    }
}

/// Read at most `max` bytes of `path` as text; a longer file is an error.
pub(crate) fn read_limited(path: &Path, max: u64) -> Result<String, ReleaseError> {
    let file = std::fs::File::open(path).map_err(io(path))?;
    let mut text = String::new();
    file.take(max + 1)
        .read_to_string(&mut text)
        .map_err(io(path))?;
    if text.len() as u64 > max {
        return Err(ReleaseError::Io {
            path: path.to_owned(),
            source: std::io::Error::other(format!("larger than {max} bytes")),
        });
    }
    Ok(text)
}
