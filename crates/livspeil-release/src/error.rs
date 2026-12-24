// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! [`ReleaseError`]: what can go wrong with the releases, as types.

use std::fmt;
use std::path::{Path, PathBuf};

use crate::text::shown_path;
use crate::{Product, Reason, StageName};

/// What went wrong with a release.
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
    /// No id was given, and the session that runs is not of the current
    /// release (each by title and id), so either may be meant.
    WhichRelease {
        /// What runs.
        running: String,
        /// What is current.
        current: String,
    },
    /// The release (its title) is approved, so it cannot be rejected.
    Approved(String),
    /// The candidate's tag is there and its approval is not recorded.
    TaggedCandidate {
        /// Its title.
        title: String,
        /// The tag.
        tag: String,
    },
    /// No session has started from the release (its title), so nobody has
    /// tried what would be approved.
    NotStarted(String),
    /// The release (its title) would be tagged without notes, and a tag is not
    /// changed later.
    NoNotes(String),
    /// The release (its title) was built from changes not committed, so no
    /// commit is what was tried.
    BuiltDirty(String),
    /// The release (its id) has no version to approve.
    NoVersion(String),
    /// Something about the source repository, which only the developer
    /// commands need.
    Source(SourceError),
}

/// How to undo a bump that was not committed.
const UNDO_BUMP: &str = "git restore --staged --worktree Cargo.toml Cargo.lock";

/// The most files an error names.
const MAX_FILES_SHOWN: usize = 8;

/// What went wrong with the source repository.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SourceError {
    /// There is no `git` program.
    GitMissing,
    /// Git refused something.
    Git {
        /// What it was asked for (`commit`).
        command: String,
        /// What it said, on one line.
        message: String,
    },
    /// `path` is not in a checkout of Livspeil.
    NotLivspeil {
        /// The folder.
        path: PathBuf,
        /// What it is instead.
        why: String,
    },
    /// No checkout to work on was found.
    NoSource {
        /// The commit it has to hold.
        commit: Option<String>,
        /// The folders looked in, and what was wrong with each.
        looked: Vec<(PathBuf, String)>,
    },
    /// The checkout has changes that are not committed.
    DirtyTree(PathBuf),
    /// Only `Cargo.toml` or `Cargo.lock` is changed and not committed, as a
    /// bump cut short leaves them.
    VersionFilesChanged(PathBuf),
    /// The commit of a bump failed, and then its files could not be put back.
    NotPutBack {
        /// The checkout.
        root: PathBuf,
        /// Why the commit failed.
        cause: String,
        /// Why the files were not put back.
        failure: String,
    },
    /// A bump's commit does not hold exactly the version's files (a Git hook
    /// changed it). It was made, and is left as it is.
    OtherFilesCommitted {
        /// The commit.
        commit: String,
        /// The files in it.
        files: Vec<String>,
    },
    /// The checkout is on no branch, so a commit would be lost.
    Detached(PathBuf),
    /// Another bump is running in the checkout.
    BumpRunning(PathBuf),
    /// `Cargo.toml` or `Cargo.lock` does not hold the version as it should.
    CargoFile {
        /// The file.
        path: PathBuf,
        /// What is wrong.
        why: String,
    },
    /// The version has its tag, so it is approved (or was tagged by hand).
    VersionTagged {
        /// The version.
        product: Product,
        /// What the tag stands on.
        commit: String,
    },
    /// The version's tag stands on another commit than the release's.
    TagElsewhere {
        /// The tag.
        tag: String,
        /// The commit it stands on.
        commit: String,
        /// The commit the release was built from.
        expected: String,
    },
    /// The checkout moved to another commit while it was being built.
    Moved(PathBuf),
    /// A major version needs a name of its own.
    SameName(StageName),
    /// The number to raise is as high as it goes.
    LastVersion,
}

impl From<SourceError> for ReleaseError {
    fn from(error: SourceError) -> ReleaseError {
        ReleaseError::Source(error)
    }
}

impl fmt::Display for SourceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SourceError::GitMissing => write!(f, "git is not installed (or not in PATH)"),
            SourceError::Git { command, message } => write!(f, "git {command}: {message}"),
            SourceError::NotLivspeil { path, why } => {
                write!(f, "{}: {why}, not Livspeil's source", shown_path(path))
            }
            SourceError::NoSource { commit, looked } => {
                write!(
                    f,
                    "this is a developer command and works on Livspeil's source repository"
                )?;
                if let Some(commit) = commit {
                    write!(f, " with the commit {commit}")?;
                }
                write!(f, "; none was found, and nothing was changed")?;
                for (path, why) in looked {
                    write!(f, "\n  {}: {why}", shown_path(path))?;
                }
                Ok(())
            }
            SourceError::DirtyTree(path) => write!(
                f,
                "{} has changes that are not committed; commit them first",
                shown_path(path)
            ),
            SourceError::VersionFilesChanged(path) => write!(
                f,
                "{} has changes to Cargo.toml or Cargo.lock that are not committed. If they are \
                 yours, commit them first; if a bump was interrupted, undo it there with \
                 `{UNDO_BUMP}`",
                shown_path(path)
            ),
            SourceError::NotPutBack {
                root,
                cause,
                failure,
            } => write!(
                f,
                "{cause}\nThe version files were then not put back ({failure}); undo them in {} \
                 with `{UNDO_BUMP}`",
                shown_path(root)
            ),
            SourceError::OtherFilesCommitted { commit, files } => {
                let shown = files.iter().take(MAX_FILES_SHOWN).cloned();
                let more = files.len().saturating_sub(MAX_FILES_SHOWN);
                let more = (more > 0).then(|| format!("{more} more"));
                let files: Vec<String> = shown.chain(more).collect();
                write!(
                    f,
                    "the version was raised in the commit {commit}, but a Git hook changed what it \
                     holds: {}, not only Cargo.toml and Cargo.lock. Look at it before building",
                    files.join(", ")
                )
            }
            SourceError::Detached(path) => write!(
                f,
                "{} is on no branch; check one out first (git switch main)",
                shown_path(path)
            ),
            SourceError::BumpRunning(path) => {
                write!(f, "another bump is running in {}", shown_path(path))
            }
            SourceError::CargoFile { path, why } => write!(f, "{}: {why}", shown_path(path)),
            SourceError::VersionTagged { product, commit } => write!(
                f,
                "{product} is tagged already ({} on {commit}); raise the version first \
                 (livspeil release bump patch)",
                product.version.tag()
            ),
            SourceError::TagElsewhere {
                tag,
                commit,
                expected,
            } => write!(
                f,
                "the tag {tag} stands on {commit}, not on {expected}, which this release was \
                 built from; it is left alone"
            ),
            SourceError::Moved(path) => write!(
                f,
                "{} moved to another commit during the build; build again",
                shown_path(path)
            ),
            SourceError::SameName(name) => {
                write!(
                    f,
                    "a major version needs a name of its own, not {name} again"
                )
            }
            SourceError::LastVersion => write!(f, "the version is as high as it goes"),
        }
    }
}

impl std::error::Error for SourceError {}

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
            ReleaseError::WhichRelease { running, current } => write!(
                f,
                "which release? The session running now is {running}, and the current release, \
                 which starts next, is {current}. Say which one by its id"
            ),
            ReleaseError::Approved(title) => write!(
                f,
                "{title} is approved; fix it in the next version (livspeil release bump patch)"
            ),
            ReleaseError::TaggedCandidate { title, tag } => write!(
                f,
                "{title} has its tag {tag} already: finish with `livspeil release approve`, or \
                 delete the tag and reject again"
            ),
            ReleaseError::NotStarted(title) => write!(
                f,
                "no session has started from {title}; run it first (livspeil wake)"
            ),
            ReleaseError::NoNotes(title) => write!(
                f,
                "say what {title} changes (--notes): its tag carries it and is not changed later"
            ),
            ReleaseError::BuiltDirty(title) => write!(
                f,
                "{title} was built from changes that were not committed; build it again"
            ),
            ReleaseError::NoVersion(id) => write!(f, "release {id} has no version to approve"),
            ReleaseError::Source(error) => error.fmt(f),
            ReleaseError::Refused { path, why } => write!(f, "{}: {why}", shown_path(path)),
        }
    }
}

impl std::error::Error for ReleaseError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            ReleaseError::Io { source, .. } => Some(source),
            ReleaseError::Source(error) => Some(error),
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
