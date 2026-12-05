// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Runtime discovery of locally installed Livspeil releases.
//!
//! This module deliberately contains no UI or restart policy. Hosts can call
//! [`ReleaseMonitor::poll`] from their normal event loop and decide how to
//! present the offer and when to restart the process.

use std::path::Path;

use livspeil_release::{Manifest, Release, ReleaseError, Store, Switch};

/// A newer installed release that can be offered to the owner.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReleaseOffer {
    /// The release currently running.
    pub running: Manifest,
    /// The newest eligible installed release.
    pub newer: Manifest,
}

/// One-shot discovery of a newer installed release.
///
/// The monitor is intentionally polling-based. The release store already
/// exposes [`Store::newest_file`], so a host can cheaply gate calls to
/// [`Self::poll`] on a file notification or a timer without coupling this
/// policy object to a particular event backend.
#[derive(Clone, Debug)]
pub struct ReleaseMonitor {
    store: Store,
    running: Release,
    offered: Option<String>,
}

impl ReleaseMonitor {
    /// Create a monitor for a process installed in the local release store.
    ///
    /// Development-tree executables are deliberately ignored: they are not
    /// managed by the release store and should never prompt for an update.
    #[must_use]
    pub fn for_executable(executable: &Path) -> Option<Self> {
        let (store, running) = Store::of_executable(executable)?;
        Some(Self {
            store,
            running,
            offered: None,
        })
    }

    /// The store file a host may watch to wake a poll.
    #[must_use]
    pub fn newest_file(&self) -> std::path::PathBuf {
        self.store.newest_file()
    }

    /// Find the newest eligible release once.
    ///
    /// Repeated polls do not return the same offer. A host should call
    /// [`Self::select`] after the owner accepts it, then arrange a restart.
    #[must_use]
    pub fn poll(&mut self) -> Option<ReleaseOffer> {
        let newer = self.store.offer(&self.running)?;
        if self.offered.as_deref() == Some(newer.id()) {
            return None;
        }
        self.offered = Some(newer.id().to_owned());
        Some(ReleaseOffer {
            running: self.running.manifest.clone(),
            newer: newer.manifest,
        })
    }

    /// Select an offered release, making it current atomically.
    ///
    /// The running process is not restarted by this method. The host owns
    /// that lifecycle decision and should restart only after this succeeds.
    pub fn select(&mut self, id: &str) -> Result<Switch, ReleaseError> {
        let switch = self.store.make_current(id)?;
        self.offered = Some(id.to_owned());
        Ok(switch)
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    fn release(root: &Path, id: &str, date: &str, commit: &str) {
        let dir = root.join("releases").join(id);
        fs::create_dir_all(dir.join("bin")).unwrap();
        fs::write(
            dir.join("manifest.toml"),
            Manifest {
                id: id.into(),
                commit: commit.into(),
                date: date.into(),
                previous: None,
                dirty: false,
                changes: Vec::new(),
            }
            .to_toml(),
        )
        .unwrap();
        fs::write(dir.join("bin/livspeil"), "development placeholder").unwrap();
    }

    #[test]
    fn discovers_each_new_release_once() {
        let root = tempfile::tempdir().unwrap();
        let old = "20261205-1000-aaaaaaaa";
        let new = "20261205-1100-bbbbbbbb";
        release(root.path(), old, "2026-12-05T10:00:00+04:00", "aaaaaaaa");
        release(root.path(), new, "2026-12-05T11:00:00+04:00", "bbbbbbbb");

        let executable = root.path().join("releases").join(old).join("bin/livspeil");
        let mut monitor = ReleaseMonitor::for_executable(&executable).unwrap();
        assert_eq!(monitor.poll().unwrap().newer.id, new);
        assert!(monitor.poll().is_none());
    }

    #[test]
    fn selection_switches_current_and_stays_one_shot() {
        let root = tempfile::tempdir().unwrap();
        let old = "20261205-1000-aaaaaaaa";
        let new = "20261205-1100-bbbbbbbb";
        release(root.path(), old, "2026-12-05T10:00:00+04:00", "aaaaaaaa");
        release(root.path(), new, "2026-12-05T11:00:00+04:00", "bbbbbbbb");

        let executable = root.path().join("releases").join(old).join("bin/livspeil");
        let mut monitor = ReleaseMonitor::for_executable(&executable).unwrap();
        let switch = monitor.select(new).unwrap();
        assert!(switch.changed());
        assert_eq!(switch.to, new);
        assert!(monitor.poll().is_none());
    }
}
