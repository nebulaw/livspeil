// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The checked writer of the settings files (F14.5, `specs/desk.md` 5d, 3).
//!
//! A change edits one key of its file's text (`livspeil_settings::set`),
//! gives the new text to that file's own parser, and writes it only if
//! the parser accepts it, atomically: a change can never leave a file the
//! desktop refuses, or half a file. A file that already has a mistake
//! refuses every change with that mistake's words, as its notice says
//! them, until it is right.
//!
//! The writer applies nothing. The watcher sees the file and applies it
//! through the one path of D100 ([`crate::config`]), so a change from the
//! Settings app, a text editor or a command is the same change.

use std::fmt;
use std::io::ErrorKind;
use std::path::PathBuf;

use livspeil_desk::Rules;
use livspeil_settings::{EditError, File, Host, Setting, Value, settings};
use livspeil_ui_core::{KEYMAP_FILE, Keymap};
use livspeil_ui_theme::{MOTION_FILE, MotionConfig, THEME_FILE, Theme};

use crate::HostMode;
use crate::config::{ConfigFiles, named};
use crate::seat::{SEAT_FILE, parse_seat};

impl From<HostMode> for Host {
    fn from(mode: HostMode) -> Host {
        match mode {
            HostMode::Augmented => Host::Augmented,
            HostMode::Nested => Host::Nested,
            HostMode::Session => Host::Session,
        }
    }
}

/// Why a setting could not be read or changed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StoreError {
    /// The setting or the value cannot be written in a file (not stored,
    /// not one value, not one the setting holds, or the file has something
    /// else on its path).
    Edit(EditError),
    /// The file has a mistake already: its words, as its notice says
    /// them. Nothing is written until it is right.
    Broken(String),
    /// The file's parser refuses the changed text (a value outside the
    /// file's range): its words. The file is as it was.
    Refused(String),
    /// No folder is known for the file (no home or config folder).
    Nowhere(File),
    /// The file could not be read or written.
    Io {
        /// Which file.
        file: File,
        /// What the system said.
        error: String,
    },
}

impl fmt::Display for StoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            StoreError::Edit(error) => write!(f, "{error}"),
            StoreError::Broken(words) | StoreError::Refused(words) => f.write_str(words),
            StoreError::Nowhere(file) => write!(f, "{}: no folder for it", file.name()),
            StoreError::Io { file, error } => write!(f, "{}: {error}", file.name()),
        }
    }
}

impl std::error::Error for StoreError {}

impl From<EditError> for StoreError {
    fn from(error: EditError) -> Self {
        StoreError::Edit(error)
    }
}

/// Reads and writes settings in the files of [`ConfigFiles`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SettingsStore {
    files: ConfigFiles,
}

impl SettingsStore {
    /// The store of the files in `files`.
    #[must_use]
    pub fn new(files: ConfigFiles) -> Self {
        SettingsStore { files }
    }

    /// Where `file` is, if a folder is known for it.
    #[must_use]
    pub fn path(&self, file: File) -> Option<PathBuf> {
        match file {
            File::Seat => self.files.seat.clone(),
            File::Rules => self.files.rules.clone(),
            File::Theme | File::Motion | File::Keymap => {
                self.files.ui.as_ref().map(|ui| ui.join(file.name()))
            }
        }
    }

    /// The setting's value in its file, its default when the file does
    /// not set it or is not there. Only its key is read: a mistake
    /// elsewhere in the file is its notice's to tell.
    ///
    /// # Errors
    /// The setting is not stored, the file is not TOML or holds a value of
    /// another kind there, or it cannot be read.
    pub fn read(&self, setting: &Setting) -> Result<Value, StoreError> {
        let (_, text) = self.text(setting)?;
        Ok(livspeil_settings::read(&text, setting)?)
    }

    /// Set the setting to `value` in its file; its default removes the
    /// key.
    ///
    /// # Errors
    /// See [`StoreError`]; on any error the file is as it was.
    pub fn write(&self, setting: &Setting, value: &Value) -> Result<(), StoreError> {
        self.change(setting, |text| livspeil_settings::set(text, setting, value))
    }

    /// Remove the setting's key from its file: its default again.
    ///
    /// # Errors
    /// See [`StoreError`]; on any error the file is as it was.
    pub fn reset(&self, setting: &Setting) -> Result<(), StoreError> {
        self.change(setting, |text| livspeil_settings::reset(text, setting))
    }

    /// What resetting everything writes: each file whose folder is known
    /// and whose text changes when every key the schema owns is removed
    /// (lists among them), with that text. The person's other keys and
    /// comments stay. Every file is edited and checked before anything is
    /// written, so a file with a mistake refuses it all; the caller writes
    /// each with [`SettingsStore::replace`].
    ///
    /// # Errors
    /// A file has a mistake ([`StoreError::Broken`]), is not TOML, or
    /// cannot be read.
    pub fn defaults(&self) -> Result<Vec<(File, String)>, StoreError> {
        let mut changed = Vec::new();
        for file in File::ALL.into_iter().filter(|f| self.path(*f).is_some()) {
            let text = self.text_of(file)?;
            check(file, &text).map_err(StoreError::Broken)?;
            let owned = settings().filter(|s| s.file == Some(file) && !s.path.is_empty());
            let mut new = text.clone();
            for setting in owned {
                new = livspeil_settings::reset(&new, setting)?;
            }
            if new != text {
                check(file, &new).map_err(StoreError::Refused)?;
                changed.push((file, new));
            }
        }
        Ok(changed)
    }

    /// Put `text` in `file` whole, if the file's parser accepts it,
    /// atomically: what an import writes.
    ///
    /// # Errors
    /// The parser refuses it ([`StoreError::Refused`], the file as it
    /// was), or it cannot be written.
    pub fn replace(&self, file: File, text: &str) -> Result<(), StoreError> {
        check(file, text).map_err(StoreError::Refused)?;
        self.put(file, text)
    }

    /// The text of `file` now, empty when it is not there.
    ///
    /// # Errors
    /// No folder is known for it, or it cannot be read.
    pub fn text_of(&self, file: File) -> Result<String, StoreError> {
        let path = self.path(file).ok_or(StoreError::Nowhere(file))?;
        match std::fs::read_to_string(&path) {
            Ok(text) => Ok(text),
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(String::new()),
            Err(e) => Err(StoreError::Io {
                file,
                error: e.to_string(),
            }),
        }
    }

    /// Edit the setting's file with `edit`, and write the result if its
    /// parser accepts it and it changed.
    fn change(
        &self,
        setting: &Setting,
        edit: impl FnOnce(&str) -> Result<String, EditError>,
    ) -> Result<(), StoreError> {
        let (file, text) = self.text(setting)?;
        check(file, &text).map_err(StoreError::Broken)?;
        let new = edit(&text)?;
        if new == text {
            return Ok(());
        }
        check(file, &new).map_err(StoreError::Refused)?;
        self.put(file, &new)
    }

    /// Write `text`, checked already, to `file` atomically.
    fn put(&self, file: File, text: &str) -> Result<(), StoreError> {
        let path = self.path(file).ok_or(StoreError::Nowhere(file))?;
        livspeil_state_file::write_atomically(&path, text).map_err(|e| StoreError::Io {
            file,
            error: e.to_string(),
        })
    }

    /// The setting's file and its text (empty when it is not there).
    fn text(&self, setting: &Setting) -> Result<(File, String), StoreError> {
        let file = setting
            .file
            .ok_or(EditError::NotStored { key: setting.key })?;
        Ok((file, self.text_of(file)?))
    }
}

/// Whether `file`'s own parser accepts `text`; its mistake otherwise, the
/// file named once, as the notice of D100 words it.
///
/// # Errors
/// The parser's mistake.
pub fn check(file: File, text: &str) -> Result<(), String> {
    let mistake = match file {
        File::Seat => parse_seat(text).err(),
        File::Rules => Rules::parse(text).err().map(|e| e.to_string()),
        File::Theme => Theme::parse(text).err().map(|e| e.to_string()),
        File::Motion => MotionConfig::parse(text).err().map(|e| e.to_string()),
        File::Keymap => Keymap::parse(text).err().map(|e| e.to_string()),
    };
    match mistake {
        None => Ok(()),
        Some(error) => Err(named(file_name(file), &error)),
    }
}

/// The file's name as its parser's crate spells it.
fn file_name(file: File) -> &'static str {
    match file {
        File::Seat => SEAT_FILE,
        File::Rules => livspeil_desk::RULES_FILE,
        File::Theme => THEME_FILE,
        File::Motion => MOTION_FILE,
        File::Keymap => KEYMAP_FILE,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The schema's file names are the parsers' own.
    #[test]
    fn s18_the_schema_names_each_file_as_its_parser_does() {
        for file in File::ALL {
            assert_eq!(file.name(), file_name(file));
        }
    }
}
