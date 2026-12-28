// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The apps launched last.

use std::path::PathBuf;

use crate::id_list::{Full, IdList, Kind};

/// How many recent apps are remembered.
const KEEP: usize = 32;

const KIND: Kind = Kind {
    key: "recent",
    about: "Apps opened from Live's launcher, most recent first.",
    most: KEEP,
    full: Full::DropLast,
};

/// The apps launched last, kept in a file between runs (best effort: a
/// file that is missing or cannot be read is no recents, one that cannot
/// be written is left as it was).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Recents(IdList);

impl Default for Recents {
    fn default() -> Self {
        Recents::new(Vec::new())
    }
}

impl Recents {
    /// Recents in memory only, most recent first.
    #[must_use]
    pub fn new(ids: Vec<String>) -> Self {
        Recents(IdList::new(KIND, ids))
    }

    /// The recents kept in the file at `path` (see [`recents_path`]);
    /// launches are written back to it.
    #[must_use]
    pub fn load(path: PathBuf) -> Self {
        Recents(IdList::load(KIND, path))
    }

    /// The desktop file ids, most recent first.
    #[must_use]
    pub fn ids(&self) -> &[String] {
        self.0.ids()
    }

    /// `id` was launched: it comes first, and the file is written.
    pub fn note(&mut self, id: &str) {
        self.0.put(id, 0);
    }
}

/// Where the recents are kept: `livspeil/launcher.toml` under
/// `$XDG_STATE_HOME` (default `~/.local/state`). `env` reads an
/// environment variable.
pub fn recents_path(env: impl Fn(&str) -> Option<String>) -> Option<PathBuf> {
    livspeil_state_file::state_path(env, "launcher.toml")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recents_are_kept_in_a_file() {
        let dir = std::env::temp_dir().join(format!("livspeil-recents-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("livspeil").join("launcher.toml");
        let mut in_memory = Recents::new(vec![
            "a.desktop".into(),
            "".into(),
            "a.desktop".into(),
            "b.desktop".into(),
        ]);
        assert_eq!(in_memory.ids(), ["a.desktop", "b.desktop"]);
        in_memory.note("");
        assert_eq!(in_memory.ids(), ["a.desktop", "b.desktop"]);
        // No file yet: no recents.
        let mut r = Recents::load(path.clone());
        assert!(r.ids().is_empty());
        r.note("foot.desktop");
        r.note("odd \"name\"\\\u{1}.desktop");
        r.note("foot.desktop");
        assert_eq!(r.ids(), ["foot.desktop", "odd \"name\"\\\u{1}.desktop"]);
        let again = Recents::load(path.clone());
        assert_eq!(again.ids(), r.ids());
        // At most KEEP, the oldest go.
        for n in 0..40 {
            r.note(&format!("{n}.desktop"));
        }
        assert_eq!(r.ids().len(), KEEP);
        assert_eq!(r.ids()[0], "39.desktop");
        // A bad file is no recents, and is replaced at the next launch.
        for bad in [
            "not toml [",
            "recent = 3",
            "recent = [1, \"\", \"a\", \"a\"]",
        ] {
            std::fs::write(&path, bad).unwrap();
            let mut r = Recents::load(path.clone());
            assert!(r.ids().len() <= 1, "{bad}");
            r.note("b.desktop");
            assert_eq!(Recents::load(path.clone()).ids()[0], "b.desktop");
        }
        let oversized = format!("recent = [\"x.desktop\"]\n{}", " ".repeat(256 * 1024));
        std::fs::write(&path, oversized).unwrap();
        assert!(Recents::load(path.clone()).ids().is_empty());
        // A stale legacy staging file must not be reused or overwritten.
        let legacy_tmp = path.with_extension("toml.tmp");
        std::fs::write(&legacy_tmp, "stale").unwrap();
        r.note("collision.desktop");
        assert_eq!(Recents::load(path.clone()).ids()[0], "collision.desktop");
        assert_eq!(std::fs::read_to_string(legacy_tmp).unwrap(), "stale");
        // A folder that cannot be made: nothing is written, nothing fails.
        let blocked = dir.join("file");
        std::fs::write(&blocked, "").unwrap();
        let mut r = Recents::load(blocked.join("launcher.toml"));
        r.note("a.desktop");
        assert_eq!(r.ids(), ["a.desktop"]);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
