// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Which apps a query finds, and in which order.

use livspeil_apps::AppEntry;

/// How well `app` matches `query` (lower first), if it does. The query is
/// lowercased and trimmed, and not empty.
///
/// 0: the name is the query. 1: the name starts with it. 2: a word of the
/// name starts with it ("code" in "Visual Studio Code"). 3: the generic
/// name or a keyword starts with it, or a word of them does. 4: its
/// letters are in the name in order ("vsc", "frfx"). 5: they are in the
/// generic name in order.
fn tier(app: &AppEntry, query: &str) -> Option<u8> {
    let name = app.name.to_lowercase();
    if name == query {
        return Some(0);
    }
    if name.starts_with(query) {
        return Some(1);
    }
    if word_start(&name, query) {
        return Some(2);
    }
    let generic = app.generic_name.to_lowercase();
    let starts = |field: &str| field.starts_with(query) || word_start(field, query);
    if starts(&generic) || app.keywords.iter().any(|k| starts(&k.to_lowercase())) {
        return Some(3);
    }
    let letters: String = query.chars().filter(|c| !c.is_whitespace()).collect();
    if subsequence(&name, &letters) {
        return Some(4);
    }
    if subsequence(&generic, &letters) {
        return Some(5);
    }
    None
}

/// Whether `query` is in `text` where a word starts (after a character
/// that is not a letter or digit).
fn word_start(text: &str, query: &str) -> bool {
    text.match_indices(query).any(|(at, _)| {
        text[..at]
            .chars()
            .next_back()
            .is_none_or(|c| !c.is_alphanumeric())
    })
}

/// Whether the characters of `letters` are in `text` in order.
fn subsequence(text: &str, letters: &str) -> bool {
    let mut chars = text.chars();
    letters.chars().all(|l| chars.any(|c| c == l))
}

/// The indices of the `apps` that `query` finds, best first.
///
/// With an empty query: every app, the `recent` ones first (most recent
/// first), then the rest by name. Otherwise those that match (see the
/// tiers of the match), better tiers first; within a tier recent apps
/// first, then by name.
pub(super) fn rank(apps: &[AppEntry], query: &str, recent: &[String]) -> Vec<usize> {
    let query = query.trim().to_lowercase();
    let recency = |app: &AppEntry| {
        recent
            .iter()
            .position(|id| *id == app.id)
            .unwrap_or(usize::MAX)
    };
    let mut found: Vec<(u8, usize, String, usize)> = apps
        .iter()
        .enumerate()
        .filter_map(|(i, app)| {
            let tier = if query.is_empty() {
                0
            } else {
                tier(app, &query)?
            };
            Some((tier, recency(app), app.name.to_lowercase(), i))
        })
        .collect();
    found.sort();
    found.into_iter().map(|(.., i)| i).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(id: &str, name: &str, generic: &str, keywords: &[&str]) -> AppEntry {
        AppEntry {
            id: id.to_owned(),
            name: name.to_owned(),
            generic_name: generic.to_owned(),
            keywords: keywords.iter().map(|k| (*k).to_owned()).collect(),
            categories: Vec::new(),
            icon: None,
            exec: vec![name.to_lowercase()],
            terminal: false,
            try_exec: None,
            window_class: None,
        }
    }

    fn apps() -> Vec<AppEntry> {
        vec![
            app("alacritty.desktop", "Alacritty", "Terminal", &["shell"]),
            app(
                "code.desktop",
                "Visual Studio Code",
                "Text Editor",
                &["vscode"],
            ),
            app(
                "firefox.desktop",
                "Firefox",
                "Web Browser",
                &["internet", "www"],
            ),
            app("foot.desktop", "Foot", "Terminal", &["shell", "prompt"]),
            app("footclient.desktop", "Foot Client", "Terminal", &[]),
            app(
                "gimp.desktop",
                "GNU Image Manipulation Program",
                "Image Editor",
                &[],
            ),
            app("nautilus.desktop", "Files", "File Manager", &["folder"]),
        ]
    }

    fn names(query: &str, recent: &[&str]) -> Vec<String> {
        let apps = apps();
        let recent: Vec<String> = recent.iter().map(|s| (*s).to_owned()).collect();
        rank(&apps, query, &recent)
            .into_iter()
            .map(|i| apps[i].name.clone())
            .collect()
    }

    #[test]
    fn an_empty_query_puts_recent_apps_first() {
        assert_eq!(
            names("", &[]),
            [
                "Alacritty",
                "Files",
                "Firefox",
                "Foot",
                "Foot Client",
                "GNU Image Manipulation Program",
                "Visual Studio Code"
            ]
        );
        assert_eq!(
            names("  ", &["foot.desktop", "gone.desktop", "code.desktop"])[..3],
            ["Foot", "Visual Studio Code", "Alacritty"]
        );
    }

    #[test]
    fn names_before_words_before_other_fields_before_letters() {
        // Exact, then starts with.
        assert_eq!(names("foot", &[]), ["Foot", "Foot Client"]);
        // A name starting with it, a word of a name, a generic name.
        assert_eq!(names("fi", &[]), ["Files", "Firefox", "Foot Client"]);
        assert_eq!(names("client", &[]), ["Foot Client"]);
        assert_eq!(names("code", &[]), ["Visual Studio Code"]);
        // Generic names and keywords.
        assert_eq!(names("term", &[]), ["Alacritty", "Foot", "Foot Client"]);
        assert_eq!(names("www", &[]), ["Firefox"]);
        assert_eq!(names("web browser", &[]), ["Firefox"]);
        // Letters in order, in the name and then in the generic name.
        assert_eq!(names("vsc", &[]), ["Visual Studio Code"]);
        assert_eq!(names("frfx", &[]), ["Firefox"]);
        assert_eq!(names("imgedtr", &[]), ["GNU Image Manipulation Program"]);
        assert_eq!(names("zzz", &[]), Vec::<String>::new());
        // Case does not matter.
        assert_eq!(names("FIREFOX", &[]), ["Firefox"]);
    }

    #[test]
    fn the_better_match_wins_over_recency_but_recency_breaks_ties() {
        // "Files" starts with "f"; so do Firefox, Foot and Foot Client.
        assert_eq!(names("f", &[])[..2], ["Files", "Firefox"]);
        assert_eq!(names("f", &["foot.desktop"])[..2], ["Foot", "Files"]);
        // A recent app that only matches by its letters stays behind a
        // name that starts with the query.
        assert_eq!(
            names("fo", &["firefox.desktop"]),
            ["Foot", "Foot Client", "Files", "Firefox"]
        );
    }
}
