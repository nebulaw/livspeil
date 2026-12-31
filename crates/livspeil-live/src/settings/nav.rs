// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Where the Settings app is: the pane shown, the way back and forward, the
//! search typed, the row lit, and whether the keys are shown. The pane seen
//! last is kept in a small state file, so the app opens on it.

use std::path::{Path, PathBuf};

use livspeil_settings::{PANES, Pane, pane};

/// The pane the app opens on the first time.
const FIRST: &str = "appearance";

/// The largest state file read.
const MAX_STATE: u64 = 4 * 1024;

/// Where the Settings app is.
#[derive(Debug)]
pub(super) struct Nav {
    /// The pane shown when nothing is searched.
    pane: &'static Pane,
    /// The panes seen, in order, and which of them is shown.
    history: Vec<&'static Pane>,
    at: usize,
    /// What is searched.
    query: String,
    /// The setting whose row is lit for a moment.
    flash: Option<&'static str>,
    /// Option is held: each row shows its key, default and plan id.
    show_keys: bool,
    /// Where the pane seen last is kept.
    state: Option<PathBuf>,
}

impl Nav {
    /// On the pane seen last, as the file at `state` keeps it.
    pub(super) fn open(state: Option<PathBuf>) -> Self {
        let last = state.as_deref().and_then(last_pane);
        let first = last.or_else(|| pane(FIRST)).unwrap_or(&PANES[0]);
        Nav {
            pane: first,
            history: vec![first],
            at: 0,
            query: String::new(),
            flash: None,
            show_keys: false,
            state,
        }
    }

    pub(super) fn pane(&self) -> &'static Pane {
        self.pane
    }

    pub(super) fn query(&self) -> &str {
        &self.query
    }

    /// Something is searched: the results are shown instead of a pane.
    pub(super) fn searching(&self) -> bool {
        !self.query.trim().is_empty()
    }

    /// The window's title: the pane's name, or Search.
    pub(super) fn title(&self) -> &'static str {
        if self.searching() {
            "Search"
        } else {
            self.pane.label
        }
    }

    pub(super) fn flash(&self) -> Option<&'static str> {
        self.flash
    }

    pub(super) fn show_keys(&self) -> bool {
        self.show_keys
    }

    pub(super) fn set_query(&mut self, query: &str) {
        query.clone_into(&mut self.query);
    }

    pub(super) fn set_show_keys(&mut self, on: bool) {
        self.show_keys = on;
    }

    pub(super) fn set_flash(&mut self, key: Option<&'static str>) {
        self.flash = key;
    }

    /// Show `pane`, with the row of `flash` lit; what was searched is done.
    pub(super) fn go(&mut self, pane: &'static Pane, flash: Option<&'static str>) {
        self.history.truncate(self.at + 1);
        if self.history.last().is_none_or(|p| p.id != pane.id) {
            self.history.push(pane);
        }
        self.at = self.history.len() - 1;
        self.query.clear();
        self.flash = flash;
        self.show(pane);
    }

    pub(super) fn can_go_back(&self) -> bool {
        self.at > 0
    }

    pub(super) fn can_go_forward(&self) -> bool {
        self.at + 1 < self.history.len()
    }

    /// Show the pane seen before, and whether there was one.
    pub(super) fn back(&mut self) -> bool {
        self.step(self.can_go_back(), -1)
    }

    /// Show the pane left by going back, and whether there was one.
    pub(super) fn forward(&mut self) -> bool {
        self.step(self.can_go_forward(), 1)
    }

    fn step(&mut self, can: bool, by: isize) -> bool {
        if !can {
            return false;
        }
        self.at = self.at.saturating_add_signed(by);
        self.query.clear();
        self.flash = None;
        self.show(self.history[self.at]);
        true
    }

    fn show(&mut self, pane: &'static Pane) {
        self.pane = pane;
        if let Some(path) = &self.state {
            keep_pane(path, pane);
        }
    }
}

/// The pane kept in the state file at `path`, if it is one.
fn last_pane(path: &Path) -> Option<&'static Pane> {
    let text = livspeil_state_file::read_bounded(path, MAX_STATE)?;
    let table: toml::Table = text.parse().ok()?;
    pane(table.get("pane")?.as_str()?)
}

/// Keep `pane` as the one seen last; a file that cannot be written is only
/// said in the log.
fn keep_pane(path: &Path, pane: &Pane) {
    let text = format!(
        "# The pane the Settings app opened on last.\npane = \"{}\"\n",
        pane.id
    );
    let written = path
        .parent()
        .map_or(Ok(()), std::fs::create_dir_all)
        .and_then(|()| livspeil_state_file::write_atomically(path, &text));
    if let Err(error) = written {
        tracing::warn!(path = %path.display(), %error, "the pane seen last is not kept");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn back_and_forward_walk_the_panes_seen_and_the_last_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("livspeil/settings.toml");
        let mut nav = Nav::open(Some(path.clone()));
        assert_eq!(nav.pane().id, FIRST);
        nav.go(pane("motion").unwrap(), None);
        nav.go(pane("keyboard").unwrap(), Some("keys.shortcuts"));
        assert_eq!(nav.flash(), Some("keys.shortcuts"));
        assert!(nav.back() && nav.pane().id == "motion" && nav.flash().is_none());
        assert!(nav.forward() && nav.pane().id == "keyboard" && !nav.forward());
        nav.set_query("scale");
        assert_eq!(nav.title(), "Search");
        assert!(nav.back() && !nav.searching());
        assert_eq!(Nav::open(Some(path)).pane().id, "motion");
    }
}
