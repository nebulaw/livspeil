// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! [`Store`]: the installed releases and which one is current.

use std::fs;
use std::fs::OpenOptions;
use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};

use crate::ReleaseError;
use crate::error::io;
use crate::files::{
    read_limited, sync_parent, temporary_nonce, validate_atomic_target, write_atomic,
};
use crate::fonts::{FONTS_DIR, Fonts, copy_families};
use crate::manifest::{Manifest, is_valid_id};
use crate::verdict::{Standing, VERDICT_FILE};
use crate::version::Product;

/// The folder of the store holding one folder per release.
pub const RELEASES_DIR: &str = "releases";
/// The link to the release in use, in the store.
pub const CURRENT_LINK: &str = "current";
/// The file holding the newest release's id, rewritten by each install
/// (Live watches it to notice a new release cheaply).
pub const NEWEST_FILE: &str = "newest";
/// The file listing the releases `rollback` went back from, one id a
/// line: Live does not offer them.
pub const SKIPPED_FILE: &str = "skipped";
/// The durable rollback transaction, retained until current and skipped
/// agree after a switch.
const ROLLBACK_INTENT_FILE: &str = ".rollback.pending";
/// The advisory lock held while mutating the store.
const LOCK_FILE: &str = ".lock";
/// A release's manifest, in its folder.
pub const MANIFEST_FILE: &str = "manifest.toml";
/// The command line program, and the name of the command link.
pub const COMMAND: &str = "livspeil";
/// Live's program.
pub const LIVE: &str = "livspeil-live";

/// The largest `skipped` file read.
const MAX_SKIPPED: u64 = 64 * 1024;
/// The two release ids in a rollback intent, plus newlines.
const MAX_ROLLBACK_INTENT: u64 = 256;

/// An installed release.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Release {
    /// What it is.
    pub manifest: Manifest,
    /// Its folder (`<store>/releases/<id>`).
    pub dir: PathBuf,
}

impl Release {
    /// Its id.
    #[must_use]
    pub fn id(&self) -> &str {
        &self.manifest.id
    }

    /// The path of its program `name` (`<dir>/bin/<name>`).
    #[must_use]
    pub fn bin(&self, name: &str) -> PathBuf {
        self.dir.join("bin").join(name)
    }

    /// Whether it carries the type families (`share/fonts`); a release made
    /// before D99 does not, and the font link then points at nothing.
    #[must_use]
    pub fn has_fonts(&self) -> bool {
        self.dir.join(FONTS_DIR).is_dir()
    }

    /// Whether it was built after `other` (by the moment, then by id).
    #[must_use]
    pub fn is_newer_than(&self, other: &Release) -> bool {
        self.key() > other.key()
    }

    fn key(&self) -> (i64, &str) {
        (self.manifest.seconds(), self.id())
    }
}

/// A change of the current release.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Switch {
    /// The one current before, if any.
    pub from: Option<String>,
    /// The one current now.
    pub to: String,
}

impl Switch {
    /// Whether anything changed.
    #[must_use]
    pub fn changed(&self) -> bool {
        self.from.as_deref() != Some(self.to.as_str())
    }
}

/// What is at the command link's place ([`Store::link_state`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LinkState {
    /// Nothing: installing makes the link.
    Missing,
    /// A link into the store (to this target), left as it is.
    IntoStore(PathBuf),
}

/// What [`Store::install`] did with a link (the command's, or the fonts').
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LinkOutcome {
    /// It made it.
    Made(PathBuf),
    /// One into the store was there; it is kept.
    Kept(PathBuf),
    /// None was asked for, or the release has no `livspeil`.
    NotMade,
}

/// A release to install.
#[derive(Clone, Debug)]
pub struct Install {
    /// Its manifest; the id names its folder. One with a version gets its
    /// candidate number when it is installed.
    pub manifest: Manifest,
    /// The programs, copied into `bin/` under their own names.
    pub binaries: Vec<PathBuf>,
    /// Where to make the command link if nothing is there
    /// ([`command_link`]); `None` for no link.
    pub command_link: Option<PathBuf>,
    /// The type families, copied into `share/fonts/`.
    pub fonts: Option<Fonts>,
}

/// What [`Store::install`] did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Installed {
    /// The release, in the store.
    pub release: Release,
    /// It became current (it is the first).
    pub made_current: bool,
    /// The command link.
    pub link: LinkOutcome,
    /// The font link.
    pub font_link: LinkOutcome,
}

/// The installed releases: a folder ([`crate`] shows its layout).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Store {
    root: PathBuf,
}

/// An advisory store lock. The file is intentionally retained as an empty
/// inode; only the OS lock has ownership semantics, so a crashed process does
/// not leave a stale lock that blocks future releases.
pub(crate) struct StoreLock(fs::File);

impl Drop for StoreLock {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

/// Where data goes: `$XDG_DATA_HOME`, else `$HOME/.local/share`; a
/// relative path is ignored, as the XDG spec says. `env` reads a variable.
pub fn data_home(env: impl Fn(&str) -> Option<String>) -> Option<PathBuf> {
    let absolute = |v: Option<String>| v.map(PathBuf::from).filter(|p| p.is_absolute());
    absolute(env("XDG_DATA_HOME"))
        .or_else(|| absolute(env("HOME")).map(|h| h.join(".local").join("share")))
}

/// The command link: `$HOME/.local/bin/livspeil`.
pub fn command_link(env: impl Fn(&str) -> Option<String>) -> Option<PathBuf> {
    let home = PathBuf::from(env("HOME")?);
    home.is_absolute()
        .then(|| home.join(".local").join("bin").join(COMMAND))
}

impl Store {
    /// The store at `root`.
    #[must_use]
    pub fn new(root: impl Into<PathBuf>) -> Store {
        Store { root: root.into() }
    }

    /// The owner's store: `livspeil` in [`data_home`].
    pub fn from_env(env: impl Fn(&str) -> Option<String>) -> Option<Store> {
        data_home(env).map(|d| Store::new(d.join("livspeil")))
    }

    /// The store and release the program at `exe` is part of: it is
    /// `<store>/releases/<id>/bin/<name>` once links are followed, and
    /// that release's manifest reads. `None` for a program run from a
    /// cargo build (the development tree).
    #[must_use]
    pub fn of_executable(exe: &Path) -> Option<(Store, Release)> {
        let exe = fs::canonicalize(exe).ok()?;
        let (root, id) = split_executable(&exe)?;
        let store = Store::new(root);
        let release = store.release(&id)?;
        Some((store, release))
    }

    /// The store's folder.
    #[must_use]
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// The file Live watches to notice new releases ([`NEWEST_FILE`]).
    #[must_use]
    pub fn newest_file(&self) -> PathBuf {
        self.root.join(NEWEST_FILE)
    }

    fn releases_dir(&self) -> PathBuf {
        self.root.join(RELEASES_DIR)
    }

    /// Serialize mutations that publish shared store state.
    pub(crate) fn lock(&self) -> Result<StoreLock, ReleaseError> {
        fs::create_dir_all(&self.root).map_err(io(&self.root))?;
        let path = self.root.join(LOCK_FILE);
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&path)
            .map_err(io(&path))?;
        file.lock().map_err(io(&path))?;
        Ok(StoreLock(file))
    }

    /// The installed release `id`, if its folder holds a manifest that
    /// reads and names it.
    #[must_use]
    pub fn release(&self, id: &str) -> Option<Release> {
        if !is_valid_id(id) {
            return None;
        }
        let dir = self.releases_dir().join(id);
        if !fs::symlink_metadata(&dir).is_ok_and(|m| m.is_dir()) {
            return None;
        }
        let manifest = Manifest::read(&dir.join(MANIFEST_FILE)).ok()?;
        (manifest.id == id).then_some(Release { manifest, dir })
    }

    /// Every installed release, oldest first (by when it was built, then
    /// by id). Folders that are hidden, links, or without a manifest that
    /// reads and names them are skipped.
    #[must_use]
    pub fn releases(&self) -> Vec<Release> {
        let Ok(entries) = fs::read_dir(self.releases_dir()) else {
            return Vec::new();
        };
        let mut list: Vec<Release> = entries
            .filter_map(Result::ok)
            .filter_map(|e| e.file_name().into_string().ok())
            .filter_map(|name| self.release(&name))
            .collect();
        list.sort_by(|a, b| a.key().cmp(&b.key()));
        list
    }

    /// The newest installed release.
    #[must_use]
    pub fn newest(&self) -> Option<Release> {
        self.releases().pop()
    }

    /// The id of the current release, if `current` links to an installed
    /// one.
    #[must_use]
    pub fn current(&self) -> Option<String> {
        let target = fs::read_link(self.root.join(CURRENT_LINK)).ok()?;
        let id = target.file_name()?.to_str()?.to_owned();
        if !is_valid_id(&id) || target.parent()?.file_name()? != RELEASES_DIR {
            return None;
        }
        let actual = normalize(&self.root.join(CURRENT_LINK).parent()?.join(&target));
        let expected = normalize(&self.releases_dir().join(&id));
        (actual == expected && self.release(&id).is_some()).then_some(id)
    }

    /// The ids `rollback` went back from (Live does not offer them).
    #[must_use]
    pub fn skipped(&self) -> Vec<String> {
        read_limited(&self.root.join(SKIPPED_FILE), MAX_SKIPPED)
            .map(|text| {
                text.lines()
                    .map(str::trim)
                    .filter(|l| is_valid_id(l))
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default()
    }

    fn set_skipped(&self, ids: &[String]) -> Result<(), ReleaseError> {
        let mut text = String::new();
        for id in ids {
            text.push_str(id);
            text.push('\n');
        }
        write_atomic(&self.root.join(SKIPPED_FILE), &text)
    }

    /// Keep `releases` out of Live's offers.
    pub(crate) fn skip(&self, releases: &[Release]) -> Result<(), ReleaseError> {
        let mut skipped = self.skipped();
        let before = skipped.len();
        for release in releases {
            if !skipped.iter().any(|s| s == release.id()) {
                skipped.push(release.id().to_owned());
            }
        }
        if skipped.len() == before {
            return Ok(());
        }
        self.set_skipped(&skipped)
    }

    fn rollback_intent_path(&self) -> PathBuf {
        self.root.join(ROLLBACK_INTENT_FILE)
    }

    /// Record a rollback before changing current. The record makes a rename
    /// followed by a crash or post-rename sync error recoverable without
    /// interpreting the retry as another rollback.
    fn set_rollback_intent(&self, from: &str, to: &str) -> Result<(), ReleaseError> {
        write_atomic(&self.rollback_intent_path(), &format!("{from}\n{to}\n"))
    }

    fn rollback_intent(&self) -> Result<Option<(String, String)>, ReleaseError> {
        let path = self.rollback_intent_path();
        let text = match read_limited(&path, MAX_ROLLBACK_INTENT) {
            Ok(text) => text,
            Err(ReleaseError::Io { source, .. }) if source.kind() == ErrorKind::NotFound => {
                return Ok(None);
            }
            Err(error) => return Err(error),
        };
        let mut lines = text.lines();
        let Some(from) = lines.next().filter(|id| is_valid_id(id)) else {
            return Err(ReleaseError::Refused {
                path,
                why: "rollback intent is malformed; move it away".into(),
            });
        };
        let Some(to) = lines.next().filter(|id| is_valid_id(id)) else {
            return Err(ReleaseError::Refused {
                path,
                why: "rollback intent is malformed; move it away".into(),
            });
        };
        if lines.next().is_some() {
            return Err(ReleaseError::Refused {
                path,
                why: "rollback intent has extra data; move it away".into(),
            });
        }
        Ok(Some((from.to_owned(), to.to_owned())))
    }

    fn clear_rollback_intent(&self) -> Result<(), ReleaseError> {
        let path = self.rollback_intent_path();
        match fs::remove_file(&path) {
            Ok(()) => sync_parent(&path),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
            Err(error) => Err(io(&path)(error)),
        }
    }

    /// Finish a rollback left in progress by a crash or a post-rename
    /// failure. Some means the caller should report this recovered switch;
    /// None means there was no pending transaction.
    pub(crate) fn recover_rollback_unlocked(&self) -> Result<Option<Switch>, ReleaseError> {
        let Some((from, to)) = self.rollback_intent()? else {
            return Ok(None);
        };
        if self.release(&from).is_none()
            || self.release(&to).is_none()
            || !self.skipped().iter().any(|id| id == &from)
        {
            return Err(ReleaseError::Refused {
                path: self.rollback_intent_path(),
                why: "rollback intent does not name installed, skipped releases".into(),
            });
        }
        let current = self.current().ok_or_else(|| ReleaseError::Refused {
            path: self.root.join(CURRENT_LINK),
            why: "rollback intent exists but current is not a valid store link".into(),
        })?;
        if current == to {
            self.clear_rollback_intent()?;
            return Ok(Some(Switch {
                from: Some(from),
                to,
            }));
        }
        if current != from {
            return Err(ReleaseError::Refused {
                path: self.rollback_intent_path(),
                why: format!("rollback intent starts at {from}, but current is {current}"),
            });
        }
        let switch = self.set_current(&to)?;
        self.clear_rollback_intent()?;
        Ok(Some(switch))
    }

    /// The release to offer a program of release `running`: the newest
    /// installed one built after it that `rollback` did not go back from
    /// and the owner did not reject.
    #[must_use]
    pub fn offer(&self, running: &Release) -> Option<Release> {
        let skipped = self.skipped();
        self.releases().into_iter().rev().find(|r| {
            r.is_newer_than(running)
                && !skipped.iter().any(|s| s == r.id())
                && self.standing(r).may_be_offered()
        })
    }

    /// The release `livspeil update` leads to: the newest one that may be
    /// offered.
    #[must_use]
    pub fn newest_offered(&self) -> Option<Release> {
        self.releases()
            .into_iter()
            .rev()
            .find(|r| self.standing(r).may_be_offered())
    }

    /// The release a command is about: `id`, or without one the current
    /// release. A running Live of another release makes that a guess, and a
    /// verdict is final, so then the id is needed.
    ///
    /// # Errors
    ///
    /// The release is not installed, none is current, or it is not clear
    /// which is meant.
    pub fn named_or_current(&self, id: Option<&str>) -> Result<Release, ReleaseError> {
        if let Some(id) = id {
            return self.installed(id);
        }
        let current = self.installed(&self.current().ok_or(ReleaseError::NoCurrent)?)?;
        let called = |id: &str| match self.release(id) {
            Some(release) => format!("{} ({id})", release.manifest.title()),
            None => id.to_owned(),
        };
        let running = self.running_live();
        match running.iter().find(|id| *id != current.id()) {
            Some(other) => Err(ReleaseError::WhichRelease {
                running: called(other),
                current: called(current.id()),
            }),
            None => Ok(current),
        }
    }

    /// The installed release `id`, or why there is none.
    pub(crate) fn installed(&self, id: &str) -> Result<Release, ReleaseError> {
        if !is_valid_id(id) {
            return Err(ReleaseError::BadId(id.to_owned()));
        }
        self.release(id)
            .ok_or_else(|| ReleaseError::Unknown(id.to_owned()))
    }

    /// Refuse a release that may not be offered.
    fn refuse_unless_offered(&self, release: &Release) -> Result<(), ReleaseError> {
        match self.standing(release) {
            Standing::Candidate | Standing::Approved => Ok(()),
            Standing::Rejected(reason) => Err(ReleaseError::Rejected {
                title: release.manifest.title(),
                reason,
            }),
            Standing::Unreadable(why) => Err(unreadable(release, why)),
        }
    }

    /// Make `id` current: a new link beside `current`, renamed over it,
    /// so `current` is always whole. `id` is no longer skipped.
    ///
    /// # Errors
    ///
    /// `id` is not installed or was rejected (also since it was offered),
    /// `current` is something other than a link, or the store cannot be
    /// written.
    pub fn make_current(&self, id: &str) -> Result<Switch, ReleaseError> {
        let _lock = self.lock()?;
        self.refuse_unless_offered(&self.installed(id)?)?;
        self.make_current_unlocked(id)
    }

    fn make_current_unlocked(&self, id: &str) -> Result<Switch, ReleaseError> {
        self.recover_rollback_unlocked()?;
        let switch = self.set_current(id)?;
        let mut skipped = self.skipped();
        if skipped.iter().any(|s| s == id) {
            skipped.retain(|s| s != id);
            self.set_skipped(&skipped)?;
        }
        Ok(switch)
    }

    fn set_current(&self, id: &str) -> Result<Switch, ReleaseError> {
        self.installed(id)?;
        let link = self.root.join(CURRENT_LINK);
        validate_current_target(&link)?;
        let from = self.current();
        let tmp = self.root.join(format!(
            ".{CURRENT_LINK}.{}-{}.tmp",
            std::process::id(),
            temporary_nonce()
        ));
        remove_our_link(&tmp)?;
        symlink(&Path::new(RELEASES_DIR).join(id), &tmp).map_err(io(&tmp))?;
        if let Err(e) = fs::rename(&tmp, &link) {
            let _ = fs::remove_file(&tmp);
            return Err(io(&link)(e));
        }
        sync_parent(&link)?;
        Ok(Switch {
            from,
            to: id.to_owned(),
        })
    }

    /// Make the newest release that was not rejected current (`livspeil
    /// update`).
    ///
    /// # Errors
    ///
    /// None is installed or all are rejected, or [`Store::make_current`]
    /// fails.
    pub fn update(&self) -> Result<Switch, ReleaseError> {
        let _lock = self.lock()?;
        self.newest().ok_or(ReleaseError::NoReleases)?;
        let newest = self.newest_offered().ok_or(ReleaseError::NothingOffered)?;
        self.make_current_unlocked(newest.id())
    }

    /// Go back to an earlier release (`livspeil rollback`): the nearest one
    /// before the current that is known to work ([`Store::was_used`]) and was
    /// not rejected, else the nearest that was not rejected. The one left and
    /// any passed over are skipped, so Live does not offer them again
    /// (installing a newer one, or `update`, ends that).
    ///
    /// # Errors
    ///
    /// None is current, the current one is the oldest, or the store
    /// cannot be written.
    pub fn rollback(&self) -> Result<Switch, ReleaseError> {
        let _lock = self.lock()?;
        if let Some(switch) = self.recover_rollback_unlocked()? {
            return Ok(switch);
        }
        self.rollback_unlocked()
    }

    /// A rollback once the caller holds the lock and has finished one left
    /// in progress.
    pub(crate) fn rollback_unlocked(&self) -> Result<Switch, ReleaseError> {
        let current = self.current().ok_or(ReleaseError::NoCurrent)?;
        let list = self.releases();
        let at = list
            .iter()
            .position(|r| r.id() == current)
            .ok_or_else(|| ReleaseError::Unknown(current.clone()))?;
        // Going back is the way out of a release that does not work, so it
        // leads to one that did rather than to one nobody has tried.
        let open = |r: &Release| self.standing(r).may_be_returned_to();
        let earlier = &list[..at];
        let back = earlier
            .iter()
            .rposition(|r| open(r) && self.was_used(r))
            .or_else(|| earlier.iter().rposition(open));
        let Some(back) = back else {
            return Err(ReleaseError::Oldest(current));
        };
        let before = &list[back];
        self.skip(&list[back + 1..=at])?;
        // Persist the rollback intent before replacing `current`. If the
        // switch fails, a retry sees the same current release in `skipped`
        // and can complete the operation without losing the intent. The
        // reverse order could leave a successful switch with no durable
        // record that the newer release must stay out of offers.
        self.set_rollback_intent(&current, before.id())?;
        let switch = self.set_current(before.id())?;
        self.clear_rollback_intent()?;
        Ok(switch)
    }

    /// `base`, or `base-2`, `base-3`... if a release (or an install in
    /// progress) already has it.
    #[must_use]
    pub fn free_id(&self, base: &str) -> String {
        let taken = |id: &str| {
            fs::symlink_metadata(self.releases_dir().join(id)).is_ok()
                || self.install_in_progress(id)
        };
        if !taken(base) {
            return base.to_owned();
        }
        (2..)
            .map(|n| format!("{base}-{n}"))
            .find(|id| !taken(id))
            .unwrap_or_else(|| base.to_owned())
    }

    fn install_dir(&self, id: &str) -> PathBuf {
        self.releases_dir().join(format!(
            ".install-{id}-{}-{}",
            std::process::id(),
            temporary_nonce()
        ))
    }

    /// Whether a hidden staging directory already reserves `id`.
    fn install_in_progress(&self, id: &str) -> bool {
        let prefix = format!(".install-{id}-");
        fs::read_dir(self.releases_dir())
            .map(|entries| {
                entries.filter_map(Result::ok).any(|entry| {
                    let name = entry.file_name();
                    let Some(name) = name.to_str() else {
                        return false;
                    };
                    if !name.starts_with(&prefix) {
                        return false;
                    }
                    staging_pid(name).is_none_or(process_alive)
                })
            })
            .unwrap_or(false)
    }

    /// Remove staging directories left by an installer whose process died.
    /// A live PID, an unparseable name, or a non-directory is retained: the
    /// recovery path must never guess that another process's object is ours.
    fn clean_stale_installs(&self, releases: &Path) -> Result<(), ReleaseError> {
        for entry in fs::read_dir(releases)
            .map_err(io(releases))?
            .filter_map(Result::ok)
        {
            let name = entry.file_name();
            let Some(name) = name.to_str() else {
                continue;
            };
            let Some(pid) = staging_pid(name) else {
                continue;
            };
            if process_alive(pid) {
                continue;
            }
            let path = entry.path();
            let metadata = fs::symlink_metadata(&path).map_err(io(&path))?;
            if metadata.is_dir() {
                fs::remove_dir_all(&path).map_err(io(&path))?;
            }
        }
        Ok(())
    }

    /// Whether an existing release is the exact newest release left halfway
    /// through publication. Older releases must never be allowed to rewrite
    /// the newest marker or take ownership of the current link during a
    /// retry.
    fn needs_publication_recovery(
        &self,
        id: &str,
        link_missing: bool,
    ) -> Result<bool, ReleaseError> {
        if self.newest().is_none_or(|release| release.id() != id) {
            return Ok(false);
        }
        if !self.newest_marker_is(id)? {
            return Ok(true);
        }
        if self.current().is_none() {
            return Ok(true);
        }
        Ok(link_missing)
    }

    /// Whether the durable newest hint names `id` exactly. The release
    /// directory scan remains authoritative; this file is only the recovery
    /// and notification record.
    fn newest_marker_is(&self, id: &str) -> Result<bool, ReleaseError> {
        let path = self.newest_file();
        match fs::read_to_string(&path) {
            Ok(contents) => Ok(contents.lines().count() == 1 && contents.trim() == id),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(false),
            Err(error) => Err(io(&path)(error)),
        }
    }

    /// What is at `link`: nothing, or a link into the store.
    ///
    /// # Errors
    ///
    /// [`ReleaseError::Refused`] for anything else (a file, a folder, a
    /// link elsewhere): it is the owner's and is left alone.
    pub fn link_state(&self, link: &Path) -> Result<LinkState, ReleaseError> {
        let meta = match fs::symlink_metadata(link) {
            Ok(m) => m,
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(LinkState::Missing),
            Err(e) => return Err(io(link)(e)),
        };
        if !meta.file_type().is_symlink() {
            return Err(ReleaseError::Refused {
                path: link.to_owned(),
                why: format!(
                    "is not a link into the release store {} (a livspeil installed another \
                     way?); it is left alone: move it away to let releases make the link",
                    self.root.display()
                ),
            });
        }
        let target = fs::read_link(link).map_err(io(link))?;
        let absolute = normalize(&link.parent().unwrap_or(Path::new("/")).join(&target));
        let roots = [
            Some(normalize(&self.root)),
            fs::canonicalize(&self.root).ok(),
        ];
        if roots.iter().flatten().any(|r| absolute.starts_with(r)) {
            Ok(LinkState::IntoStore(target))
        } else {
            Err(ReleaseError::Refused {
                path: link.to_owned(),
                why: format!(
                    "links to {}, outside the release store {}; it is left alone: remove it \
                     to let releases make the link",
                    target.display(),
                    self.root.display()
                ),
            })
        }
    }

    /// Install a release: its programs into `bin/`, its fonts into
    /// `share/fonts/` and its manifest, in a hidden folder of the store renamed to the id at the end, so a
    /// release is whole or absent. Then `newest` is rewritten. The first
    /// release (none current) becomes current; later ones do not. The
    /// command and font links are made if nothing is at their places.
    ///
    /// An exact release left by an interrupted publication is resumed when it
    /// is still the newest release and one of its publication records is
    /// incomplete. A normally completed duplicate remains refused. Nothing
    /// is written when the id is taken, a program or the font folder is
    /// missing or a link's place holds something that is not a link into the
    /// store.
    ///
    /// # Errors
    ///
    /// Those cases, and the store not being writable.
    pub fn install(&self, mut plan: Install) -> Result<Installed, ReleaseError> {
        let id = plan.manifest.id.clone();
        if !is_valid_id(&id) {
            return Err(ReleaseError::BadId(id));
        }
        if let Err(message) = Manifest::parse(&plan.manifest.to_toml()) {
            return Err(ReleaseError::Manifest {
                path: self.releases_dir().join(&id).join(MANIFEST_FILE),
                message,
            });
        }
        for bin in &plan.binaries {
            if !bin.is_file() || bin.file_name().is_none() {
                return Err(ReleaseError::MissingBinary(bin.clone()));
            }
        }
        if let Some(fonts) = &plan.fonts
            && !fonts.families.is_dir()
        {
            return Err(ReleaseError::MissingFonts(fonts.families.clone()));
        }
        let _lock = self.lock()?;
        self.recover_rollback_unlocked()?;
        self.number(&mut plan.manifest)?;
        // Resolve the command-link slot while holding the same lock as the
        // release publication. Sampling it before the lock lets concurrent
        // installs both observe `Missing`; the loser would then publish a
        // release and fail afterwards when creating the link.
        let link_state = self.slot(plan.command_link.as_deref())?;
        let font_link = plan.fonts.as_ref().and_then(|f| f.link.as_deref());
        let font_state = self.slot(font_link)?;
        let releases = self.releases_dir();
        fs::create_dir_all(&releases).map_err(io(&releases))?;
        self.clean_stale_installs(&releases)?;
        validate_atomic_target(&self.newest_file())?;
        validate_current_target(&self.root.join(CURRENT_LINK))?;
        let has_command = plan
            .binaries
            .iter()
            .any(|b| b.file_name().is_some_and(|n| n == COMMAND));
        let link_missing = (has_command && matches!(link_state, Some(LinkState::Missing)))
            || matches!(font_state, Some(LinkState::Missing));
        let dir = releases.join(&id);
        let release = if fs::symlink_metadata(&dir).is_ok() {
            let Some(existing) = self.release(&id) else {
                return Err(ReleaseError::Exists(id));
            };
            if existing.manifest != plan.manifest
                || !self.needs_publication_recovery(&id, link_missing)?
            {
                return Err(ReleaseError::Exists(id));
            }
            existing
        } else {
            let tmp = self.install_dir(&id);
            // The unique staging path is created before any copy. Apart from
            // making ownership explicit, this means a stale or substituted
            // path is rejected instead of being followed by `fill`.
            fs::create_dir(&tmp).map_err(io(&tmp))?;
            if let Err(e) = self.fill(&tmp, &plan) {
                let _ = fs::remove_dir_all(&tmp);
                return Err(e);
            }
            if let Err(e) = fs::rename(&tmp, &dir) {
                let _ = fs::remove_dir_all(&tmp);
                if matches!(
                    e.kind(),
                    ErrorKind::AlreadyExists | ErrorKind::DirectoryNotEmpty
                ) {
                    return Err(ReleaseError::Exists(id));
                }
                return Err(io(&dir)(e));
            }
            // The rename makes the release name visible atomically; persist
            // the directory entry before publishing metadata that points at
            // it.
            sync_parent(&dir)?;
            self.release(&id)
                .ok_or_else(|| ReleaseError::Unknown(id.clone()))?
        };
        if let Some(newest) = self.newest() {
            write_atomic(&self.newest_file(), &format!("{}\n", newest.id()))?;
        }
        let made_current = self.current().is_none();
        if made_current {
            self.set_current(&id)?;
        }
        let link = self.make_link(
            plan.command_link.as_deref().zip(link_state),
            has_command,
            &Path::new("bin").join(COMMAND),
        )?;
        let font_link = self.make_link(font_link.zip(font_state), true, Path::new(FONTS_DIR))?;
        Ok(Installed {
            release,
            made_current,
            link,
            font_link,
        })
    }

    /// The number of the next candidate of `product`'s version: one more
    /// than the highest installed, so a number is never used twice, also
    /// after a rejection.
    ///
    /// # Errors
    ///
    /// A release of that version is approved, or has a verdict that does
    /// not read (it may be an approval).
    pub fn next_candidate(&self, product: &Product) -> Result<u32, ReleaseError> {
        self.require_open(product)?;
        let numbers = self.of_version(product).map(|r| r.manifest.candidate);
        Ok(numbers.flatten().max().unwrap_or(0).saturating_add(1))
    }

    /// Refuse a version one of whose releases is approved, or may be (its
    /// verdict does not read).
    pub(crate) fn require_open(&self, product: &Product) -> Result<(), ReleaseError> {
        let mut unread = None;
        for release in self.of_version(product) {
            match self.standing(&release) {
                Standing::Approved => {
                    return Err(ReleaseError::VersionApproved {
                        product: product.clone(),
                        id: release.id().to_owned(),
                    });
                }
                Standing::Unreadable(why) => unread = Some(unreadable(&release, why)),
                Standing::Candidate | Standing::Rejected(_) => {}
            }
        }
        unread.map_or(Ok(()), Err)
    }

    /// The installed releases of `product`'s version.
    fn of_version(&self, product: &Product) -> impl Iterator<Item = Release> {
        let version = product.version;
        self.releases()
            .into_iter()
            .filter(move |r| r.manifest.product().is_some_and(|p| p.version == version))
    }

    /// Give the manifest of a release being installed its candidate number,
    /// under the store's lock, so two installs never share one. One already
    /// installed (an install being resumed) keeps its own.
    fn number(&self, manifest: &mut Manifest) -> Result<(), ReleaseError> {
        if let Some(existing) = self.release(&manifest.id) {
            manifest.candidate = existing.manifest.candidate;
        } else if manifest.version.is_some()
            && let Some(product) = manifest.product()
        {
            manifest.candidate = Some(self.next_candidate(&product)?);
        }
        Ok(())
    }

    /// What is at a link's place, when a link was asked for.
    fn slot(&self, link: Option<&Path>) -> Result<Option<LinkState>, ReleaseError> {
        link.map(|link| self.link_state(link)).transpose()
    }

    /// Make the link at the slot, to `current/<to>`, if it is `wanted` and
    /// nothing is there.
    fn make_link(
        &self,
        slot: Option<(&Path, LinkState)>,
        wanted: bool,
        to: &Path,
    ) -> Result<LinkOutcome, ReleaseError> {
        match slot {
            Some((link, LinkState::Missing)) if wanted => {
                if let Some(parent) = link.parent() {
                    fs::create_dir_all(parent).map_err(io(parent))?;
                }
                symlink(&self.root.join(CURRENT_LINK).join(to), link).map_err(io(link))?;
                Ok(LinkOutcome::Made(link.to_owned()))
            }
            Some((link, LinkState::IntoStore(_))) => Ok(LinkOutcome::Kept(link.to_owned())),
            _ => Ok(LinkOutcome::NotMade),
        }
    }

    /// Write the release into `tmp`.
    fn fill(&self, tmp: &Path, plan: &Install) -> Result<(), ReleaseError> {
        let bin = tmp.join("bin");
        fs::create_dir_all(&bin).map_err(io(&bin))?;
        for src in &plan.binaries {
            let Some(name) = src.file_name() else {
                return Err(ReleaseError::MissingBinary(src.clone()));
            };
            let dest = bin.join(name);
            fs::copy(src, &dest).map_err(io(&dest))?;
            make_executable(&dest)?;
            fs::File::open(&dest)
                .and_then(|file| file.sync_all())
                .map_err(io(&dest))?;
        }
        if let Some(fonts) = &plan.fonts {
            copy_families(&fonts.families, tmp)?;
        }
        let manifest = tmp.join(MANIFEST_FILE);
        fs::write(&manifest, plan.manifest.to_toml()).map_err(io(&manifest))?;
        fs::File::open(&manifest)
            .and_then(|file| file.sync_all())
            .map_err(io(&manifest))?;
        // Persist the directory entries after all files are durable, so a
        // crash cannot expose a named release with missing children.
        fs::File::open(&bin)
            .and_then(|directory| directory.sync_all())
            .map_err(io(&bin))?;
        fs::File::open(tmp)
            .and_then(|directory| directory.sync_all())
            .map_err(io(tmp))
    }

    /// The ids of the releases a `livspeil-live` of this store runs from
    /// right now (Linux, from `/proc`; empty elsewhere).
    #[must_use]
    pub fn running_live(&self) -> Vec<String> {
        running_live_in(&self.root)
    }
}

/// The ids of the releases under `root` that a running `livspeil-live`
/// executes, read from `/proc`.
#[cfg(target_os = "linux")]
fn running_live_in(root: &Path) -> Vec<String> {
    let mut ids = Vec::new();
    let root = fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    let Ok(procs) = fs::read_dir("/proc") else {
        return ids;
    };
    for entry in procs.filter_map(Result::ok) {
        let name = entry.file_name();
        if !name.to_string_lossy().bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        let Ok(exe) = fs::read_link(entry.path().join("exe")) else {
            continue;
        };
        let exe = exe.to_string_lossy();
        let exe = Path::new(exe.strip_suffix(" (deleted)").unwrap_or(&exe));
        if exe.file_name().is_none_or(|n| n != LIVE) {
            continue;
        }
        if let Some((r, id)) = split_executable(exe)
            && r == root
            && !ids.contains(&id)
        {
            ids.push(id);
        }
    }
    ids
}

/// No `/proc` to read: none known to run.
#[cfg(not(target_os = "linux"))]
fn running_live_in(_root: &Path) -> Vec<String> {
    Vec::new()
}

/// A release whose verdict does not read, as an error.
pub(crate) fn unreadable(release: &Release, why: String) -> ReleaseError {
    ReleaseError::Verdict {
        path: release.dir.join(VERDICT_FILE),
        why,
    }
}

/// `<root>/releases/<id>/bin/<name>` into root and id.
fn split_executable(exe: &Path) -> Option<(PathBuf, String)> {
    let bin = exe.parent()?;
    if bin.file_name()? != "bin" {
        return None;
    }
    let dir = bin.parent()?;
    let id = dir.file_name()?.to_str()?.to_owned();
    let releases = dir.parent()?;
    if releases.file_name()? != RELEASES_DIR || !is_valid_id(&id) {
        return None;
    }
    Some((releases.parent()?.to_owned(), id))
}

/// `path` without `.` and with `..` taken back, without reading the disk.
fn normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in path.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other),
        }
    }
    out
}

/// Remove `path` if it is a link (a temporary link of ours left behind).
fn remove_our_link(path: &Path) -> Result<(), ReleaseError> {
    match fs::symlink_metadata(path) {
        Ok(m) if m.file_type().is_symlink() => fs::remove_file(path).map_err(io(path)),
        Ok(_) => Err(ReleaseError::Refused {
            path: path.to_owned(),
            why: "is not a link; move it away".into(),
        }),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
        Err(error) => Err(io(path)(error)),
    }
}

/// The process id in `.install-<id>-<pid>-<nonce>`.
fn staging_pid(name: &str) -> Option<u32> {
    let mut parts = name.rsplitn(3, '-');
    let _nonce = parts.next()?;
    let pid = parts.next()?.parse().ok()?;
    parts.next()?.strip_prefix(".install-")?;
    Some(pid)
}

/// Whether the process that owns a staging directory is still present. On
/// platforms without `/proc`, recovery stays conservative and retains the
/// staging object rather than guessing that it is orphaned.
#[cfg(target_os = "linux")]
fn process_alive(pid: u32) -> bool {
    fs::metadata(format!("/proc/{pid}")).is_ok()
}

#[cfg(not(target_os = "linux"))]
fn process_alive(_: u32) -> bool {
    true
}

/// `current` is a symlink slot, unlike the text metadata files. A real file
/// or directory in its place is never ours to replace.
fn validate_current_target(path: &Path) -> Result<(), ReleaseError> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_symlink() => Ok(()),
        Ok(_) => Err(ReleaseError::Refused {
            path: path.to_owned(),
            why: "is not a link; the store's `current` must be one; move it away".into(),
        }),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
        Err(error) => Err(io(path)(error)),
    }
}

#[cfg(unix)]
fn symlink(target: &Path, link: &Path) -> std::io::Result<()> {
    std::os::unix::fs::symlink(target, link)
}

#[cfg(not(unix))]
fn symlink(_: &Path, _: &Path) -> std::io::Result<()> {
    Err(std::io::Error::new(
        ErrorKind::Unsupported,
        "releases need symbolic links (Linux, macOS)",
    ))
}

#[cfg(unix)]
fn make_executable(path: &Path) -> Result<(), ReleaseError> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).map_err(io(path))
}

#[cfg(not(unix))]
fn make_executable(_: &Path) -> Result<(), ReleaseError> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::{atomic_temp_path, fail_next_sync_parent, write_atomic_at};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Barrier};
    use std::thread;

    /// A fresh folder for one test, removed when dropped.
    struct Temp(PathBuf);

    impl Temp {
        fn new(name: &str) -> Temp {
            static N: AtomicUsize = AtomicUsize::new(0);
            let dir = std::env::temp_dir().join(format!(
                "livspeil-release-{}-{}-{name}",
                std::process::id(),
                N.fetch_add(1, Ordering::Relaxed)
            ));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            // Its real path: macOS's temp folder is under a symlink
            // (`/var` is `/private/var`), and the store resolves links.
            Temp(fs::canonicalize(dir).unwrap())
        }
    }

    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    /// A home with a store and two fake programs.
    struct Fx {
        t: Temp,
        store: Store,
        bins: Vec<PathBuf>,
    }

    impl Fx {
        fn new(name: &str) -> Fx {
            let t = Temp::new(name);
            let store = Store::from_env(|k| {
                (k == "HOME").then(|| t.0.join("home").to_string_lossy().into_owned())
            })
            .unwrap();
            let build = t.0.join("target");
            fs::create_dir_all(&build).unwrap();
            let bins: Vec<PathBuf> = [COMMAND, LIVE]
                .iter()
                .map(|name| {
                    let p = build.join(name);
                    fs::write(&p, format!("#!/bin/sh\necho {name}\n")).unwrap();
                    p
                })
                .collect();
            Fx { t, store, bins }
        }

        fn link(&self) -> PathBuf {
            command_link(|k| {
                (k == "HOME").then(|| self.t.0.join("home").to_string_lossy().into_owned())
            })
            .unwrap()
        }

        /// Install a release built at `hh:mm` from `commit`, with the
        /// command link.
        fn install(&self, time: &str, commit: &str) -> Result<Installed, ReleaseError> {
            let date = format!("2026-12-05T{time}:00+04:00");
            let id = self
                .store
                .free_id(&crate::release_id(&date, commit, false).unwrap());
            self.store.install(Install {
                manifest: Manifest {
                    id,
                    commit: commit.into(),
                    version: None,
                    name: None,
                    candidate: None,
                    source: None,
                    tag: None,
                    date,
                    previous: self.store.newest().map(|r| r.id().to_owned()),
                    dirty: false,
                    changes: vec![format!("change of {commit}")],
                },
                binaries: self.bins.clone(),
                command_link: Some(self.link()),
                fonts: None,
            })
        }
    }

    #[test]
    fn r04_the_store_is_found_where_xdg_says() {
        let env = |pairs: &'static [(&'static str, &'static str)]| {
            move |k: &str| {
                pairs
                    .iter()
                    .find(|(n, _)| *n == k)
                    .map(|(_, v)| (*v).to_owned())
            }
        };
        assert_eq!(
            Store::from_env(env(&[("HOME", "/home/o")])).unwrap().root(),
            Path::new("/home/o/.local/share/livspeil")
        );
        assert_eq!(
            Store::from_env(env(&[("HOME", "/home/o"), ("XDG_DATA_HOME", "/data")]))
                .unwrap()
                .root(),
            Path::new("/data/livspeil")
        );
        assert_eq!(
            Store::from_env(env(&[("HOME", "/home/o"), ("XDG_DATA_HOME", "rel")]))
                .unwrap()
                .root(),
            Path::new("/home/o/.local/share/livspeil")
        );
        assert_eq!(Store::from_env(env(&[("HOME", "rel")])), None);
        assert_eq!(
            command_link(env(&[("HOME", "/home/o")])).unwrap(),
            Path::new("/home/o/.local/bin/livspeil")
        );
        assert_eq!(command_link(env(&[])), None);
    }

    #[test]
    fn r05_install_the_first_becomes_current_later_ones_do_not() {
        let f = Fx::new("r05");
        let first = f.install("21:40", "6472ce2a").unwrap();
        assert_eq!(first.release.id(), "20261205-2140-6472ce2");
        assert!(first.made_current);
        assert_eq!(first.link, LinkOutcome::Made(f.link()));
        assert_eq!(f.store.current().as_deref(), Some("20261205-2140-6472ce2"));
        // The programs, the manifest and the link through `current`.
        let dir = &first.release.dir;
        assert_eq!(
            fs::read_to_string(dir.join("bin").join(LIVE)).unwrap(),
            "#!/bin/sh\necho livspeil-live\n"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(dir.join("bin").join(COMMAND))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o755);
        }
        assert_eq!(
            Manifest::read(&dir.join(MANIFEST_FILE)).unwrap(),
            first.release.manifest
        );
        assert_eq!(
            fs::read_to_string(f.link()).unwrap(),
            "#!/bin/sh\necho livspeil\n"
        );
        assert_eq!(
            fs::read_link(f.store.root().join(CURRENT_LINK)).unwrap(),
            Path::new("releases/20261205-2140-6472ce2")
        );
        assert_eq!(
            fs::read_to_string(f.store.newest_file()).unwrap(),
            "20261205-2140-6472ce2\n"
        );

        let second = f.install("22:05", "1234abcd").unwrap();
        assert!(!second.made_current);
        assert_eq!(second.link, LinkOutcome::Kept(f.link()));
        assert_eq!(
            second.release.manifest.previous.as_deref(),
            Some("20261205-2140-6472ce2")
        );
        assert_eq!(f.store.current().as_deref(), Some("20261205-2140-6472ce2"));
        assert_eq!(
            fs::read_to_string(f.store.newest_file()).unwrap(),
            "20261205-2205-1234abc\n"
        );
        // No temporary folder or link is left behind.
        let left: Vec<String> = fs::read_dir(f.store.root().join(RELEASES_DIR))
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|n| n.starts_with('.'))
            .collect();
        assert!(left.is_empty(), "{left:?}");
    }

    #[test]
    fn r06_install_is_whole_or_absent() {
        let f = Fx::new("r06");
        f.install("21:40", "6472ce2a").unwrap();
        // The same id again is refused, and free_id finds another.
        let id = "20261205-2140-6472ce2";
        let again = f.store.install(Install {
            manifest: f.store.release(id).unwrap().manifest,
            binaries: f.bins.clone(),
            command_link: None,
            fonts: None,
        });
        assert!(matches!(again, Err(ReleaseError::Exists(_))), "{again:?}");
        assert_eq!(f.store.free_id(id), format!("{id}-2"));
        assert_eq!(
            f.install("21:40", "6472ce2a").unwrap().release.id(),
            format!("{id}-2")
        );
        // A missing program: nothing is written.
        let mut bins = f.bins.clone();
        bins.push(f.t.0.join("target").join("nope"));
        let before = f.store.releases().len();
        let missing = f.store.install(Install {
            manifest: Manifest {
                id: "20261205-2300-abcdef0".into(),
                ..f.store.release(id).unwrap().manifest
            },
            binaries: bins,
            command_link: None,
            fonts: None,
        });
        assert!(matches!(missing, Err(ReleaseError::MissingBinary(_))));
        assert_eq!(f.store.releases().len(), before);
        // A half-made release (a crash mid-copy) is hidden and is no
        // release; nor is a folder without a manifest, with a broken one,
        // or one that names another id.
        let releases = f.store.root().join(RELEASES_DIR);
        fs::create_dir_all(releases.join(".install-x-1/bin")).unwrap();
        fs::create_dir_all(releases.join("20261206-0000-aaaaaaa")).unwrap();
        fs::create_dir_all(releases.join("20261206-0001-bbbbbbb")).unwrap();
        fs::write(
            releases.join("20261206-0001-bbbbbbb").join(MANIFEST_FILE),
            "id = [",
        )
        .unwrap();
        fs::create_dir_all(releases.join("20261206-0002-ccccccc")).unwrap();
        fs::write(
            releases.join("20261206-0002-ccccccc").join(MANIFEST_FILE),
            f.store.release(id).unwrap().manifest.to_toml(),
        )
        .unwrap();
        let ids: Vec<String> = f
            .store
            .releases()
            .iter()
            .map(|r| r.id().to_owned())
            .collect();
        assert_eq!(ids, [id.to_owned(), format!("{id}-2")]);
    }

    #[test]
    fn r06b_invalid_manifest_is_refused_before_store_mutation() {
        let f = Fx::new("r06b");
        let id = "20261206-0003-abcdef0";
        let result = f.store.install(Install {
            manifest: Manifest {
                id: id.into(),
                commit: "not-a-commit".into(),
                version: None,
                name: None,
                candidate: None,
                source: None,
                tag: None,
                date: "2026-12-06T00:03:00+04:00".into(),
                previous: None,
                dirty: false,
                changes: Vec::new(),
            },
            binaries: f.bins.clone(),
            command_link: None,
            fonts: None,
        });
        assert!(matches!(result, Err(ReleaseError::Manifest { .. })));
        assert!(f.store.release(id).is_none());
        assert!(!f.store.root().join(RELEASES_DIR).exists());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn r06d_dead_install_staging_is_recovered_without_crossing_a_live_owner() {
        let f = Fx::new("r06d");
        let id = "20261206-0004-abcdef0";
        let releases = f.store.releases_dir();
        fs::create_dir_all(&releases).unwrap();
        let stale = releases.join(format!(".install-{id}-{}-0", u32::MAX));
        fs::create_dir(&stale).unwrap();
        assert_eq!(f.store.free_id(id), id);

        let live = releases.join(format!(".install-{id}-{}-1", std::process::id()));
        fs::create_dir(&live).unwrap();
        assert_eq!(f.store.free_id(id), format!("{id}-2"));

        let installed = f.store.install(Install {
            manifest: Manifest {
                id: id.into(),
                commit: "abcdef01".into(),
                version: None,
                name: None,
                candidate: None,
                source: None,
                tag: None,
                date: "2026-12-06T00:04:00+04:00".into(),
                previous: None,
                dirty: false,
                changes: Vec::new(),
            },
            binaries: f.bins.clone(),
            command_link: None,
            fonts: None,
        });
        assert!(installed.is_ok(), "{installed:?}");
        assert!(!stale.exists(), "dead staging was not reclaimed");
        assert!(live.exists(), "live staging was reclaimed");
    }

    #[test]
    fn r06e_an_interrupted_newest_publication_is_resumed() {
        let f = Fx::new("r06e");
        let installed = f.install("00:05", "abcdef01").unwrap();
        let id = installed.release.id().to_owned();
        fs::remove_file(f.store.newest_file()).unwrap();
        fs::remove_file(f.store.root().join(CURRENT_LINK)).unwrap();
        fs::remove_file(f.link()).unwrap();

        let resumed = f.store.install(Install {
            manifest: installed.release.manifest,
            binaries: f.bins.clone(),
            command_link: Some(f.link()),
            fonts: None,
        });
        let resumed = resumed.expect("interrupted publication should resume");
        assert_eq!(resumed.release.id(), id);
        assert!(resumed.made_current);
        assert!(matches!(resumed.link, LinkOutcome::Made(_)));
        assert_eq!(f.store.current().as_deref(), Some(id.as_str()));
        assert_eq!(
            fs::read_to_string(f.store.newest_file()).unwrap(),
            format!("{id}\n")
        );
    }

    #[test]
    fn r06f_a_missing_current_is_recovered_for_the_newest_release() {
        let f = Fx::new("r06f");
        f.install("00:05", "abcdef01").unwrap();
        let newest = f.install("00:06", "abcdef02").unwrap().release;
        fs::remove_file(f.store.root().join(CURRENT_LINK)).unwrap();

        let resumed = f.store.install(Install {
            manifest: newest.manifest.clone(),
            binaries: f.bins.clone(),
            command_link: Some(f.link()),
            fonts: None,
        });
        assert!(
            resumed.is_ok(),
            "missing current should be recovered: {resumed:?}"
        );
        assert_eq!(f.store.current().as_deref(), Some(newest.id()));
    }

    #[cfg(unix)]
    #[test]
    fn r06g_command_link_failure_after_publication_is_resumed() {
        use std::os::unix::fs::PermissionsExt;

        let f = Fx::new("r06g");
        let link = f.t.0.join("command-bin").join(COMMAND);
        fs::create_dir_all(link.parent().unwrap()).unwrap();
        fs::set_permissions(link.parent().unwrap(), fs::Permissions::from_mode(0o555)).unwrap();
        let plan = Install {
            manifest: Manifest {
                id: "20261206-0007-abcdef0".into(),
                commit: "abcdef01".into(),
                version: None,
                name: None,
                candidate: None,
                source: None,
                tag: None,
                date: "2026-12-06T00:07:00+04:00".into(),
                previous: None,
                dirty: false,
                changes: vec!["publication recovery".into()],
            },
            binaries: f.bins.clone(),
            command_link: Some(link.clone()),
            fonts: None,
        };
        let failed = f.store.install(plan.clone());
        assert!(failed.is_err(), "link publication unexpectedly succeeded");
        assert!(f.store.release(&plan.manifest.id).is_some());
        assert_eq!(
            f.store.current().as_deref(),
            Some(plan.manifest.id.as_str())
        );
        assert_eq!(
            f.store.newest().map(|release| release.id().to_owned()),
            Some(plan.manifest.id.clone())
        );

        fs::set_permissions(link.parent().unwrap(), fs::Permissions::from_mode(0o755)).unwrap();
        let resumed = f.store.install(plan).expect("publication should resume");
        assert_eq!(resumed.release.id(), "20261206-0007-abcdef0");
        assert!(matches!(resumed.link, LinkOutcome::Made(path) if path == link));
        assert!(link.is_symlink());
    }

    #[test]
    fn r06c_concurrent_same_id_installs_have_independent_staging() {
        let f = Fx::new("r06c");
        let id = "20261206-0010-abcdef0";
        let start = Arc::new(Barrier::new(3));
        let plan = |commit: &str| Install {
            manifest: Manifest {
                id: id.into(),
                commit: commit.into(),
                version: None,
                name: None,
                candidate: None,
                source: None,
                tag: None,
                date: "2026-12-06T00:10:00+04:00".into(),
                previous: None,
                dirty: false,
                changes: vec![commit.into()],
            },
            binaries: f.bins.clone(),
            command_link: None,
            fonts: None,
        };
        let a_store = f.store.clone();
        let b_store = f.store.clone();
        let a_start = Arc::clone(&start);
        let b_start = Arc::clone(&start);
        let (a, b) = thread::scope(|scope| {
            let a = scope.spawn(|| {
                a_start.wait();
                a_store.install(plan("aaaaaaa1"))
            });
            let b = scope.spawn(|| {
                b_start.wait();
                b_store.install(plan("bbbbbbb1"))
            });
            start.wait();
            (a.join().unwrap(), b.join().unwrap())
        });

        assert_eq!(
            usize::from(a.is_ok()) + usize::from(b.is_ok()),
            1,
            "a={a:?}, b={b:?}"
        );
        assert_eq!(
            usize::from(matches!(a, Err(ReleaseError::Exists(_))))
                + usize::from(matches!(b, Err(ReleaseError::Exists(_)))),
            1,
            "a={a:?}, b={b:?}"
        );
        assert!(f.store.release(id).is_some());
        assert_eq!(f.store.current().as_deref(), Some(id));
        let leftovers: Vec<_> = fs::read_dir(f.store.releases_dir())
            .unwrap()
            .filter_map(Result::ok)
            .filter(|entry| entry.file_name().to_string_lossy().starts_with(".install-"))
            .collect();
        assert!(leftovers.is_empty(), "{leftovers:?}");

        let switching = Fx::new("r06c-switch");
        let first = switching.install("00:11", "aaaaaaa1").unwrap().release;
        let second = switching.install("00:12", "bbbbbbb1").unwrap().release;
        let start = Arc::new(Barrier::new(3));
        let a_store = switching.store.clone();
        let b_store = switching.store.clone();
        let a_start = Arc::clone(&start);
        let b_start = Arc::clone(&start);
        thread::scope(|scope| {
            let a = scope.spawn(|| {
                a_start.wait();
                a_store.make_current(first.id())
            });
            let b = scope.spawn(|| {
                b_start.wait();
                b_store.make_current(second.id())
            });
            start.wait();
            assert!(a.join().unwrap().is_ok());
            assert!(b.join().unwrap().is_ok());
        });
        assert!(matches!(
            switching.store.current().as_deref(),
            Some(id) if id == first.id() || id == second.id()
        ));
        let current_tmp = switching
            .store
            .root()
            .read_dir()
            .unwrap()
            .filter_map(Result::ok)
            .filter(|entry| entry.file_name().to_string_lossy().starts_with(".current-"))
            .collect::<Vec<_>>();
        assert!(current_tmp.is_empty(), "{current_tmp:?}");

        let publishing = Fx::new("r06c-publish");
        let plan = |id: &str, date: &str, commit: &str| Install {
            manifest: Manifest {
                id: id.into(),
                commit: commit.into(),
                version: None,
                name: None,
                candidate: None,
                source: None,
                tag: None,
                date: date.into(),
                previous: None,
                dirty: false,
                changes: vec![commit.into()],
            },
            binaries: publishing.bins.clone(),
            command_link: None,
            fonts: None,
        };
        let start = Arc::new(Barrier::new(3));
        let a_store = publishing.store.clone();
        let b_store = publishing.store.clone();
        let a_start = Arc::clone(&start);
        let b_start = Arc::clone(&start);
        let (a, b) = thread::scope(|scope| {
            let a = scope.spawn(|| {
                a_start.wait();
                a_store.install(plan(
                    "20261206-0020-aaaaaaa",
                    "2026-12-06T00:20:00+04:00",
                    "aaaaaaa1",
                ))
            });
            let b = scope.spawn(|| {
                b_start.wait();
                b_store.install(plan(
                    "20261206-0021-bbbbbbb",
                    "2026-12-06T00:21:00+04:00",
                    "bbbbbbb1",
                ))
            });
            start.wait();
            (a.join().unwrap(), b.join().unwrap())
        });
        assert!(a.is_ok(), "{a:?}");
        assert!(b.is_ok(), "{b:?}");
        assert_eq!(
            publishing
                .store
                .newest()
                .map(|release| release.id().to_owned()),
            Some("20261206-0021-bbbbbbb".to_owned())
        );
        assert_eq!(
            fs::read_to_string(publishing.store.newest_file()).unwrap(),
            "20261206-0021-bbbbbbb\n"
        );

        // The command-link decision is part of the publication critical
        // section. Both installers may request the same link, but the
        // second must observe the first install's store-owned link and keep
        // it instead of failing after its release was renamed into place.
        let linked = Fx::new("r06c-link");
        let link = linked.link();
        let plan = |id: &str, date: &str, commit: &str| Install {
            manifest: Manifest {
                id: id.into(),
                commit: commit.into(),
                version: None,
                name: None,
                candidate: None,
                source: None,
                tag: None,
                date: date.into(),
                previous: None,
                dirty: false,
                changes: vec![commit.into()],
            },
            binaries: linked.bins.clone(),
            command_link: Some(link.clone()),
            fonts: None,
        };
        let start = Arc::new(Barrier::new(3));
        let a_store = linked.store.clone();
        let b_store = linked.store.clone();
        let a_start = Arc::clone(&start);
        let b_start = Arc::clone(&start);
        let (a, b) = thread::scope(|scope| {
            let a = scope.spawn(|| {
                a_start.wait();
                a_store.install(plan(
                    "20261206-0030-aaaaaaa",
                    "2026-12-06T00:30:00+04:00",
                    "aaaaaaa1",
                ))
            });
            let b = scope.spawn(|| {
                b_start.wait();
                b_store.install(plan(
                    "20261206-0031-bbbbbbb",
                    "2026-12-06T00:31:00+04:00",
                    "bbbbbbb1",
                ))
            });
            start.wait();
            (a.join().unwrap(), b.join().unwrap())
        });
        assert!(a.is_ok(), "{a:?}");
        assert!(b.is_ok(), "{b:?}");
        assert!(
            matches!(
                a,
                Ok(Installed {
                    link: LinkOutcome::Made(_),
                    ..
                })
            ) || matches!(
                b,
                Ok(Installed {
                    link: LinkOutcome::Made(_),
                    ..
                })
            )
        );
        assert!(
            matches!(
                a,
                Ok(Installed {
                    link: LinkOutcome::Kept(_),
                    ..
                })
            ) || matches!(
                b,
                Ok(Installed {
                    link: LinkOutcome::Kept(_),
                    ..
                })
            )
        );
        assert_eq!(
            fs::read_to_string(link).unwrap(),
            "#!/bin/sh\necho livspeil\n"
        );
    }

    #[test]
    fn r07_the_command_link_never_replaces_a_file() {
        let f = Fx::new("r07");
        let link = f.link();
        fs::create_dir_all(link.parent().unwrap()).unwrap();
        // A real file: refused before anything is written, and kept.
        fs::write(&link, "the owner's own livspeil").unwrap();
        let refused = f.install("21:40", "6472ce2a");
        let Err(ReleaseError::Refused { path, why }) = refused else {
            panic!("{refused:?}");
        };
        assert_eq!(path, link);
        assert!(why.contains("not a link into the release store"), "{why}");
        assert_eq!(
            fs::read_to_string(&link).unwrap(),
            "the owner's own livspeil"
        );
        assert!(f.store.releases().is_empty());
        assert!(!f.store.root().join(RELEASES_DIR).exists());
        // A link elsewhere: refused too.
        fs::remove_file(&link).unwrap();
        symlink(Path::new("/usr/bin/true"), &link).unwrap();
        let refused = f.install("21:40", "6472ce2a");
        assert!(
            matches!(&refused, Err(ReleaseError::Refused { why, .. }) if why.contains("outside")),
            "{refused:?}"
        );
        assert_eq!(fs::read_link(&link).unwrap(), Path::new("/usr/bin/true"));
        // A link into the store (even a relative one) is kept as it is.
        fs::remove_file(&link).unwrap();
        let relative = Path::new("../share/livspeil/current/bin/livspeil");
        symlink(relative, &link).unwrap();
        let ok = f.install("21:40", "6472ce2a").unwrap();
        assert_eq!(ok.link, LinkOutcome::Kept(link.clone()));
        assert_eq!(fs::read_link(&link).unwrap(), relative);
        // Without a command link, none is made.
        let t = Fx::new("r07b");
        let plain = t
            .store
            .install(Install {
                manifest: ok.release.manifest.clone(),
                binaries: t.bins.clone(),
                command_link: None,
                fonts: None,
            })
            .unwrap();
        assert_eq!(plain.link, LinkOutcome::NotMade);
        assert!(!t.link().exists());
    }

    #[test]
    fn r08_switching_update_and_rollback() {
        let f = Fx::new("r08");
        assert!(matches!(f.store.update(), Err(ReleaseError::NoReleases)));
        assert!(matches!(f.store.rollback(), Err(ReleaseError::NoCurrent)));
        let a = f.install("10:00", "aaaaaaa1").unwrap().release;
        let b = f.install("11:00", "bbbbbbb1").unwrap().release;
        let c = f.install("12:00", "ccccccc1").unwrap().release;
        assert_eq!(f.store.current().as_deref(), Some(a.id()));
        assert!(matches!(f.store.rollback(), Err(ReleaseError::Oldest(_))));

        let up = f.store.update().unwrap();
        assert_eq!(up.from.as_deref(), Some(a.id()));
        assert_eq!(up.to, c.id());
        assert!(up.changed());
        assert!(!f.store.update().unwrap().changed());

        let back = f.store.rollback().unwrap();
        assert_eq!(
            (back.from.as_deref(), back.to.as_str()),
            (Some(c.id()), b.id())
        );
        assert_eq!(f.store.skipped(), [c.id()]);
        // The command link follows `current`.
        assert_eq!(
            fs::canonicalize(f.link()).unwrap(),
            fs::canonicalize(b.bin(COMMAND)).unwrap()
        );
        let back = f.store.rollback().unwrap();
        assert_eq!(back.to, a.id());
        assert_eq!(f.store.skipped(), [c.id(), b.id()]);

        // make_current takes one out of the skipped ones.
        f.store.make_current(b.id()).unwrap();
        assert_eq!(f.store.skipped(), [c.id()]);
        assert!(matches!(
            f.store.make_current("20990101-0000-0000000"),
            Err(ReleaseError::Unknown(_))
        ));
        assert!(matches!(
            f.store.make_current("../x"),
            Err(ReleaseError::BadId(_))
        ));
        // A `current` that is not a link is refused, and left.
        let t = Fx::new("r08b");
        let r = t.install("10:00", "aaaaaaa1").unwrap().release;
        let current = t.store.root().join(CURRENT_LINK);
        fs::remove_file(&current).unwrap();
        fs::create_dir(&current).unwrap();
        assert_eq!(t.store.current(), None);
        assert!(matches!(
            t.store.make_current(r.id()),
            Err(ReleaseError::Refused { .. })
        ));
        assert!(current.is_dir());

        // A link whose spelling resembles a release path but escapes the
        // store is not considered current.
        let outside = t.store.root().join("outside/releases");
        fs::create_dir_all(&outside).unwrap();
        let escaped = outside.join(r.id());
        fs::create_dir_all(&escaped).unwrap();
        fs::copy(r.dir.join(MANIFEST_FILE), escaped.join(MANIFEST_FILE)).unwrap();
        fs::remove_dir(&current).unwrap();
        symlink(
            Path::new("../outside/releases").join(r.id()).as_path(),
            &current,
        )
        .unwrap();
        assert_eq!(t.store.current(), None);
    }

    #[test]
    fn r08c_rollback_records_intent_before_switching_current() {
        let f = Fx::new("r08c");
        let first = f.install("10:00", "aaaaaaa1").unwrap().release;
        let second = f.install("11:00", "bbbbbbb1").unwrap().release;
        f.store.make_current(second.id()).unwrap();
        let skipped = f.store.root().join(SKIPPED_FILE);
        fs::create_dir(&skipped).unwrap();

        let failed = f.store.rollback();
        assert!(
            matches!(failed, Err(ReleaseError::Refused { .. })),
            "{failed:?}"
        );
        assert_eq!(f.store.current().as_deref(), Some(second.id()));

        fs::remove_dir(&skipped).unwrap();
        let switched = f.store.rollback().unwrap();
        assert_eq!(switched.from.as_deref(), Some(second.id()));
        assert_eq!(switched.to, first.id());
        assert_eq!(f.store.skipped(), [second.id()]);
    }

    #[test]
    fn r08d_rollback_reconciles_a_committed_intent_on_retry() {
        let f = Fx::new("r08d");
        let first = f.install("10:00", "aaaaaaa1").unwrap().release;
        let second = f.install("11:00", "bbbbbbb1").unwrap().release;
        f.store.make_current(second.id()).unwrap();

        // This is the durable state after the current-link rename succeeded
        // but before the process could clear its rollback intent.
        f.store.set_skipped(&[second.id().to_owned()]).unwrap();
        f.store
            .set_rollback_intent(second.id(), first.id())
            .unwrap();
        f.store.set_current(first.id()).unwrap();

        let recovered = f.store.rollback().unwrap();
        assert_eq!(recovered.from.as_deref(), Some(second.id()));
        assert_eq!(recovered.to, first.id());
        assert_eq!(f.store.current().as_deref(), Some(first.id()));
        assert!(!f.store.rollback_intent_path().exists());
        assert!(matches!(
            f.store.rollback(),
            Err(ReleaseError::Oldest(id)) if id == first.id()
        ));
    }

    #[test]
    fn r08e_directory_sync_failure_after_switch_is_recovered() {
        let f = Fx::new("r08e");
        let first = f.install("10:00", "aaaaaaa1").unwrap().release;
        let second = f.install("11:00", "bbbbbbb1").unwrap().release;
        f.store.make_current(second.id()).unwrap();

        // `current` has already been renamed when its parent-directory sync
        // fails. The durable intent and skipped record must let the next
        // invocation reconcile that committed switch rather than rolling
        // back a second time.
        fail_next_sync_parent(&f.store.root().join(CURRENT_LINK));
        let failed = f.store.rollback();
        assert!(
            matches!(&failed, Err(ReleaseError::Io { path, .. }) if path == f.store.root()),
            "{failed:?}"
        );
        assert_eq!(f.store.current().as_deref(), Some(first.id()));
        assert_eq!(f.store.skipped(), [second.id()]);
        assert!(f.store.rollback_intent_path().exists());

        let recovered = f.store.rollback().unwrap();
        assert_eq!(recovered.from.as_deref(), Some(second.id()));
        assert_eq!(recovered.to, first.id());
        assert!(!f.store.rollback_intent_path().exists());
        assert!(matches!(
            f.store.rollback(),
            Err(ReleaseError::Oldest(id)) if id == first.id()
        ));
    }

    #[test]
    fn r09_listing_and_offers() {
        let f = Fx::new("r09");
        assert!(f.store.releases().is_empty());
        // Installed out of order: listed by when they were built.
        let late = f.install("23:00", "ccccccc1").unwrap().release;
        let early = f.install("09:00", "aaaaaaa1").unwrap().release;
        let mid = f.install("12:00", "bbbbbbb1").unwrap().release;
        let ids: Vec<String> = f
            .store
            .releases()
            .iter()
            .map(|r| r.id().to_owned())
            .collect();
        assert_eq!(ids, [early.id(), mid.id(), late.id()]);
        assert_eq!(f.store.newest().unwrap().id(), late.id());
        assert_eq!(
            fs::read_to_string(f.store.newest_file()).unwrap().trim(),
            late.id()
        );
        // Offers: the newest built after the running one.
        assert_eq!(f.store.offer(&early).unwrap().id(), late.id());
        assert_eq!(f.store.offer(&late), None);
        // Not one rollback left.
        f.store.make_current(late.id()).unwrap();
        f.store.rollback().unwrap();
        assert_eq!(f.store.offer(&early).unwrap().id(), mid.id());
        assert_eq!(f.store.offer(&mid), None);
        // The release of a program in the store, and none for one outside.
        let (store, release) = Store::of_executable(&mid.bin(LIVE)).unwrap();
        assert_eq!(release, f.store.release(mid.id()).unwrap());
        assert_eq!(
            fs::canonicalize(store.root()).unwrap(),
            fs::canonicalize(f.store.root()).unwrap()
        );
        let through_link = Store::of_executable(&f.link()).unwrap().1;
        assert_eq!(through_link.id(), mid.id());
        assert_eq!(Store::of_executable(&f.bins[1]), None);
        assert_eq!(Store::of_executable(Path::new("/nonexistent/x")), None);
        // Nothing of this store runs.
        assert!(f.store.running_live().is_empty());
    }

    #[test]
    fn normalize_takes_dots_out() {
        assert_eq!(normalize(Path::new("/a/b/../c/./d")), Path::new("/a/c/d"));
    }

    #[test]
    fn atomic_metadata_writes_do_not_follow_a_temp_symlink() {
        let root = Temp::new("atomic");
        let target = root.0.join(NEWEST_FILE);
        let outside = root.0.join("outside");
        fs::write(&outside, "keep").unwrap();
        let temp = atomic_temp_path(&target);
        symlink(Path::new("outside"), &temp).unwrap();

        assert!(write_atomic_at(&target, "replace", &temp).is_err());
        assert_eq!(fs::read_to_string(outside).unwrap(), "keep");
        assert!(!target.exists());
        assert!(fs::symlink_metadata(temp).unwrap().file_type().is_symlink());
    }

    #[test]
    fn temporary_link_cleanup_does_not_hide_parent_path_errors() {
        let root = Temp::new("temporary-link-parent-error");
        let parent = root.0.join("not-a-directory");
        fs::write(&parent, "owner data").unwrap();
        let path = parent.join("temporary-link");

        let error = remove_our_link(&path).expect_err("ENOTDIR must be reported");
        assert!(matches!(error, ReleaseError::Io { path: error_path, .. } if error_path == path));
        assert_eq!(fs::read_to_string(parent).unwrap(), "owner data");
    }

    #[test]
    fn metadata_substitution_is_refused_before_release_publication() {
        let f = Fx::new("metadata-substitution");
        let newest = f.store.newest_file();
        fs::create_dir_all(&newest).unwrap();

        let result = f.install("21:40", "6472ce2a");
        assert!(matches!(result, Err(ReleaseError::Refused { path, .. }) if path == newest));
        assert!(f.store.releases().is_empty());
        assert!(newest.is_dir());

        fs::remove_dir(&newest).unwrap();
        let outside = f.t.0.join("outside-newest");
        fs::write(&outside, "owner data").unwrap();
        symlink(&outside, &newest).unwrap();

        let result = f.install("21:40", "1234abcd");
        assert!(matches!(result, Err(ReleaseError::Refused { path, .. }) if path == newest));
        assert!(f.store.releases().is_empty());
        assert_eq!(fs::read_to_string(outside).unwrap(), "owner data");
    }
}
