// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Lists of apps, by their desktop file ids, kept in files between runs.

use std::path::{Path, PathBuf};

/// The largest file read.
const MAX_FILE: u64 = 256 * 1024;

/// What a list is of.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Kind {
    /// The name of the list in its file.
    pub(crate) key: &'static str,
    /// The comment at the top of the file.
    pub(crate) about: &'static str,
    /// The most ids in it.
    pub(crate) most: usize,
    pub(crate) full: Full,
}

/// What happens to one more in a full list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Full {
    /// The last goes.
    DropLast,
    /// It is not taken: the person chose the others.
    Refuse,
}

/// The ids, each once, and the file they are kept in (best effort: a file that
/// is missing is an empty list, one that cannot be written is left as it was).
/// One that cannot be read is an empty list too, and is put aside before it is
/// written. Another Live may have the same file: it is read again before it is
/// changed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct IdList {
    kind: Kind,
    path: Option<PathBuf>,
    ids: Vec<String>,
}

impl IdList {
    /// `ids`, in memory only.
    pub(crate) fn new(kind: Kind, ids: Vec<String>) -> Self {
        let mut list = IdList {
            kind,
            path: None,
            ids,
        };
        list.normalize();
        list
    }

    /// What is in the file at `path`; changes are written back to it.
    pub(crate) fn load(kind: Kind, path: PathBuf) -> Self {
        let ids = match read(&path, kind.key) {
            Read::Ids(ids) => ids,
            Read::Nothing => Vec::new(),
            Read::Broken => {
                tracing::warn!(path = %path.display(), "a list of apps cannot be read");
                Vec::new()
            }
        };
        let mut list = IdList {
            kind,
            path: Some(path),
            ids,
        };
        list.normalize();
        list
    }

    pub(crate) fn ids(&self) -> &[String] {
        &self.ids
    }

    /// `id` is at `at` now, or at the end; the file is written.
    pub(crate) fn put(&mut self, id: &str, at: usize) {
        self.read_again();
        let new = !self.ids.iter().any(|i| i == id);
        let full = self.kind.full == Full::Refuse && self.ids.len() >= self.kind.most;
        if id.is_empty() || (new && full) {
            return;
        }
        self.ids.retain(|i| i != id);
        self.ids.insert(at.min(self.ids.len()), id.to_owned());
        self.normalize();
        self.save();
    }

    /// `id` is not in it any more; the file is written.
    pub(crate) fn remove(&mut self, id: &str) {
        self.read_again();
        self.ids.retain(|i| i != id);
        self.save();
    }

    /// Take over what the file has now, if it is one that can be read.
    pub(crate) fn read_again(&mut self) {
        if let Some(Read::Ids(ids)) = self.path.as_ref().map(|p| read(p, self.kind.key)) {
            self.ids = ids;
            self.normalize();
        }
    }

    fn save(&self) {
        let Some(path) = &self.path else {
            return;
        };
        if matches!(read(path, self.kind.key), Read::Broken) {
            let mut aside = path.clone().into_os_string();
            aside.push(".broken");
            if let Err(e) = std::fs::rename(path, &aside) {
                tracing::warn!(path = %path.display(), error = %e, "it is not put aside, nor written");
                return;
            }
        }
        if let Err(e) = write(path, self.kind, &self.ids) {
            tracing::warn!(path = %path.display(), error = %e, "cannot write a list of apps");
        }
    }

    /// Restore what always holds at every public input: ids are untrusted when
    /// they come from the disk or an embedding host.
    fn normalize(&mut self) {
        let most = self.kind.most;
        let mut unique: Vec<String> = Vec::with_capacity(self.ids.len().min(most));
        for id in self.ids.drain(..) {
            if unique.len() == most {
                break;
            }
            if !id.is_empty() && !unique.contains(&id) {
                unique.push(id);
            }
        }
        self.ids = unique;
    }
}

/// What a file has.
enum Read {
    Ids(Vec<String>),
    /// There is none.
    Nothing,
    /// Something else than a list of ids.
    Broken,
}

/// The ids in a file: `recent = ["foot.desktop", ...]`.
fn read(path: &Path, key: &str) -> Read {
    let ids = || {
        let text = livspeil_state_file::read_bounded(path, MAX_FILE)?;
        let table: toml::Table = text.parse().ok()?;
        let list = table.get(key)?.as_array()?;
        let ids = list.iter().filter_map(toml::Value::as_str);
        Some(ids.map(str::to_owned).collect())
    };
    match ids() {
        Some(ids) => Read::Ids(ids),
        None if path.exists() => Read::Broken,
        None => Read::Nothing,
    }
}

/// Write the file so a crash never leaves half of one.
fn write(path: &Path, kind: Kind, ids: &[String]) -> std::io::Result<()> {
    let mut text = format!("# {}\n{} = [\n", kind.about, kind.key);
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

    const KIND: Kind = Kind {
        key: "apps",
        about: "Of a test.",
        most: 3,
        full: Full::Refuse,
    };

    #[test]
    fn a_file_that_cannot_be_read_is_put_aside_before_it_is_written() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("dock.toml");
        let typo = "apps = [\"a\", \"b\"\n";
        std::fs::write(&path, typo).unwrap();
        let mut list = IdList::load(KIND, path.clone());
        assert!(list.ids().is_empty());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), typo, "nothing yet");
        list.put("c", 0);
        assert_eq!(IdList::load(KIND, path.clone()).ids(), ["c"]);
        let aside = std::fs::read_to_string(path.with_extension("toml.broken"));
        assert_eq!(aside.unwrap(), typo);
    }

    #[test]
    fn what_another_program_changed_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("dock.toml");
        let (mut one, mut two) = (
            IdList::load(KIND, path.clone()),
            IdList::load(KIND, path.clone()),
        );
        one.put("a", 0);
        two.put("b", 9);
        one.remove("a");
        assert_eq!(one.ids(), ["b"]);
        assert_eq!(IdList::load(KIND, path).ids(), ["b"]);
    }

    #[test]
    fn a_full_list_takes_no_more_and_loses_nothing() {
        let mut list = IdList::new(KIND, ["a", "b", "c"].map(String::from).to_vec());
        list.put("d", 0);
        assert_eq!(list.ids(), ["a", "b", "c"]);
        list.put("c", 0);
        assert_eq!(list.ids(), ["c", "a", "b"], "one that is in it can move");
        let full = Full::DropLast;
        let mut recent = IdList::new(Kind { full, ..KIND }, list.ids().to_vec());
        recent.put("d", 0);
        assert_eq!(recent.ids(), ["d", "c", "a"]);
    }
}
