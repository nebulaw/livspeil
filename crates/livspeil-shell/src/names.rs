// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! What the app behind a window is called.

use std::collections::HashMap;

use livspeil_apps::{AppEntry, app_of};
use livspeil_desk::clean_text;

/// The most characters of a name that are shown.
const MOST: usize = 32;

/// The most apps that are remembered: an app names itself, and one that never
/// says the same is not kept.
const KNOWN: usize = 256;

/// The names of apps, by what their windows say they are.
#[derive(Debug, Default)]
pub(crate) struct Names {
    known: HashMap<String, (String, Option<String>)>,
    /// An app was asked for that is not among the entries. It may have been
    /// installed since they were read.
    missed: bool,
}

impl Names {
    /// What the app whose windows say `app_id` is called, if it is
    /// one of `entries`.
    pub(crate) fn of(&mut self, entries: &[AppEntry], app_id: &str) -> String {
        self.known(entries, app_id).0
    }

    /// Its desktop file id, if it is one of `entries`.
    pub(crate) fn id_of(&mut self, entries: &[AppEntry], app_id: &str) -> Option<String> {
        self.known(entries, app_id).1
    }

    fn known(&mut self, entries: &[AppEntry], app_id: &str) -> (String, Option<String>) {
        if let Some(known) = self.known.get(app_id) {
            return known.clone();
        }
        let entry = app_of(entries, app_id);
        let name = entry.map_or_else(|| from_id(app_id), |e| clean_text(&e.name));
        let known = (shortened(&name), entry.map(|e| e.id.clone()));
        if self.known.len() < KNOWN {
            self.missed |= entry.is_none();
            self.known.insert(app_id.to_owned(), known.clone());
        }
        known
    }

    /// Whether an app was asked for that is not among the entries, once for
    /// each.
    pub(crate) fn missed(&mut self) -> bool {
        std::mem::take(&mut self.missed)
    }

    /// The entries are others now.
    pub(crate) fn forget(&mut self) {
        self.known.clear();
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
            assert_eq!(Names::default().of(&[], id), name, "{id}");
        }
        let long = Names::default().of(&[], &"x".repeat(500));
        assert_eq!(long.chars().count(), MOST + 1);
    }

    #[test]
    fn an_installed_app_has_its_own_name() {
        let entry = "[Desktop Entry]\nType=Application\nName=Firefox Web Browser\nExec=firefox\n";
        let entries = [livspeil_apps::parse("firefox.desktop", entry).unwrap()];
        let mut names = Names::default();
        assert_eq!(names.of(&entries, "firefox"), "Firefox Web Browser");
        for i in 0..10_000 {
            names.of(&entries, &i.to_string());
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
        let entries = [
            entry("banking.desktop", "Banking"),
            entry("firefox.desktop", "Fire\\nfox\u{202e}"),
        ];
        let mut names = Names::default();
        assert_eq!(names.of(&entries, "firefox"), "Fire fox");
        assert!(!names.missed());
    }
}
