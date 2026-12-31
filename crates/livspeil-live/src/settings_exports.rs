// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Exports of the settings files, importing one, and resetting everything
//! (F14.5, `specs/desk.md` 5d, About).
//!
//! - **An export** is one TOML file holding every settings file's text as
//!   it is, comments and all: one table for each, named by where the file
//!   is in the settings folder (`["ui/theme.toml"]`, its `text`). Exports
//!   are kept in one folder, named by the local time they were made.
//! - **Importing** reads an export and gives each file in it to that
//!   file's own parser before anything is written: one refused file
//!   refuses it all, in its parser's words. Then each is written
//!   atomically through the checked writer, and the watcher applies them
//!   as it applies any change.
//! - **Resetting everything** removes every key the schema owns, through
//!   the writer's reset of each setting (D100); the person's other keys and
//!   comments stay.
//! - **Undo is an import.** Before an import or a reset writes anything,
//!   the files as they are are exported, as a backup (its name says so);
//!   importing that backup undoes it. There is no other undo.

use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use jiff::civil::DateTime;
use livspeil_settings::File;
use serde::{Deserialize, Serialize};

use crate::settings_store::{SettingsStore, StoreError, check};

/// The folder exports are kept in, next to the Settings app's state.
pub const EXPORTS: &str = "exports";

/// The largest file read as an export: every settings file, several times
/// over.
const MAX_EXPORT: u64 = 4 * 1024 * 1024;

/// How an export's name starts.
const PREFIX: &str = "settings-";

/// How a backup's name ends, before `.toml`.
const BACKUP: &str = "-backup";

/// How the time is written in a name: it sorts as the time does.
const NAME_TIME: &str = "%Y-%m-%d-%H%M%S";

/// What an export begins with.
const HEADER: &str = "\
# Livspeil's settings files, as they were: one table for each, named by
# where the file is in the settings folder, its text as it was written.
# Import it in Settings, About; each file is checked before any is written.

";

/// Why an export was made.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Made {
    /// The person asked for it.
    Export,
    /// Before an import or a reset, to undo it with.
    Backup,
}

/// An export found in the folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Saved {
    /// Where it is.
    pub path: PathBuf,
    /// Why it was made, as its name says.
    pub made: Made,
    /// When, as its name says; `None` for a name Livspeil did not give.
    pub when: Option<DateTime>,
}

impl Saved {
    /// What a person reads for it: when it was made ("1 Jan 2027,
    /// 10:30"), or its file's name.
    #[must_use]
    pub fn title(&self) -> String {
        match self.when {
            Some(when) => when.strftime("%-d %b %Y, %H:%M").to_string(),
            None => file_name(&self.path),
        }
    }
}

/// Why an export could not be made, read or imported, or the files reset.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ExportError {
    /// The chosen file is not an export.
    NotAnExport {
        /// Its name.
        name: String,
        /// What is wrong, in its parser's words.
        why: String,
    },
    /// A settings file in the export is refused by its own parser: the
    /// parser's words, the file named. Nothing was written.
    Refused(String),
    /// A settings file could not be read, checked or written.
    Store(StoreError),
    /// The export could not be written: the system's words.
    Write(String),
}

impl fmt::Display for ExportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ExportError::NotAnExport { name, why } => {
                write!(f, "{name} is not an export of settings: {why}")
            }
            ExportError::Refused(words) => f.write_str(words),
            ExportError::Store(error) => write!(f, "{error}"),
            ExportError::Write(error) => write!(f, "The export could not be written: {error}"),
        }
    }
}

impl std::error::Error for ExportError {}

impl From<StoreError> for ExportError {
    fn from(error: StoreError) -> Self {
        ExportError::Store(error)
    }
}

/// One settings file in an export.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    text: String,
}

/// The exports of the files of one store, in one folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Exports {
    store: SettingsStore,
    folder: PathBuf,
}

impl Exports {
    /// The exports of `store`'s files, kept in `folder`.
    #[must_use]
    pub fn new(store: SettingsStore, folder: PathBuf) -> Self {
        Exports { store, folder }
    }

    /// The folder they are kept in.
    #[must_use]
    pub fn folder(&self) -> &Path {
        &self.folder
    }

    /// Write an export of every settings file as it is now, named by
    /// `at`, the local time; where it is.
    ///
    /// # Errors
    /// A settings file cannot be read, or the export cannot be written.
    pub fn export(&self, made: Made, at: DateTime) -> Result<PathBuf, ExportError> {
        let mut files = BTreeMap::new();
        for file in File::ALL
            .into_iter()
            .filter(|f| self.store.path(*f).is_some())
        {
            let text = self.store.text_of(file)?;
            files.insert(file.path(), Entry { text });
        }
        let body = toml::to_string(&files).map_err(|e| ExportError::Write(e.to_string()))?;
        let path = self.free_name(made, at);
        livspeil_state_file::write_atomically(&path, &format!("{HEADER}{body}"))
            .map_err(|e| ExportError::Write(e.to_string()))?;
        Ok(path)
    }

    /// The exports and backups in the folder, the newest first.
    #[must_use]
    pub fn list(&self) -> Vec<Saved> {
        let Ok(entries) = std::fs::read_dir(&self.folder) else {
            return Vec::new();
        };
        let mut found: Vec<(SystemTime, Saved)> = entries
            .filter_map(Result::ok)
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|x| x == "toml") && p.is_file())
            .map(|path| {
                let modified = std::fs::metadata(&path).and_then(|m| m.modified());
                (modified.unwrap_or(SystemTime::UNIX_EPOCH), saved(path))
            })
            .collect();
        found.sort_by(|(a, x), (b, y)| b.cmp(a).then_with(|| y.path.cmp(&x.path)));
        found.into_iter().map(|(_, saved)| saved).collect()
    }

    /// Write every file of the export at `path`, after a backup of the files
    /// as they are, made at `at`; the backup's path. Each file is checked
    /// by its parser first: if one is refused, nothing is written.
    ///
    /// # Errors
    /// See [`ExportError`].
    pub fn import(&self, path: &Path, at: DateTime) -> Result<PathBuf, ExportError> {
        let files = self.read(path)?;
        for (file, text) in &files {
            check(*file, text).map_err(ExportError::Refused)?;
            self.store.path(*file).ok_or(StoreError::Nowhere(*file))?;
        }
        let backup = self.export(Made::Backup, at)?;
        for (file, text) in &files {
            self.store.replace(*file, text)?;
        }
        Ok(backup)
    }

    /// Remove every key the schema owns from every file (lists among them),
    /// after a backup of the files as they are, made at `at`; the backup's
    /// path. Keys and comments the schema does not own stay.
    ///
    /// # Errors
    /// See [`ExportError`]; a file with a mistake refuses it, and nothing
    /// is written.
    pub fn reset_all(&self, at: DateTime) -> Result<PathBuf, ExportError> {
        let defaults = self.store.defaults()?;
        let backup = self.export(Made::Backup, at)?;
        for (file, text) in &defaults {
            self.store.replace(*file, text)?;
        }
        Ok(backup)
    }

    /// The settings files in the export at `path`.
    fn read(&self, path: &Path) -> Result<Vec<(File, String)>, ExportError> {
        let not = |why: String| ExportError::NotAnExport {
            name: file_name(path),
            why,
        };
        let text = livspeil_state_file::read_bounded(path, MAX_EXPORT)
            .ok_or_else(|| not("it cannot be read".to_owned()))?;
        let entries: BTreeMap<String, Entry> =
            toml::from_str(&text).map_err(|e| not(e.message().to_owned()))?;
        entries
            .into_iter()
            .map(|(place, entry)| match File::at(&place) {
                Some(file) => Ok((file, entry.text)),
                None => Err(not(format!("{place} is not a settings file"))),
            })
            .collect()
    }

    /// A name for an export made at `at` that no file has yet.
    fn free_name(&self, made: Made, at: DateTime) -> PathBuf {
        let mark = match made {
            Made::Export => "",
            Made::Backup => BACKUP,
        };
        let stem = format!("{PREFIX}{}{mark}", at.strftime(NAME_TIME));
        let named = |n: u32| match n {
            1 => self.folder.join(format!("{stem}.toml")),
            n => self.folder.join(format!("{stem}-{n}.toml")),
        };
        (1..)
            .map(named)
            .find(|p| !p.exists())
            .unwrap_or_else(|| named(1))
    }
}

/// What the name of the file at `path` says of it.
fn saved(path: PathBuf) -> Saved {
    let name = file_name(&path);
    let rest = name.strip_prefix(PREFIX).unwrap_or_default();
    let when = rest
        .get(..17)
        .and_then(|time| DateTime::strptime(NAME_TIME, time).ok());
    let made = if when.is_some() && rest[17..].starts_with(BACKUP) {
        Made::Backup
    } else {
        Made::Export
    };
    Saved { path, made, when }
}

/// The name of the file at `path`.
fn file_name(path: &Path) -> String {
    path.file_name()
        .map_or_else(String::new, |n| n.to_string_lossy().into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_says_when_and_why() {
        let at = DateTime::new(2027, 1, 2, 9, 5, 7, 0).unwrap();
        let saved = saved(PathBuf::from("settings-2027-01-02-090507-backup-2.toml"));
        assert_eq!((saved.made, saved.when), (Made::Backup, Some(at)));
        assert_eq!(saved.title(), "2 Jan 2027, 09:05");
        let other = super::saved(PathBuf::from("mine.toml"));
        assert_eq!((other.made, other.when), (Made::Export, None));
        assert_eq!(other.title(), "mine.toml");
    }
}
