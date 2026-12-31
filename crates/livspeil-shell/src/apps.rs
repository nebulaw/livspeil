// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The installed apps as the shell shows them: the name of the app behind a
//! window, and each app's icon.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use livspeil_apps::{AppEntry, Catalog};
use livspeil_desk::clean_text;
use livspeil_ui_core::ImageData;
use livspeil_ui_theme::Theme;

use crate::icons::{IconLayout, Icons};
use crate::names::Names;

/// One reading of them for every part of the shell.
pub(crate) type SharedApps = Rc<RefCell<Apps>>;

/// How icons are read: at the sides they are shown at, at the screen's scale,
/// so that a pixel of an icon is a pixel of the screen, on the theme's tile.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct IconSizes {
    /// In the rows of a search.
    row: IconLayout,
    /// In the dock and on the board.
    large: IconLayout,
}

impl IconSizes {
    pub(crate) fn of(theme: &Theme, scale: f32) -> Self {
        let styles = &theme.tokens.components;
        let layout = |side: f32| IconLayout::new(side, scale, theme);
        IconSizes {
            row: layout(styles.picker.icon_size),
            large: layout(styles.dock.icon_size),
        }
    }
}

/// The installed apps, their names and their icons.
#[derive(Debug, Default)]
pub(crate) struct Apps {
    catalog: Catalog,
    names: Names,
    /// For the rows of a search.
    icons: Icons,
    /// For the dock and the board.
    large: Icons,
    /// Another number whenever the apps or their icons are others.
    version: u64,
}

impl Apps {
    /// Show the apps of `catalog`, with icons of `sizes`.
    pub(crate) fn set(&mut self, catalog: Catalog, sizes: IconSizes) {
        self.catalog = catalog;
        self.version += 1;
        self.names.forget();
        self.read_icons(sizes);
    }

    /// Look for apps installed or removed since, and read the icons again for
    /// those or for another size. Whether the apps are others now.
    pub(crate) fn refresh(&mut self, sizes: IconSizes) -> bool {
        let changed = self.catalog.refresh();
        if changed {
            self.version += 1;
            self.names.forget();
        }
        if changed || !self.icons_are_for(sizes) {
            self.read_icons(sizes);
        }
        changed
    }

    /// Whether the icons are read for `sizes` (or given, and so for any):
    /// another size, tile or scheme reads them again.
    pub(crate) fn icons_are_for(&self, sizes: IconSizes) -> bool {
        let read = (self.icons.layout(), self.large.layout());
        !self.catalog.follows_the_disk() || read == (Some(sizes.row), Some(sizes.large))
    }

    fn read_icons(&mut self, sizes: IconSizes) {
        // Without folders there is nothing to read them from.
        if self.catalog.follows_the_disk() {
            let entries = self.catalog.entries().to_vec();
            let dirs = self.catalog.data_dirs();
            self.large
                .reload(entries.clone(), dirs.clone(), sizes.large);
            self.icons.reload(entries, dirs, sizes.row);
        }
    }

    pub(crate) fn entries(&self) -> &[AppEntry] {
        self.catalog.entries()
    }

    /// Whether an app is installed, not built into the desktop: one that
    /// needs a program started.
    pub(crate) fn any_installed(&self) -> bool {
        self.catalog
            .entries()
            .iter()
            .any(|e| !self.catalog.is_builtin(&e.id))
    }

    /// What the app whose windows say `app_id` is called. It reads nothing
    /// from the disk: it is asked while the desktop is drawn.
    pub(crate) fn name_of(&mut self, app_id: &str) -> String {
        self.names.of(self.catalog.entries(), app_id)
    }

    /// The desktop file id of the app whose windows say `app_id`, if it is
    /// installed. As [`Apps::name_of`], it reads nothing from the disk.
    pub(crate) fn id_of(&mut self, app_id: &str) -> Option<String> {
        self.names.id_of(self.catalog.entries(), app_id)
    }

    /// The name of the installed app `id`.
    pub(crate) fn title_of(&self, id: &str) -> Option<String> {
        let entry = self.entries().iter().find(|e| e.id == id);
        entry.map(|e| clean_text(&e.name))
    }

    /// Whether a name was asked for that [`Apps::refresh`] may find, once for
    /// each.
    pub(crate) fn missed(&mut self) -> bool {
        self.names.missed() && self.catalog.follows_the_disk()
    }

    /// Take over the icons read since the last call.
    pub(crate) fn take_icons(&mut self) {
        let taken = [self.icons.poll(), self.large.poll()];
        self.version += u64::from(taken.contains(&true));
    }

    /// The same as long as the apps and their icons are.
    pub(crate) fn version(&self) -> u64 {
        self.version
    }

    /// Whether icons are still being read.
    pub(crate) fn reads_icons(&self) -> bool {
        self.icons.is_loading() || self.large.is_loading()
    }

    /// Use `icons`, by app id.
    pub(crate) fn set_icons(&mut self, icons: HashMap<String, ImageData>) {
        self.version += 1;
        self.large.set(icons.clone());
        self.icons.set(icons);
    }

    /// The icon of the app `id`, if it has one that is read.
    pub(crate) fn icon(&self, id: &str) -> Option<&ImageData> {
        self.icons.get(id)
    }

    /// The same for the dock and the board.
    pub(crate) fn large_icon(&self, id: &str) -> Option<&ImageData> {
        self.large.get(id)
    }
}

#[cfg(test)]
mod tests {
    use livspeil_apps::Installed;

    use super::*;

    #[test]
    fn an_app_installed_later_is_found_when_looked_for_again() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("applications");
        std::fs::create_dir(&folder).unwrap();
        let mut apps = Apps::default();
        let installed = Installed::new(vec![folder.clone()], None);
        let theme = Theme::default();
        let sizes = |row: f32| IconSizes {
            row: IconLayout::new(row, 2.0, &theme),
            large: IconLayout::new(44.0, 2.0, &theme),
        };
        apps.set(Catalog::read(installed), sizes(20.0));
        assert_eq!(apps.name_of("org.example.late"), "Late");
        assert!(apps.missed() && !apps.missed(), "once");
        assert!(!apps.refresh(sizes(20.0)), "nothing changed");
        let entry = "[Desktop Entry]\nType=Application\nName=Better late\nExec=true\n";
        std::fs::write(folder.join("org.example.late.desktop"), entry).unwrap();
        assert!(apps.refresh(sizes(20.0)));
        assert_eq!(apps.name_of("org.example.late"), "Better late");
        assert!(
            !apps.refresh(sizes(40.0)) && apps.icons.layout().map(|l| l.px) == Some(80),
            "another size"
        );
        // Another scheme's tile has other pictures.
        let light = Theme {
            scheme: livspeil_ui_theme::Scheme::Light,
            ..Theme::default()
        };
        assert!(apps.icons_are_for(sizes(40.0)));
        assert!(!apps.icons_are_for(IconSizes::of(&light, 2.0)));
        apps.refresh(IconSizes::of(&light, 2.0));
        assert!(apps.icons_are_for(IconSizes::of(&light, 2.0)));
        // So does another scale.
        assert!(!apps.icons_are_for(IconSizes::of(&light, 1.5)));
    }
}
