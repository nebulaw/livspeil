// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Reading what an app sent (`com.canonical.dbusmenu`) into rows.

use std::collections::HashMap;

use livspeil_desk::clean_text;
use zbus::zvariant::{Array, Structure, Value};

use crate::menu::{Item, ItemId, Keys, Row, Rows};

/// What is asked of each item, and no more: some apps have pictures too.
pub(crate) const PROPERTIES: [&str; 8] = [
    "type",
    "label",
    "visible",
    "enabled",
    "children-display",
    "toggle-type",
    "toggle-state",
    "shortcut",
];

/// The most items of an app, how deep they go and how long their words are.
const MOST_ITEMS: usize = 2000;
const DEEPEST: usize = 8;
const LONGEST: usize = 256;
/// The most menus beside each other: each is laid out in the bar.
const MOST_TITLES: usize = 32;

/// An item as it is sent: its number, properties and children.
pub(crate) type Node<'a> = (i32, HashMap<String, Value<'a>>, Vec<Value<'a>>);

/// The rows of the menus that are called `tree`, from their root.
pub(crate) fn read(tree: u32, root: &Node<'_>) -> Vec<Row> {
    let mut left = MOST_ITEMS;
    let mut rows = children(tree, &root.2, DEEPEST, &mut left);
    let titles = rows.len();
    rows.truncate(MOST_TITLES);
    if left == 0 || titles > MOST_TITLES {
        tracing::warn!("an app's menus are cut: they are too many");
    }
    rows
}

fn children(tree: u32, nodes: &[Value<'_>], deeper: usize, left: &mut usize) -> Vec<Row> {
    let mut rows = Vec::new();
    for node in nodes {
        if *left == 0 {
            break;
        }
        *left -= 1;
        let Some(row) = child(tree, node, deeper, left) else {
            continue;
        };
        // One line between two rows, where some between are not shown.
        if row != Row::Separator || !matches!(rows.last(), None | Some(Row::Separator)) {
            rows.push(row);
        }
    }
    if rows.last() == Some(&Row::Separator) {
        rows.pop();
    }
    rows
}

/// One row, if it is to be seen.
fn child(tree: u32, node: &Value<'_>, deeper: usize, left: &mut usize) -> Option<Row> {
    let node = <&Structure<'_>>::try_from(inner(node)).ok()?;
    let [
        Value::I32(item),
        Value::Dict(properties),
        Value::Array(nodes),
    ] = node.fields()
    else {
        return None;
    };
    let property = |name: &str| {
        let named = |key: &Value<'_>| matches!(key, Value::Str(s) if s.as_str() == name);
        let mut all = properties.iter();
        all.find(|(key, _)| named(key))
            .map(|(_, value)| inner(value))
    };
    let text = |name| match property(name) {
        Some(Value::Str(s)) => s.to_string(),
        _ => String::new(),
    };
    let is_off = |name| property(name) == Some(&Value::Bool(false));

    if is_off("visible") {
        return None;
    }
    if text("type") == "separator" {
        return Some(Row::Separator);
    }
    let (id, enabled) = (ItemId::new(tree, *item), !is_off("enabled"));
    let label = words(&text("label"));
    if label.is_empty() {
        return None;
    }
    if text("children-display") == "submenu" || !nodes.is_empty() {
        let deeper = deeper.checked_sub(1)?;
        let rows = children(tree, nodes.inner(), deeper, left);
        return Some(Row::Submenu {
            id,
            label,
            enabled,
            // One that is empty may only be waiting to be opened.
            rows: match rows.is_empty() {
                true => Rows::Waiting,
                false => Rows::Known(rows),
            },
        });
    }
    let checked = !text("toggle-type").is_empty();
    Some(Row::Item(Item {
        id,
        label,
        enabled,
        checked: checked.then(|| property("toggle-state") == Some(&Value::I32(1))),
        keys: property("shortcut").and_then(|keys| match keys {
            Value::Array(all) => shortcut(all),
            _ => None,
        }),
    }))
}

/// What a variant in a variant holds.
fn inner<'a, 'v>(value: &'a Value<'v>) -> &'a Value<'v> {
    let mut value = value;
    while let Value::Value(v) = value {
        value = v;
    }
    value
}

/// The words of an item without the mark of its letter: `_File` is File, and
/// `a__b` is a_b.
fn words(label: &str) -> String {
    let mut out = String::new();
    let mut chars = label.chars().take(LONGEST);
    while let Some(c) = chars.next() {
        match c {
            '_' => out.extend(chars.next()),
            c => out.push(c),
        }
    }
    clean_text(&out)
}

/// The first way to press it: `[["Control", "Shift", "n"]]`.
fn shortcut(all: &Array<'_>) -> Option<Keys> {
    let Value::Array(first) = inner(all.inner().first()?) else {
        return None;
    };
    let mut keys = Keys::default();
    for key in first.inner() {
        let Value::Str(key) = inner(key) else {
            return None;
        };
        match key.as_str() {
            "Control" => keys.ctrl = true,
            "Alt" => keys.alt = true,
            "Shift" => keys.shift = true,
            "Super" => keys.logo = true,
            key if keys.key.is_empty() && key.len() <= LONGEST => {
                keys.key = clean_text(key).to_lowercase();
            }
            _ => return None,
        }
    }
    (!keys.key.is_empty()).then_some(keys)
}

#[cfg(test)]
mod tests;
