// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The settings as their files hold them now, read again after a change,
//! whoever made it, and what a file said when it refused one.
//!
//! The app never applies a value: it writes the file through the checked
//! writer ([`SettingsStore`]) and Live's watcher applies it (D100). So a
//! change from the app, a text editor or the command is the same change.

use std::collections::HashMap;

use livspeil_settings::{Setting, Value, settings};

use crate::settings_store::SettingsStore;

/// The settings' values, read from their files.
#[derive(Debug)]
pub(super) struct Values {
    store: SettingsStore,
    values: HashMap<&'static str, Value>,
    /// Why a setting's file cannot be read, or refused the last change.
    notes: HashMap<&'static str, String>,
}

impl Values {
    /// The values of the files of `store`, read now.
    pub(super) fn read(store: SettingsStore) -> Self {
        let mut values = Values {
            store,
            values: HashMap::new(),
            notes: HashMap::new(),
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

/// Every setting a file stores: one value, or a list.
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
