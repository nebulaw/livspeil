// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Local releases while Live runs (D93): [`ReleaseMonitor`] notices a
//! newer installed release, and [`check`] offers it.
//!
//! The offer is a sticky toast (it never takes the keyboard from an app):
//! the release by name (D108), how many changes it brings and the newest of them, and two
//! choices. "Restart now" makes it current and calls the host's restart
//! (Live starts again into it with the same arguments); "Later" makes it
//! current, so the next start uses it. Closing the toast decides nothing:
//! the release stays offered for the next start. Each release is offered
//! once while Live runs. Run from the development tree, Live is no release
//! and offers nothing. The host wakes [`check`] when the store's `newest`
//! file changes ([`ReleaseMonitor::newest_file`], watched under
//! [`RELEASES_TAG`]).
//!
//! A session on the seat also records that it started from its release
//! ([`record_session_start`]): only a release someone has used can be
//! approved (D108).

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use livspeil_release::{
    CURRENT_LINK, LIVE, Manifest, Release, ReleaseError, Store, Switch, short_date, utc_now,
};
use livspeil_ui_core::{App, View};
use livspeil_ui_widgets::{Toast, ToastTone, Toasts};

/// The tag the store's `newest` file is watched under.
pub const RELEASES_TAG: &str = "livspeil-releases";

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

    /// The release running.
    #[must_use]
    pub fn running(&self) -> &Manifest {
        &self.running.manifest
    }

    /// The program a restart runs: the current release's `livspeil-live`.
    #[must_use]
    pub fn current_live(&self) -> PathBuf {
        self.store.root().join(CURRENT_LINK).join("bin").join(LIVE)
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

/// Record that a session runs from this program's release, as the evidence
/// `livspeil release approve` asks for. Called once the session's screen is
/// up. It writes on a thread of its own and only logs a failure, so it never
/// delays or ends the session (D97); a development build records nothing.
pub fn record_session_start() {
    let record = || {
        let exe = std::env::current_exe();
        match exe.ok().and_then(|exe| record_start_of(&exe)) {
            Some(Ok(id)) => tracing::info!(release = %id, "session start recorded"),
            Some(Err(e)) => tracing::warn!(error = %e, "session start not recorded"),
            None => {}
        }
    };
    let thread = std::thread::Builder::new().name("livspeil-release".into());
    if let Err(e) = thread.spawn(record) {
        tracing::warn!(error = %e, "session start not recorded");
    }
}

/// Record a start of the release the program at `exe` is part of, if it is
/// part of one; its id.
fn record_start_of(exe: &Path) -> Option<Result<String, ReleaseError>> {
    let (store, release) = Store::of_executable(exe)?;
    let recorded = store.record_start(&release, &utc_now());
    Some(recorded.map(|()| release.manifest.id))
}

/// How a host restarts Live into the current release.
pub type Restart = Rc<dyn Fn(&mut App)>;

/// Offer a newer installed release, if there is one not offered yet, in a
/// sticky toast of `toasts` (see the module docs). `nested`: restarting
/// closes the apps, and the offer says so.
pub fn check(
    app: &mut App,
    toasts: View<Toasts>,
    monitor: &Rc<RefCell<ReleaseMonitor>>,
    nested: bool,
    restart: &Restart,
) {
    let Some(offer) = monitor.borrow_mut().poll() else {
        return;
    };
    let newer = offer.newer;
    let mut text = format!("{} ({})", newer.title(), short_date(&newer.date));
    text.push_str(&match newer.changes.len() {
        0 => ".".to_owned(),
        1 => format!(": {}.", newer.changes[0]),
        n => format!(", {n} changes, the newest: {}.", newer.changes[0]),
    });
    text.push_str(if nested {
        " Restarting closes the apps."
    } else {
        " Later, it starts next time."
    });
    let id = newer.id.clone();
    let (now, later) = (monitor.clone(), monitor.clone());
    let (now_id, later_id) = (id.clone(), id.clone());
    let restart = restart.clone();
    let toast = Toast::new(text)
        .title("Update ready")
        .sticky()
        .action("Restart now", move |app| {
            match now.borrow_mut().select(&now_id) {
                Ok(_) => restart(app),
                Err(e) => failed(app, toasts, &e),
            }
        })
        .action("Later", move |app| {
            if let Err(e) = later.borrow_mut().select(&later_id) {
                failed(app, toasts, &e);
            }
        });
    Toasts::show(toasts, app, toast);
}

/// Say that switching releases failed.
fn failed(app: &mut App, toasts: View<Toasts>, e: &ReleaseError) {
    let toast = Toast::new(e.to_string())
        .title("The release could not be made current")
        .tone(ToastTone::Danger);
    Toasts::show(toasts, app, toast);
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
                version: None,
                name: None,
                candidate: None,
                source: None,
                tag: None,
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

    #[test]
    fn a_sessions_start_is_recorded_in_its_release_only() {
        let root = tempfile::tempdir().unwrap();
        let id = "20261205-1000-aaaaaaaa";
        release(root.path(), id, "2026-12-05T10:00:00+04:00", "aaaaaaaa");
        let exe = root.path().join("releases").join(id).join("bin/livspeil");
        let (store, release) = Store::of_executable(&exe).unwrap();
        assert!(!store.has_started(&release));
        assert_eq!(record_start_of(&exe).unwrap().unwrap(), id);
        assert!(store.has_started(&release));
        // A cargo build, as this test is, is part of no release.
        let own = std::env::current_exe().unwrap();
        assert!(record_start_of(&own).is_none());
    }

    #[test]
    fn a_start_that_cannot_be_recorded_is_an_error_and_not_a_panic() {
        let root = tempfile::tempdir().unwrap();
        let id = "20261205-1000-aaaaaaaa";
        release(root.path(), id, "2026-12-05T10:00:00+04:00", "aaaaaaaa");
        let dir = root.path().join("releases").join(id);
        fs::create_dir(dir.join("started")).unwrap();
        assert!(record_start_of(&dir.join("bin/livspeil")).unwrap().is_err());
    }
}
