// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The apps launched last.

use std::path::{Path, PathBuf};

/// How many recent apps are remembered.
const KEEP: usize = 32;

/// The largest recents file read.
const MAX_RECENTS_FILE: u64 = 256 * 1024;

/// The apps launched last, kept in a file between runs (best effort: a
/// file that is missing or cannot be read is no recents, one that cannot
/// be written is left as it was).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Recents {
    path: Option<PathBuf>,
    ids: Vec<String>,
}

impl Recents {
    /// Recents in memory only, most recent first.
    #[must_use]
    pub fn new(ids: Vec<String>) -> Self {
        let mut recents = Recents { path: None, ids };
        recents.normalize();
        recents
    }

    /// The recents kept in the file at `path` (see [`recents_path`]);
    /// launches are written back to it.
    #[must_use]
    pub fn load(path: PathBuf) -> Self {
        let ids = read_recents(&path).unwrap_or_default();
        Recents {
            path: Some(path),
            ids,
        }
    }

    /// The desktop file ids, most recent first.
    #[must_use]
    pub fn ids(&self) -> &[String] {
        &self.ids
    }

    /// `id` was launched: it comes first, and the file is written.
    pub fn note(&mut self, id: &str) {
        if id.is_empty() {
            return;
        }
        self.ids.retain(|i| i != id);
        self.ids.insert(0, id.to_owned());
        self.normalize();
        if let Some(path) = &self.path
            && let Err(e) = write_recents(path, &self.ids)
        {
            tracing::warn!(path = %path.display(), error = %e, "cannot write launcher recents");
        }
    }

    /// Restore the bounded, newest-first identity invariant at every public
    /// input boundary. Desktop-file IDs are untrusted data when loaded from
    /// disk or supplied by an embedding host.
    fn normalize(&mut self) {
        let mut unique = Vec::with_capacity(self.ids.len().min(KEEP));
        for id in self.ids.drain(..) {
            if !id.is_empty() && !unique.iter().any(|seen| seen == &id) {
                unique.push(id);
            }
            if unique.len() == KEEP {
                break;
            }
        }
        self.ids = unique;
    }
}

/// Where the recents are kept: `livspeil/launcher.toml` under
/// `$XDG_STATE_HOME` (default `~/.local/state`). `env` reads an
/// environment variable.
pub fn recents_path(env: impl Fn(&str) -> Option<String>) -> Option<PathBuf> {
    livspeil_state_file::state_path(env, "launcher.toml")
}

/// The ids in a recents file: `recent = ["foot.desktop", ...]`.
fn read_recents(path: &Path) -> Option<Vec<String>> {
    let text = livspeil_state_file::read_bounded(path, MAX_RECENTS_FILE)?;
    let table: toml::Table = text.parse().ok()?;
    let list = table.get("recent")?.as_array()?;
    let mut ids: Vec<String> = Vec::new();
    for id in list.iter().filter_map(toml::Value::as_str) {
        if !id.is_empty() && !ids.iter().any(|i| i == id) {
            ids.push(id.to_owned());
        }
    }
    ids.truncate(KEEP);
    Some(ids)
}

/// Write the recents file so a crash never leaves half of one.
fn write_recents(path: &Path, ids: &[String]) -> std::io::Result<()> {
    let mut text =
        String::from("# Apps opened from Live's launcher, most recent first.\nrecent = [\n");
    for id in ids {
        text.push_str("  \"");
        text.push_str(&toml_escape(id));
        text.push_str("\",\n");
    }
    text.push_str("]\n");
    livspeil_state_file::write_atomically(path, &text)
}

/// `s` as the inside of a TOML basic string.
fn toml_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c if c.is_control() => out.push_str(&format!("\\u{:04X}", u32::from(c))),
            c => out.push(c),
        }
    }
    out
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
        let oversized = format!(
            "recent = [\"x.desktop\"]\n{}",
            " ".repeat(MAX_RECENTS_FILE as usize)
        );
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
