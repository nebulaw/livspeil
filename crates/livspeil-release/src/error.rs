// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! [`ReleaseError`]: what can go wrong with the releases, as types.

use std::fmt;
use std::path::{Path, PathBuf};

use crate::text::shown_path;
use crate::{Product, Reason};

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
    /// There is no release before the current one to go back to: it is the
    /// oldest, or the ones before it were rejected.
    Oldest(String),
    /// Every installed release is rejected, or its verdict does not read.
    NothingOffered,
    /// The release was rejected, so it cannot be made current or approved.
    Rejected {
        /// Its title.
        title: String,
        /// Why it was rejected.
        reason: Reason,
    },
    /// The release's verdict does not read, so it is neither offered nor
    /// decided.
    Verdict {
        /// The file.
        path: PathBuf,
        /// What is wrong with it.
        why: String,
    },
    /// The version is approved already, so nothing more is built or approved
    /// under it.
    VersionApproved {
        /// The version.
        product: Product,
        /// The approved release's id.
        id: String,
    },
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
            ReleaseError::Io { path, source } => write!(f, "{}: {source}", shown_path(path)),
            ReleaseError::Manifest { path, message } => {
                write!(f, "{}: not a release manifest: {message}", shown_path(path))
            }
            ReleaseError::BadId(id) => write!(f, "{id:?} is not a release id"),
            ReleaseError::Exists(id) => write!(f, "release {id} is installed already"),
            ReleaseError::Unknown(id) => write!(f, "no release {id} is installed"),
            ReleaseError::NoReleases => write!(f, "no release is installed (make release)"),
            ReleaseError::NoCurrent => write!(f, "no release is current"),
            ReleaseError::Oldest(id) => {
                write!(f, "there is no release before {id} to go back to")
            }
            ReleaseError::NothingOffered => write!(
                f,
                "every installed release is rejected; build the next one (make release)"
            ),
            ReleaseError::Rejected { title, reason } => {
                write!(f, "{title} was rejected: {reason}")
            }
            ReleaseError::Verdict { path, why } => write!(
                f,
                "{}: the verdict does not read ({why}); move the file away to decide again",
                shown_path(path)
            ),
            ReleaseError::VersionApproved { product, id } => write!(
                f,
                "{product} is approved already ({id}); raise the version first \
                 (livspeil release bump patch)"
            ),
            ReleaseError::MissingBinary(p) => write!(f, "{}: no such program", shown_path(p)),
            ReleaseError::MissingFonts(p) => write!(f, "{}: no such font folder", shown_path(p)),
            ReleaseError::Refused { path, why } => write!(f, "{}: {why}", shown_path(path)),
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
