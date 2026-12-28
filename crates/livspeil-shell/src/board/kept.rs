// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The apps kept in the dock.

use std::path::PathBuf;

use crate::id_list::{Full, IdList, Kind};

const KIND: Kind = Kind {
    key: "apps",
    about: "Apps kept in the dock, from left to right.",
    most: 128,
    full: Full::Refuse,
};

/// The apps kept in the dock, in a file between runs. One that is not
/// installed stays in the list and is not shown: it may be back.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Kept(IdList);

impl Default for Kept {
    fn default() -> Self {
        Kept::new(Vec::new())
    }
}

impl Kept {
    /// These apps, in memory only.
    #[must_use]
    pub fn new(ids: Vec<String>) -> Self {
        Kept(IdList::new(KIND, ids))
    }

    /// The apps kept in the file at `path` (see [`kept_path`]); changes are
    /// written back to it.
    #[must_use]
    pub fn load(path: PathBuf) -> Self {
        Kept(IdList::load(KIND, path))
    }

    /// The desktop file ids, from left to right.
    #[must_use]
    pub fn ids(&self) -> &[String] {
        self.0.ids()
    }

    /// Keep `id` before `next`, or at the end: by its neighbour, as there may
    /// be apps in between that are not shown.
    pub(crate) fn put(&mut self, id: &str, next: Option<&str>) {
        self.0.read_again();
        let others = self.ids().iter().filter(|i| *i != id);
        let at = next.and_then(|next| others.clone().position(|i| i == next));
        let at = at.unwrap_or(others.count());
        self.0.put(id, at);
    }

    pub(crate) fn remove(&mut self, id: &str) {
        self.0.remove(id);
    }
}

/// Where the kept apps are: `livspeil/dock.toml` under `$XDG_STATE_HOME`
/// (default `~/.local/state`). `env` reads an environment variable.
pub fn kept_path(env: impl Fn(&str) -> Option<String>) -> Option<PathBuf> {
    livspeil_state_file::state_path(env, "dock.toml")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Another Live has the same file.
    #[test]
    fn an_app_goes_beside_its_neighbour_in_what_the_file_has_now() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("dock.toml");
        let mut kept = Kept::load(path.clone());
        kept.put("a", None);
        kept.put("b", None);
        let mut other = Kept::load(path);
        other.put("x", Some("a"));
        kept.put("c", None);
        kept.put("d", Some("a"));
        assert_eq!(kept.ids(), ["x", "d", "a", "b", "c"]);
    }

    #[test]
    fn apps_are_kept_in_their_order_in_a_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("livspeil/dock.toml");
        let mut kept = Kept::load(path.clone());
        assert!(kept.ids().is_empty());
        for id in ["a", "b", "c"] {
            kept.put(id, None);
        }
        kept.put("c", Some("a"));
        assert_eq!(kept.ids(), ["c", "a", "b"]);
        kept.put("a", Some("a"));
        assert_eq!(kept.ids(), ["c", "b", "a"], "before itself is nowhere");
        kept.put("a", Some("b"));
        kept.put("new", Some("gone"));
        kept.remove("c");
        kept.remove("c");
        assert_eq!(Kept::load(path.clone()).ids(), ["a", "b", "new"]);
        std::fs::write(&path, "apps = [\"x\", 3, \"x\", \"\"]").unwrap();
        assert_eq!(Kept::load(path).ids(), ["x"]);
    }
}
