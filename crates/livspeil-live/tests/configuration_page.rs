// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The configuration reference (`docs/configuration.md`) names every key
//! the parsers accept (D100, A39).
//!
//! The keys are not listed here: each parser is asked. Every settings
//! parser refuses an unknown key with a mistake that lists the keys it
//! knows (serde's "expected one of", or "known: …"), so a key is put
//! where it is not allowed and the list is read back, section by section,
//! into tables, arrays of tables and maps of named tables. A key added to
//! a parser and not to the page fails here.

use std::collections::BTreeSet;

use livspeil_ui_theme::SettingKind;

/// A parser of one settings file: its mistake as text.
type Parse = fn(&str) -> Result<(), String>;

/// The name a map's own key (a profile's, a scheme's) is probed with, and
/// how the page writes such a key.
const NAMED: &str = "zz_name";
const NAMED_SHOWN: &str = "<name>";

/// How deep sections nest, at most (`profiles.<name>.micro.response`).
const DEPTH: usize = 4;

/// The keys listed in `mistake`, if it lists them.
fn listed(mistake: &str) -> Option<Vec<String>> {
    // Only a mistake about the key put there lists keys: "unknown variant
    // `x`, expected one of" lists a key's values, not keys.
    if !mistake.contains("zz_key`") || mistake.contains("unknown variant") {
        return None;
    }
    let list = if let Some(at) = mistake.find("expected one of ") {
        &mistake[at + "expected one of ".len()..]
    } else if let Some(at) = mistake.find("(known: ") {
        let rest = &mistake[at + "(known: ".len()..];
        &rest[..rest.find(')').unwrap_or(rest.len())]
    } else {
        let at = mistake.find("unknown field `zz_key`, expected ")?;
        &mistake[at + "unknown field `zz_key`, expected ".len()..]
    };
    let keys: Vec<String> = list
        .split([',', ' '])
        .map(|k| k.trim().trim_matches('`').trim_end_matches('.'))
        .filter(|k| !k.is_empty() && *k != "or")
        .map(str::to_owned)
        .collect();
    (!keys.is_empty()).then_some(keys)
}

/// The keys `parse` lists for a key put into the section that `opening`
/// opens, trying values of a few types (some parsers read the value
/// before the key).
fn keys_in(parse: Parse, opening: &str) -> Option<Vec<String>> {
    ["1", "[]", "\"x\"", "true"].iter().find_map(|value| {
        let text = format!("{opening}zz_key = {value}\n");
        parse(&text).err().as_deref().and_then(listed)
    })
}

/// Every key under the section `opening` opens (called `name`, shown as
/// `shown`), into `out` as dotted paths.
fn discover(
    parse: Parse,
    opening: &str,
    name: &str,
    shown: &str,
    depth: usize,
    out: &mut BTreeSet<String>,
) {
    let Some(keys) = keys_in(parse, opening) else {
        return;
    };
    for key in keys {
        let (child, child_shown) = if name.is_empty() {
            (key.clone(), key.clone())
        } else {
            (format!("{name}.{key}"), format!("{shown}.{key}"))
        };
        out.insert(child_shown.clone());
        if depth == 0 {
            continue;
        }
        // A table, an array of tables (at the top), or a map of named
        // tables.
        let table = format!("{opening}[{child}]\n");
        let array = format!("{opening}[[{child}]]\n");
        let named = format!("{opening}[{child}.{NAMED}]\n");
        if keys_in(parse, &table).is_some() {
            discover(parse, &table, &child, &child_shown, depth - 1, out);
        } else if name.is_empty() && keys_in(parse, &array).is_some() {
            discover(parse, &array, &child, &child_shown, depth - 1, out);
        } else if keys_in(parse, &named).is_some() {
            let named_name = format!("{child}.{NAMED}");
            let named_shown = format!("{child_shown}.{NAMED_SHOWN}");
            discover(parse, &named, &named_name, &named_shown, depth - 1, out);
        }
    }
}

/// The page's section about `file`.
fn section<'p>(page: &'p str, file: &str) -> &'p str {
    let heading = format!("## `{file}`");
    let start = page
        .find(&heading)
        .unwrap_or_else(|| panic!("the page has no section {heading}"));
    let rest = &page[start + heading.len()..];
    &rest[..rest.find("\n## ").unwrap_or(rest.len())]
}

fn seat(text: &str) -> Result<(), String> {
    livspeil_live::seat::parse_seat(text).map(drop)
}

fn rules(text: &str) -> Result<(), String> {
    livspeil_desk::Rules::parse(text)
        .map(drop)
        .map_err(|e| e.to_string())
}

fn theme(text: &str) -> Result<(), String> {
    livspeil_ui_theme::Theme::parse(text)
        .map(drop)
        .map_err(|e| e.to_string())
}

fn motion(text: &str) -> Result<(), String> {
    livspeil_ui_theme::MotionConfig::parse(text)
        .map(drop)
        .map_err(|e| e.to_string())
}

fn keymap(text: &str) -> Result<(), String> {
    livspeil_ui_core::Keymap::parse(text)
        .map(drop)
        .map_err(|e| e.to_string())
}

#[test]
fn the_configuration_page_names_every_key_the_parsers_accept() {
    let page = include_str!("../../../docs/configuration.md");
    let files: [(&str, Parse); 5] = [
        ("seat.toml", seat),
        ("rules.toml", rules),
        ("theme.toml", theme),
        ("motion.toml", motion),
        ("keymap.toml", keymap),
    ];
    let mut missing = Vec::new();
    for (file, parse) in files {
        let mut keys = BTreeSet::new();
        discover(parse, "", "", "", DEPTH, &mut keys);
        assert!(
            !keys.is_empty(),
            "{file}: the parser listed no keys: {keys:?}"
        );
        let text = section(page, file);
        for key in &keys {
            // The page names a key by its last part, alone or after its
            // section's: `speed`, `mouse.speed`, `radii.md`.
            let last = key.rsplit('.').next().unwrap_or(key);
            if last == "<name>" {
                continue;
            }
            // A section is named by its heading in an example (`[mouse]`,
            // `[[rule]]`) or by its keys' paths (`colors.<scheme>.…`).
            let named = text.contains(&format!("`{last}`"))
                || text.contains(&format!(".{last}`"))
                || text.contains(&format!("`{key}`"))
                || text.contains(&format!("[{key}]"))
                || text.contains(&format!("[{key}."))
                || text.contains(&format!("`{key}."));
            if !named {
                missing.push(format!("{file}: {key}"));
            }
        }
        eprintln!("{file}: {} keys: {keys:?}", keys.len());
    }
    assert!(
        missing.is_empty(),
        "docs/configuration.md does not name these keys: {missing:#?}"
    );
}

/// The page's row for a component setting is the code's own words.
#[test]
fn the_page_gives_every_component_setting_as_the_code_has_it() {
    // Its columns may be aligned with spaces.
    let page: Vec<String> = include_str!("../../../docs/configuration.md")
        .lines()
        .map(|line| line.split_whitespace().collect::<Vec<_>>().join(" "))
        .collect();
    let missing: Vec<String> = livspeil_ui_theme::Components::settings()
        .iter()
        .map(|s| {
            let (values, default) = match s.kind {
                SettingKind::Number { default, min, max } => (
                    format!("{min} to {max}"),
                    default.map_or("unset".to_owned(), |d| d.to_string()),
                ),
                SettingKind::Switch { default } => {
                    ("true or false".to_owned(), default.to_string())
                }
            };
            format!(
                "| `{}.{}` | {values} | {default} | {} |",
                s.table, s.name, s.about
            )
        })
        .filter(|row| !page.iter().any(|line| line == row))
        .collect();
    assert!(
        missing.is_empty(),
        "docs/configuration.md lacks these rows:\n{}",
        missing.join("\n")
    );
}
