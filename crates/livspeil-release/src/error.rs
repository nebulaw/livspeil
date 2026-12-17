// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! [`ReleaseError`]: what can go wrong with the releases, as types.

use std::fmt;
use std::path::{Path, PathBuf};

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
