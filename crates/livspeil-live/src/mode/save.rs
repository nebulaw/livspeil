// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Saving what the Debug mode shows, for a bug report (A28i).
//!
//! A save holds every report as it is now (Desktop, then each host source;
//! the Floor's latest answer), and the recent log in full, in
//! `$XDG_STATE_HOME/livspeil/debug/<UUIDv7>.toml`: the name sorts by time,
//! the file is written whole or not at all, and only the newest [`KEEP`]
//! saves are kept. The reports are bounded by `livspeil_inspect` and the
//! log by its ring, so a save is at most a few megabytes. [`load`] reads
//! one back.

use std::io;
use std::path::{Path, PathBuf};

use livspeil_inspect::Inspection;
use serde::{Deserialize, Serialize};

use crate::log_ring::LogRing;

/// Saves kept; older ones are removed when a new one is written.
pub const KEEP: usize = 50;
/// The largest save [`load`] reads.
const MAX_FILE: u64 = 32 * 1024 * 1024;

/// One save.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Saved {
    /// Its id (a UUIDv7, so ids sort by time), and its file's name.
    pub id: String,
    /// Every report, in the order of the tabs.
    pub reports: Vec<SavedReport>,
    /// Older log lines the ring had dropped.
    pub log_dropped: u64,
    /// The recent log, oldest first.
    pub log: Vec<SavedLine>,
}

/// One report as it was.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedReport {
    /// Its tab's title.
    pub title: String,
    /// Rows its bounds cut.
    pub cut: usize,
    /// Its rows.
    pub rows: Vec<SavedRow>,
}

/// One row of a report.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedRow {
    /// Its level in the tree.
    pub depth: u8,
    /// What it is.
    pub label: String,
    /// Its value.
    pub value: String,
    /// What it is about, if anything.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subject: Option<String>,
}

/// One log line.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedLine {
    /// When, in milliseconds since the Unix epoch.
    pub at_ms: u64,
    /// Its level.
    pub level: String,
    /// Its module.
    pub target: String,
    /// Its message and fields.
    pub text: String,
}

/// Why a save could not be read.
#[derive(Debug)]
pub enum LoadError {
    /// Missing, unreadable, not UTF-8, or larger than a save can be.
    Read(PathBuf),
    /// Not a save.
    Parse(toml::de::Error),
}

impl std::fmt::Display for LoadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LoadError::Read(path) => write!(f, "cannot read the save {}", path.display()),
            LoadError::Parse(e) => write!(f, "not a Debug mode save: {e}"),
        }
    }
}

impl std::error::Error for LoadError {}

/// A save of `reports` and the log in `ring`, with a new id.
#[must_use]
pub fn snapshot(reports: &[(&str, Inspection)], ring: Option<&LogRing>) -> Saved {
    let reports = reports
        .iter()
        .map(|(title, inspection)| SavedReport {
            title: (*title).to_owned(),
            cut: inspection.cut(),
            rows: inspection
                .rows()
                .iter()
                .map(|row| SavedRow {
                    depth: row.depth,
                    label: row.label.clone(),
                    value: row.value.clone(),
                    subject: row.subject.map(|s| format!("{s:?}")),
                })
                .collect(),
        })
        .collect();
    let (lines, log_dropped) = ring.map(LogRing::lines).unwrap_or_default();
    Saved {
        id: uuid::Uuid::now_v7().to_string(),
        reports,
        log_dropped,
        log: lines
            .into_iter()
            .map(|line| SavedLine {
                at_ms: line.at_ms,
                level: line.level.to_string(),
                target: line.target.to_owned(),
                text: line.text,
            })
            .collect(),
    }
}

/// Where saves go: `livspeil/debug` in the state directory.
#[must_use]
pub fn dir() -> Option<PathBuf> {
    livspeil_state_file::state_path(|name| std::env::var(name).ok(), "debug")
}

/// Write `saved` into `dir` as `<id>.toml`, whole or not at all, then
/// remove all but the newest [`KEEP`] saves there. Returns its path.
///
/// # Errors
/// When it cannot be written.
pub fn write(dir: &Path, saved: &Saved) -> io::Result<PathBuf> {
    let text = toml::to_string(saved).map_err(io::Error::other)?;
    let path = dir.join(format!("{}.toml", saved.id));
    livspeil_state_file::write_atomically(&path, &text)?;
    prune(dir, KEEP);
    Ok(path)
}

/// Read the save at `path`.
///
/// # Errors
/// When it cannot be read or is not a save.
pub fn load(path: &Path) -> Result<Saved, LoadError> {
    let text = livspeil_state_file::read_bounded(path, MAX_FILE)
        .ok_or_else(|| LoadError::Read(path.to_owned()))?;
    toml::from_str(&text).map_err(LoadError::Parse)
}

/// Remove all but the newest `keep` saves in `dir`: only files named
/// `<UUID>.toml`, which sort by time.
fn prune(dir: &Path, keep: usize) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut saves: Vec<(uuid::Uuid, PathBuf)> = entries
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let path = entry.path();
            let stem = path.file_stem()?.to_str()?;
            let id = uuid::Uuid::try_parse(stem).ok()?;
            (path.extension()? == "toml" && entry.file_type().ok()?.is_file()).then_some((id, path))
        })
        .collect();
    if saves.len() <= keep {
        return;
    }
    saves.sort_unstable_by_key(|(id, _)| *id);
    let old = saves.len() - keep;
    for (_, path) in saves.drain(..old) {
        if let Err(error) = std::fs::remove_file(&path) {
            tracing::warn!(path = %path.display(), %error, "cannot remove an old Debug mode save");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use livspeil_inspect::{Inspect, Inspector, Subject};

    struct Report;
    impl Inspect for Report {
        fn inspect(&self, out: &mut Inspector<'_>) {
            out.section(
                "window 1",
                "xdg toplevel",
                Some(Subject::Window(1)),
                |out| {
                    out.row("title", "Notes \"draft\"\nsecond line");
                },
            );
        }
    }

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("livspeil-save-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn a_save_reads_back_as_it_was_written() {
        let dir = scratch("roundtrip");
        let saved = snapshot(&[("Floor", Inspection::of(&Report))], None);
        let path = write(&dir, &saved).expect("written");
        assert_eq!(
            path.file_name().unwrap().to_str().unwrap(),
            format!("{}.toml", saved.id)
        );
        let back = load(&path).expect("read back");
        assert_eq!(back, saved);
        assert_eq!(
            back.reports[0].rows[0].subject.as_deref(),
            Some("Window(1)")
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn only_the_newest_saves_are_kept_and_other_files_are_left_alone() {
        let dir = scratch("prune");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("notes.toml"), "kept").unwrap();
        let mut ids = Vec::new();
        for _ in 0..KEEP + 3 {
            let saved = snapshot(&[], None);
            ids.push(saved.id.clone());
            write(&dir, &saved).unwrap();
        }
        let mut left: Vec<String> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        left.sort();
        assert!(left.contains(&"notes.toml".to_owned()));
        assert_eq!(left.len(), KEEP + 1);
        for old in &ids[..3] {
            assert!(!left.contains(&format!("{old}.toml")), "{old} was removed");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn something_else_is_not_read_as_a_save() {
        let dir = scratch("bad");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("x.toml");
        std::fs::write(&path, "id = 3").unwrap();
        assert!(matches!(load(&path), Err(LoadError::Parse(_))));
        assert!(matches!(
            load(&dir.join("missing.toml")),
            Err(LoadError::Read(_))
        ));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
