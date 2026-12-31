// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Search over every setting: its label, description, key and the other
//! words people use for it, and its pane's name. Every word typed must be
//! found; the results are grouped by pane, in the sidebar's order.

use livspeil_settings::{Group, PANES, Pane, Setting};

/// The settings of one pane that match, or none when only the pane does.
#[derive(Debug)]
pub(super) struct Hits {
    pub(super) pane: &'static Pane,
    pub(super) settings: Vec<&'static Setting>,
}

/// What matches `query`.
pub(super) fn search(query: &str) -> Vec<Hits> {
    let query = query.to_lowercase();
    let words: Vec<&str> = query.split_whitespace().collect();
    if words.is_empty() {
        return Vec::new();
    }
    let found = |text: &str| words.iter().all(|w| text.contains(w));
    PANES
        .iter()
        .filter_map(|pane| {
            let settings: Vec<&'static Setting> = pane
                .settings()
                .filter(|s| found(&haystack(pane, s)))
                .collect();
            let about = format!("{} {}", pane.label, pane.intro.unwrap_or_default());
            let by_name = pane.group != Group::About && found(&about.to_lowercase());
            (!settings.is_empty() || by_name).then_some(Hits { pane, settings })
        })
        .collect()
}

/// The words a setting is found by, in lower case.
fn haystack(pane: &Pane, setting: &Setting) -> String {
    [
        setting.label,
        setting.description.unwrap_or_default(),
        setting.key,
        setting.synonyms,
        pane.label,
    ]
    .join(" ")
    .to_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys(query: &str) -> Vec<&'static str> {
        let hits = search(query);
        hits.iter()
            .flat_map(|h| h.settings.iter().map(|s| s.key))
            .collect()
    }

    #[test]
    fn every_word_must_be_found_in_any_of_the_words_of_a_setting() {
        assert!(search("  ").is_empty());
        let scale = keys("scale");
        assert!(scale.contains(&"display.scale"), "{scale:?}");
        assert!(
            keys("SCALE display")
                .iter()
                .all(|k| k.starts_with("display."))
        );
        assert!(keys("no such words").is_empty());
        // A pane's name alone finds the pane.
        let hits = search("bluetooth");
        assert!(hits.iter().any(|h| h.pane.id == "bluetooth"));
    }
}
