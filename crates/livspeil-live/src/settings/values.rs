// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The settings as their files hold them now, read again after a change,
//! whoever made it, and what a file said when it refused one.
//!
//! The app never applies a value: it writes the file through the checked
//! writer ([`SettingsStore`]) and Live's watcher applies it (D100). So a
//! change from the app, a text editor or the command is the same change.

use std::collections::HashMap;

use livspeil_settings::{File, Kind, Setting, Value, settings};

use crate::settings_store::SettingsStore;

/// The settings' values, read from their files.
#[derive(Debug)]
pub(super) struct Values {
    store: SettingsStore,
    values: HashMap<&'static str, Value>,
    /// Why a setting's file cannot be read, or refused the last change.
    notes: HashMap<&'static str, String>,
    /// The text of each file that holds a list, as the lists show it.
    texts: HashMap<File, String>,
}

impl Values {
    /// The values of the files of `store`, read now.
    pub(super) fn read(store: SettingsStore) -> Self {
        let mut values = Values {
            store,
            values: HashMap::new(),
            notes: HashMap::new(),
            texts: HashMap::new(),
        };
        values.read_again();
        values
    }

    pub(super) fn store(&self) -> &SettingsStore {
        &self.store
    }

    /// Read every stored setting again: after a file changed.
    pub(super) fn read_again(&mut self) {
        self.values.clear();
        self.notes.clear();
        self.texts.clear();
        let lists = settings().filter(|s| matches!(s.kind, Kind::List));
        for file in lists.filter_map(|s| s.file) {
            let path = self.store.path(file);
            let text = path.and_then(|p| livspeil_state_file::read_bounded(&p, MAX_LIST_FILE));
            self.texts.insert(file, text.unwrap_or_default());
        }
        for setting in stored() {
            match self.store.read(setting) {
                Ok(value) => {
                    self.values.insert(setting.key, value);
                }
                Err(error) => {
                    self.notes.insert(setting.key, error.to_string());
                }
            }
        }
    }

    /// The setting's value: what its file holds, its default when the file
    /// does not set it or cannot be read; `None` for what no file stores.
    pub(super) fn get(&self, setting: &Setting) -> Option<Value> {
        let read = self.values.get(setting.key).cloned();
        read.or_else(|| setting.file.and(setting.default_value()))
    }

    /// The text of `file`, if it holds a list ([`Kind::List`]).
    pub(super) fn text(&self, file: File) -> Option<&str> {
        self.texts.get(&file).map(String::as_str)
    }

    /// Why the setting's file cannot be read, or refused the last change.
    pub(super) fn note(&self, setting: &Setting) -> Option<&str> {
        self.notes.get(setting.key).map(String::as_str)
    }

    /// Whether the setting holds something other than its default.
    pub(super) fn changed(&self, setting: &Setting) -> bool {
        match (self.get(setting), setting.default_value()) {
            (Some(value), Some(default)) => !same(&value, &default),
            _ => false,
        }
    }

    /// Set the setting to `value` in its file. A refusal leaves the file as
    /// it was, and its words are the setting's note.
    pub(super) fn set(&mut self, setting: &Setting, value: &Value) {
        if self.get(setting).is_some_and(|now| same(&now, value)) {
            return;
        }
        let written = self.store.write(setting, value);
        self.after(setting, written);
    }

    /// Remove the setting's key from its file: its default again.
    pub(super) fn reset(&mut self, setting: &Setting) {
        let written = self.store.reset(setting);
        self.after(setting, written);
    }

    fn after(&mut self, setting: &Setting, written: Result<(), impl ToString>) {
        self.read_again();
        if let Err(error) = written {
            self.notes.insert(setting.key, error.to_string());
        }
    }
}

/// The largest file a list is read from.
const MAX_LIST_FILE: u64 = 256 * 1024;

/// Every setting a file stores as one value.
fn stored() -> impl Iterator<Item = &'static Setting> {
    settings().filter(|s| s.file.is_some() && s.default_value().is_some())
}

/// Whether two values are the same, numbers within rounding.
pub(super) fn same(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(a), Value::Number(b)) => (a - b).abs() < 1e-6,
        _ => a == b,
    }
}
