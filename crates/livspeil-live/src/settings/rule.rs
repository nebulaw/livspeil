// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! One window rule of `rules.toml` as the sheet shows and changes it: what
//! it matches (an app id or a title, as a pattern) and what it does (how
//! the window opens, its size when it floats, its workspace and its layer).
//!
//! A rule is read from the entry its file holds and written back into that
//! entry: the keys the sheet does not show (a second pattern, a key of a
//! later version) stay as they are. Whether the rule is good is
//! `Rules::parse`'s to say, when the store writes it.

use livspeil_settings::Value;

/// How a rule can open a window: as `rules.toml` writes it, and its words.
pub(super) const STATES: [(&str, &str); 3] = [
    ("floating", "Floating"),
    ("tiled", "Tiled"),
    ("filled", "Filled"),
];

/// The state that floats, the only one a size is for.
const FLOATING: &str = "floating";

/// The pattern keys of a rule's `match`, as the sheet's Match offers them.
const BY_APP: &str = "app_id";
const BY_TITLE: &str = "title";

/// A window rule, as the sheet changes it.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Rule {
    /// Whether it matches the title; the app id otherwise.
    pub(super) by_title: bool,
    /// The text it matches, `*` for any run and `?` for one character.
    pub(super) pattern: String,
    /// How it opens the window (`floating`), if it says.
    pub(super) state: Option<String>,
    /// The window's size, frame included: written only while it floats.
    pub(super) size: Option<(f64, f64)>,
    /// The workspace it opens on, from 1, if not the one shown.
    pub(super) workspace: Option<i64>,
    /// The layer it goes in, if not the windows'.
    pub(super) layer: Option<String>,
    /// The entry it was read from.
    entry: Vec<(String, Value)>,
    /// The pattern key it was read from.
    shown: &'static str,
}

impl Rule {
    /// A new rule: for an app, floating, as the prototype starts one.
    pub(super) fn new() -> Self {
        Rule {
            by_title: false,
            pattern: String::new(),
            state: Some(FLOATING.to_owned()),
            size: None,
            workspace: None,
            layer: None,
            entry: Vec::new(),
            shown: BY_APP,
        }
    }

    /// The rule a `[[rule]]` entry holds.
    pub(super) fn read(entry: &Value) -> Self {
        let matcher = entry.get("match");
        let text = |value: Option<&Value>| match value {
            Some(Value::Text(text)) => Some(text.clone()),
            _ => None,
        };
        let app = text(matcher.and_then(|m| m.get(BY_APP)));
        let title = text(matcher.and_then(|m| m.get(BY_TITLE)));
        let by_title = app.is_none() && title.is_some();
        let size = match entry.get("size") {
            Some(Value::List(sides)) => match sides.as_slice() {
                [Value::Number(w), Value::Number(h)] => Some((*w, *h)),
                _ => None,
            },
            _ => None,
        };
        let workspace = match entry.get("workspace") {
            #[allow(clippy::cast_possible_truncation)]
            Some(Value::Number(n)) if n.fract() == 0.0 => Some(*n as i64),
            _ => None,
        };
        let pairs = match entry {
            Value::Table(pairs) => pairs.clone(),
            _ => Vec::new(),
        };
        Rule {
            by_title,
            pattern: app.or(title).unwrap_or_default(),
            state: text(entry.get("state")),
            size,
            workspace,
            layer: text(entry.get("layer")),
            entry: pairs,
            shown: if by_title { BY_TITLE } else { BY_APP },
        }
    }

    /// The entry the file is to hold: the one it was read from with what
    /// the sheet shows changed, its other keys kept in their places.
    pub(super) fn entry(&self) -> Value {
        let mut pairs = self.entry.clone();
        let mut matcher = match self.entry.iter().find(|(k, _)| k == "match") {
            Some((_, Value::Table(pairs))) => pairs.clone(),
            _ => Vec::new(),
        };
        matcher.retain(|(k, _)| k != self.shown);
        let by = if self.by_title { BY_TITLE } else { BY_APP };
        put(&mut matcher, by, Some(Value::Text(self.pattern.clone())));
        put(&mut pairs, "match", Some(Value::Table(matcher)));
        put(&mut pairs, "state", self.state.clone().map(Value::Text));
        let size = self.size.filter(|_| self.floats());
        let size = size.map(|(w, h)| Value::List(vec![Value::Number(w), Value::Number(h)]));
        put(&mut pairs, "size", size);
        #[allow(clippy::cast_precision_loss)]
        let workspace = self.workspace.map(|n| Value::Number(n as f64));
        put(&mut pairs, "workspace", workspace);
        put(&mut pairs, "layer", self.layer.clone().map(Value::Text));
        Value::Table(pairs)
    }

    /// Whether it opens the window floating: only then does it have a
    /// size.
    pub(super) fn floats(&self) -> bool {
        self.state.as_deref() == Some(FLOATING)
    }

    /// What it matches, in words: `App` or `Title`.
    pub(super) fn matches_words(&self) -> &'static str {
        if self.by_title { "Title" } else { "App" }
    }

    /// How it opens the window, in words, with the size when it floats.
    pub(super) fn opens_words(&self) -> String {
        let Some(state) = self.state.as_deref() else {
            return "Not set".to_owned();
        };
        let words = STATES
            .iter()
            .find(|(s, _)| *s == state)
            .map_or_else(|| state.to_owned(), |(_, w)| (*w).to_owned());
        match self.size.filter(|_| self.floats()) {
            Some((w, h)) => format!("{words}, {} \u{d7} {}", side(w), side(h)),
            None => words,
        }
    }

    /// The workspace it opens on, in words.
    pub(super) fn workspace_words(&self) -> String {
        self.workspace
            .map_or_else(|| "Shown one".to_owned(), |n| n.to_string())
    }

    /// The layer it goes in, in words.
    pub(super) fn layer_words(&self) -> String {
        self.layer
            .as_deref()
            .map_or_else(|| "Windows".to_owned(), capitalised)
    }
}

/// `pairs` with `key` set to `value` where it is, or added at the end; or
/// without it, for `None`.
fn put(pairs: &mut Vec<(String, Value)>, key: &str, value: Option<Value>) {
    let at = pairs.iter().position(|(k, _)| k == key);
    match (at, value) {
        (Some(at), Some(value)) => pairs[at].1 = value,
        (None, Some(value)) => pairs.push((key.to_owned(), value)),
        (Some(at), None) => {
            pairs.remove(at);
        }
        (None, None) => {}
    }
}

/// A side in pixels, whole when it is.
pub(super) fn side(n: f64) -> String {
    if n.fract() == 0.0 {
        format!("{n:.0}")
    } else {
        n.to_string()
    }
}

/// `word` with its first letter a capital.
fn capitalised(word: &str) -> String {
    let mut chars = word.chars();
    chars.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(chars).collect()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(s: &str) -> Value {
        Value::Text(s.to_owned())
    }

    fn pip() -> Value {
        Value::Table(vec![
            (
                "match".to_owned(),
                Value::Table(vec![
                    ("title".to_owned(), text("Picture in picture*")),
                    ("app_id".to_owned(), text("player")),
                ]),
            ),
            ("state".to_owned(), text("floating")),
            (
                "size".to_owned(),
                Value::List(vec![Value::Number(480.0), Value::Number(270.0)]),
            ),
            ("layer".to_owned(), text("pinned")),
        ])
    }

    #[test]
    fn a_rule_reads_back_as_its_entry() {
        let rule = Rule::read(&pip());
        assert!(!rule.by_title, "the app id comes first");
        assert_eq!(rule.pattern, "player");
        assert_eq!(rule.opens_words(), "Floating, 480 \u{d7} 270");
        assert_eq!(rule.workspace_words(), "Shown one");
        assert_eq!(rule.layer_words(), "Pinned");
        assert_eq!(rule.entry(), pip());
    }

    #[test]
    fn a_size_is_kept_only_while_it_floats_and_a_second_pattern_stays() {
        let mut rule = Rule::read(&pip());
        rule.state = Some("tiled".to_owned());
        rule.workspace = Some(2);
        rule.pattern = "mpv".to_owned();
        let entry = rule.entry();
        assert_eq!(entry.get("size"), None);
        assert_eq!(entry.get("workspace"), Some(&Value::Number(2.0)));
        let matcher = entry.get("match").expect("its match");
        assert_eq!(matcher.get("app_id"), Some(&text("mpv")));
        assert_eq!(matcher.get("title"), Some(&text("Picture in picture*")));
        assert_eq!(Rule::read(&entry).opens_words(), "Tiled");
    }

    #[test]
    fn matching_the_title_instead_moves_the_pattern() {
        let mut rule = Rule::new();
        rule.pattern = "term".to_owned();
        let entry = rule.entry();
        assert_eq!(
            entry,
            Value::Table(vec![
                (
                    "match".to_owned(),
                    Value::Table(vec![("app_id".to_owned(), text("term"))])
                ),
                ("state".to_owned(), text("floating")),
            ])
        );
        let mut rule = Rule::read(&entry);
        rule.by_title = true;
        let matcher = rule.entry().get("match").cloned();
        assert_eq!(
            matcher,
            Some(Value::Table(vec![("title".to_owned(), text("term"))]))
        );
    }
}
