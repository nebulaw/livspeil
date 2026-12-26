// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! What the app behind a window is called.

use std::collections::HashMap;

use livspeil_apps::{AppEntry, Installed, app_of};
use livspeil_desk::clean_text;

/// The most characters of a name that are shown.
const MOST: usize = 32;

/// The most apps that are remembered: an app names itself, and one that never
/// says the same is not kept.
const KNOWN: usize = 256;

/// The names of apps, by what their windows say they are.
#[derive(Debug, Default)]
pub(crate) struct Names {
    installed: Option<Installed>,
    entries: Vec<AppEntry>,
    known: HashMap<String, String>,
    /// An app was asked for that is not among the entries. It may have been
    /// installed since they were read.
    missed: bool,
}

impl Names {
    /// The names of the apps in `installed`, which are read now.
    pub(crate) fn new(mut installed: Installed) -> Self {
        Names {
            entries: installed.scan(),
            installed: Some(installed),
            ..Names::default()
        }
    }

    /// What the app whose windows say `app_id` is called. It reads nothing
    /// from the disk: it is asked while the desktop is drawn.
    pub(crate) fn of(&mut self, app_id: &str) -> String {
        if let Some(name) = self.known.get(app_id) {
            return name.clone();
        }
        let entry = app_of(&self.entries, app_id);
        let name = entry.map_or_else(|| from_id(app_id), |e| clean_text(&e.name));
        let name = shortened(&name);
        if self.known.len() < KNOWN {
            self.missed |= entry.is_none();
            self.known.insert(app_id.to_owned(), name.clone());
        }
        name
    }

    /// Whether [`Names::look_again`] may know more, once for each app that was
    /// missed.
    pub(crate) fn missed(&mut self) -> bool {
        std::mem::take(&mut self.missed) && self.installed.is_some()
    }

    /// Read the installed apps again if they changed, and whether they did.
    pub(crate) fn look_again(&mut self) -> bool {
        let changed = self.installed.as_mut().and_then(Installed::changed);
        let Some(entries) = changed else {
            return false;
        };
        self.entries = entries;
        self.known.clear();
        true
    }
}

/// A name for an app that is not installed as one: the last part of
/// "org.example.Editor", with a capital.
fn from_id(app_id: &str) -> String {
    let last = app_id.rsplit('.').find(|part| !part.trim().is_empty());
    let mut chars = last.unwrap_or("App").trim().chars();
    let first = chars.next().into_iter().flat_map(char::to_uppercase);
    first.chain(chars).collect()
}

fn shortened(name: &str) -> String {
    let mut chars = name.chars();
    let mut short: String = chars.by_ref().take(MOST).collect();
    if chars.next().is_some() {
        short.push('…');
    }
    short
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_app_without_an_entry_has_a_name_too() {
        for (id, name) in [
            ("org.gnome.Nautilus", "Nautilus"),
            ("foot", "Foot"),
            ("", "App"),
            ("org.example.", "Example"),
            ("ßa", "SSa"),
        ] {
            assert_eq!(Names::default().of(id), name, "{id}");
        }
        let long = Names::default().of(&"x".repeat(500));
        assert_eq!(long.chars().count(), MOST + 1);
    }

    #[test]
    fn an_installed_app_has_its_own_name() {
        let entry = "[Desktop Entry]\nType=Application\nName=Firefox Web Browser\nExec=firefox\n";
        let mut names = Names {
            entries: vec![livspeil_apps::parse("firefox.desktop", entry).unwrap()],
            ..Names::default()
        };
        assert_eq!(names.of("firefox"), "Firefox Web Browser");
        for i in 0..10_000 {
            names.of(&i.to_string());
        }
        assert!(names.known.len() <= KNOWN, "bounded");
    }
    /// A shortcut to a page has the browser's window class, and is before it
    /// in the list. A name is one line, read the way it is written.
    #[test]
    fn the_app_itself_comes_before_a_shortcut_in_it() {
        let entry = |id: &str, name: &str| {
            let text = format!(
                "[Desktop Entry]\nType=Application\nName={name}\nExec=firefox\nStartupWMClass=firefox\n"
            );
            livspeil_apps::parse(id, &text).unwrap()
        };
        let mut names = Names {
            entries: vec![
                entry("banking.desktop", "Banking"),
                entry("firefox.desktop", "Fire\\nfox\u{202e}"),
            ],
            ..Names::default()
        };
        assert_eq!(names.of("firefox"), "Fire fox");
        assert!(!names.missed());
    }

    #[test]
    fn an_app_installed_later_is_found_when_looked_for_again() {
        let dir = tempfile::tempdir().unwrap();
        let apps = dir.path().join("applications");
        std::fs::create_dir(&apps).unwrap();
        let mut names = Names::new(Installed::new(vec![apps.clone()], None));
        assert_eq!(names.of("org.example.late"), "Late");
        assert!(names.missed() && !names.missed(), "once");
        assert!(!names.look_again(), "nothing changed");
        let entry = "[Desktop Entry]\nType=Application\nName=Better late\nExec=true\n";
        std::fs::write(apps.join("org.example.late.desktop"), entry).unwrap();
        assert!(names.look_again());
        assert_eq!(names.of("org.example.late"), "Better late");
    }
}
