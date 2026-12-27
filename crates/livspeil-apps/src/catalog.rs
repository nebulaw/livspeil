// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The installed apps as last read.

use std::path::PathBuf;

use crate::{AppEntry, Installed};

/// The installed apps as last read, ordered by name. The desktop's core has
/// one to start apps from and its shell one to show them.
#[derive(Clone, Debug, Default)]
pub struct Catalog {
    entries: Vec<AppEntry>,
    /// Where they come from; none for a list that stays as it is.
    installed: Option<Installed>,
}

impl Catalog {
    /// The apps in `installed`, which are read now.
    #[must_use]
    pub fn read(mut installed: Installed) -> Self {
        Catalog {
            entries: installed.scan(),
            installed: Some(installed),
        }
    }

    /// Always `entries`.
    #[must_use]
    pub fn fixed(entries: Vec<AppEntry>) -> Self {
        Catalog {
            entries,
            installed: None,
        }
    }

    /// Read them again if an app was installed or removed since, and whether
    /// one was: a few `stat` calls when none was.
    pub fn refresh(&mut self) -> bool {
        let changed = self.installed.as_mut().and_then(Installed::changed);
        let Some(entries) = changed else {
            return false;
        };
        self.entries = entries;
        true
    }

    /// The apps, by name.
    #[must_use]
    pub fn entries(&self) -> &[AppEntry] {
        &self.entries
    }

    /// The app with the desktop file id `id`.
    #[must_use]
    pub fn get(&self, id: &str) -> Option<&AppEntry> {
        self.entries.iter().find(|app| app.id == id)
    }

    /// Whether [`Catalog::refresh`] can find anything new.
    #[must_use]
    pub fn follows_the_disk(&self) -> bool {
        self.installed.is_some()
    }

    /// The data folders the apps are in, which hold their icons too.
    #[must_use]
    pub fn data_dirs(&self) -> Vec<PathBuf> {
        let installed = self.installed.as_ref();
        installed.map(Installed::data_dirs).unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_follows_the_folder_it_was_read_from() {
        let dir = tempfile::tempdir().unwrap();
        let apps = dir.path().join("applications");
        std::fs::create_dir(&apps).unwrap();
        let mut catalog = Catalog::read(Installed::new(vec![apps.clone()], None));
        assert!(catalog.entries().is_empty() && !catalog.refresh());
        assert_eq!(catalog.data_dirs(), [dir.path()]);

        let entry = "[Desktop Entry]\nType=Application\nName=Late\nExec=late\n";
        std::fs::write(apps.join("late.desktop"), entry).unwrap();
        assert!(catalog.get("late.desktop").is_none(), "not read yet");
        assert!(catalog.refresh() && !catalog.refresh());
        assert_eq!(catalog.get("late.desktop").unwrap().name, "Late");
        assert!(catalog.get("late").is_none(), "an id is whole");

        let mut fixed = Catalog::fixed(catalog.entries().to_vec());
        assert!(!fixed.refresh() && !fixed.follows_the_disk());
        assert_eq!(fixed.entries().len(), 1);
    }
}
