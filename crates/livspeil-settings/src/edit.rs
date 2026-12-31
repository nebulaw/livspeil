// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Reading and changing one setting in the text of its file.
//!
//! An edit changes the setting's key (and its mirrors) and nothing else:
//! the person's other keys, tables, order and comments stay, and a value
//! that is replaced keeps the comment beside it. Whether the new text is a
//! good file is the file's own parser's to say; the caller checks it
//! before writing (`specs/desk.md` 5d, 3).

use std::fmt;

use toml_edit::{Decor, DocumentMut, Item, Table, TableLike};

use crate::schema::{Kind, Setting};
use crate::value::Value;

/// Why a setting could not be read or changed in a file's text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EditError {
    /// The text is not TOML; the parser's words.
    Syntax(String),
    /// No file stores the setting: it is not built yet, or it is a fact.
    NotStored {
        /// The setting.
        key: &'static str,
    },
    /// The setting is a list, a fact or an action, not one value.
    NotEditable {
        /// The setting.
        key: &'static str,
    },
    /// The value given, or the one in the file, is not one the setting
    /// holds.
    WrongValue {
        /// The setting.
        key: &'static str,
        /// What it holds.
        expected: String,
    },
    /// The file has a value where a table goes on the setting's path, or a
    /// table where its value goes.
    Misplaced {
        /// The setting.
        key: &'static str,
        /// The dotted path that is in the way.
        at: String,
    },
}

impl fmt::Display for EditError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            EditError::Syntax(words) => f.write_str(words.trim_end()),
            EditError::NotStored { key } => write!(f, "{key} is not stored in a file yet"),
            EditError::NotEditable { key } => write!(f, "{key} is not one value"),
            EditError::WrongValue { key, expected } => write!(f, "{key} takes {expected}"),
            EditError::Misplaced { key, at } => {
                write!(f, "{key} cannot be written: `{at}` is in the way")
            }
        }
    }
}

impl std::error::Error for EditError {}

/// The setting's value in `text`, its default when the text does not set
/// it.
///
/// # Errors
/// The text is not TOML, the setting is not stored or not one value, or
/// the text holds a value of another kind.
pub fn read(text: &str, setting: &Setting) -> Result<Value, EditError> {
    let default = stored(setting)?;
    let document = parse(text)?;
    for path in paths(setting) {
        if let Some(item) = lookup(document.as_table(), path) {
            return value_of(setting, item);
        }
    }
    Ok(default)
}

/// `text` with the setting set to `value`. Its default removes the key,
/// as [`reset`] does: a default is never written, so one that depends on
/// another key (motion's per-kind `interrupt`) stays right.
///
/// # Errors
/// The text is not TOML, the setting is not stored or not one value,
/// `value` is not one it holds, or the file has something else on its
/// path.
pub fn set(text: &str, setting: &Setting, value: &Value) -> Result<String, EditError> {
    let default = stored(setting)?;
    check(setting, value)?;
    if *value == default {
        return reset(text, setting);
    }
    let Some(new) = toml_value(value) else {
        return reset(text, setting);
    };
    let mut document = parse(text)?;
    for path in paths(setting) {
        put(document.as_table_mut(), setting.key, path, new.clone())?;
    }
    Ok(document.to_string())
}

/// `text` without the setting's key (and its mirrors): its default again.
/// A table left empty goes too, unless it carries a comment.
///
/// # Errors
/// The text is not TOML, or the setting is not stored or not one value.
pub fn reset(text: &str, setting: &Setting) -> Result<String, EditError> {
    stored(setting)?;
    let mut document = parse(text)?;
    for path in paths(setting) {
        remove(document.as_table_mut(), path);
    }
    Ok(document.to_string())
}

/// The setting's default, if a file stores it as one value.
fn stored(setting: &Setting) -> Result<Value, EditError> {
    if setting.file.is_none() || setting.path.is_empty() {
        return Err(EditError::NotStored { key: setting.key });
    }
    setting
        .default_value()
        .ok_or(EditError::NotEditable { key: setting.key })
}

fn parse(text: &str) -> Result<DocumentMut, EditError> {
    text.parse::<DocumentMut>()
        .map_err(|e| EditError::Syntax(e.to_string()))
}

fn paths(setting: &Setting) -> impl Iterator<Item = &'static [&'static str]> {
    std::iter::once(setting.path).chain(setting.mirrors.iter().copied())
}

/// What the setting holds, in words.
fn expected(setting: &Setting) -> String {
    match setting.kind {
        Kind::Switch { .. } => "true or false".to_owned(),
        Kind::Number { .. } => "a number".to_owned(),
        Kind::Accent => "a colour, or neutral".to_owned(),
        Kind::Choice { options, .. } => {
            let words: Vec<String> = options
                .iter()
                .map(|p| p.value.value().to_string())
                .collect();
            match words.split_last() {
                Some((last, [])) => last.clone(),
                Some((last, rest)) => format!("{} or {last}", rest.join(", ")),
                None => "nothing".to_owned(),
            }
        }
        Kind::List | Kind::Info | Kind::Action { .. } => "no value".to_owned(),
    }
}

/// Whether `value` is one the setting holds.
fn check(setting: &Setting, value: &Value) -> Result<(), EditError> {
    let fits = match (setting.kind, value) {
        (Kind::Switch { .. }, Value::Bool(_)) | (Kind::Accent, Value::Color(_)) => true,
        (Kind::Number { .. }, Value::Number(n)) => n.is_finite(),
        (Kind::Choice { options, .. }, value) => options.iter().any(|p| p.value.value() == *value),
        _ => false,
    };
    if fits {
        Ok(())
    } else {
        Err(EditError::WrongValue {
            key: setting.key,
            expected: expected(setting),
        })
    }
}

/// The file's value for the setting, read as the setting's kind.
fn value_of(setting: &Setting, item: &Item) -> Result<Value, EditError> {
    use toml_edit::Value as Toml;
    let value = match (setting.kind, item.as_value()) {
        (Kind::Switch { .. }, Some(Toml::Boolean(b))) => Some(Value::Bool(*b.value())),
        (Kind::Number { .. } | Kind::Choice { .. }, Some(Toml::Integer(n))) => {
            Some(Value::Number(*n.value() as f64))
        }
        (Kind::Number { .. } | Kind::Choice { .. }, Some(Toml::Float(n))) => {
            Some(Value::Number(*n.value()))
        }
        (Kind::Choice { .. }, Some(Toml::String(s))) => Some(Value::Text(s.value().clone())),
        (Kind::Accent, Some(Toml::String(s))) => Some(Value::Color(Some(s.value().clone()))),
        _ => None,
    };
    value.ok_or_else(|| EditError::WrongValue {
        key: setting.key,
        expected: expected(setting),
    })
}

/// The value as its file writes it; `None` for neutral, which is no value.
/// A whole number is written as an integer, which every parser reads as a
/// number too, and a count must be.
fn toml_value(value: &Value) -> Option<toml_edit::Value> {
    /// Whole numbers up to this are exact as integers.
    const EXACT: f64 = 9_007_199_254_740_992.0;
    Some(match value {
        Value::Bool(b) => (*b).into(),
        Value::Number(n) if n.fract() == 0.0 && n.abs() < EXACT => (*n as i64).into(),
        Value::Number(n) => (*n).into(),
        Value::Text(text) | Value::Color(Some(text)) => text.as_str().into(),
        Value::Color(None) => return None,
    })
}

fn lookup<'d>(root: &'d Table, path: &[&str]) -> Option<&'d Item> {
    let (last, parents) = path.split_last()?;
    let mut table: &dyn TableLike = root;
    for part in parents {
        table = table.get(part)?.as_table_like()?;
    }
    table.get(last)
}

/// Write `value` at `path`, making the tables it needs.
fn put(
    root: &mut Table,
    key: &'static str,
    path: &[&str],
    value: toml_edit::Value,
) -> Result<(), EditError> {
    let misplaced = |depth: usize| EditError::Misplaced {
        key,
        at: path[..=depth].join("."),
    };
    let Some((last, parents)) = path.split_last() else {
        return Ok(());
    };
    let mut table: &mut dyn TableLike = root;
    for (depth, part) in parents.iter().enumerate() {
        if !table.contains_key(part) {
            let mut new = Table::new();
            new.set_implicit(true);
            table.insert(part, Item::Table(new));
        }
        table = table
            .get_mut(part)
            .and_then(Item::as_table_like_mut)
            .ok_or_else(|| misplaced(depth))?;
    }
    match table.get_mut(last) {
        None => {
            table.insert(last, Item::Value(value));
        }
        Some(Item::Value(old)) => {
            let decor = old.decor().clone();
            *old = value;
            *old.decor_mut() = decor;
        }
        Some(_) => return Err(misplaced(parents.len())),
    }
    Ok(())
}

/// Remove the value at `path`, and the tables it leaves empty that carry
/// no comment.
fn remove(table: &mut dyn TableLike, path: &[&str]) {
    match path {
        [] => {}
        [last] => {
            table.remove(last);
        }
        [first, rest @ ..] => {
            let Some(item) = table.get_mut(first) else {
                return;
            };
            let Some(child) = item.as_table_like_mut() else {
                return;
            };
            remove(child, rest);
            let empty = child.is_empty();
            if empty && !commented(item) {
                table.remove(first);
            }
        }
    }
}

/// Whether a table carries a comment of the person's, before or after its
/// header.
fn commented(item: &Item) -> bool {
    let has = |decor: &Decor| {
        [decor.prefix(), decor.suffix()]
            .into_iter()
            .flatten()
            .any(|raw| raw.as_str().is_some_and(|s| s.contains('#')))
    };
    match item {
        Item::Table(table) => has(table.decor()),
        Item::Value(value) => has(value.decor()),
        Item::None | Item::ArrayOfTables(_) => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schema::{Control, File, Scale, Unit};

    const SPEED: Setting = Setting::stored(
        File::Motion,
        "motion.overrides.windows.speed",
        &["overrides", "windows", "speed"],
        "Windows",
        Kind::Number {
            default: 1.0,
            min: 0.25,
            max: 4.0,
            step: None,
            scale: Scale::Log,
            unit: Unit::Times,
            control: Control::Stepper,
        },
    );

    #[test]
    fn s08_a_new_key_makes_its_tables_and_reset_removes_them() {
        let text = set("", &SPEED, &Value::Number(1.5)).unwrap();
        assert_eq!(text, "[overrides.windows]\nspeed = 1.5\n");
        assert_eq!(read(&text, &SPEED), Ok(Value::Number(1.5)));
        assert_eq!(reset(&text, &SPEED).unwrap(), "");
    }

    #[test]
    fn s08_a_replaced_value_keeps_its_comment() {
        let text = "[overrides.windows]\nspeed = 2.0 # quick\n";
        let text = set(text, &SPEED, &Value::Number(3.0)).unwrap();
        assert_eq!(text, "[overrides.windows]\nspeed = 3 # quick\n");
    }

    #[test]
    fn s08_an_inline_table_is_edited_in_place() {
        let text = "overrides = { windows = { speed = 2 } }\n";
        let text = set(text, &SPEED, &Value::Number(0.5)).unwrap();
        assert_eq!(read(&text, &SPEED), Ok(Value::Number(0.5)));
        assert!(text.starts_with("overrides = {"), "{text}");
    }

    #[test]
    fn s08_a_value_in_the_way_is_named() {
        let text = "overrides = 3\n";
        assert_eq!(
            set(text, &SPEED, &Value::Number(2.0)),
            Err(EditError::Misplaced {
                key: SPEED.key,
                at: "overrides".to_owned()
            })
        );
    }

    #[test]
    fn s08_a_commented_table_stays_when_emptied() {
        let text = "# mine\n[overrides.windows]\nspeed = 2\n";
        assert_eq!(
            reset(text, &SPEED).unwrap(),
            "# mine\n[overrides.windows]\n"
        );
    }

    #[test]
    fn s08_a_value_of_another_kind_is_refused() {
        assert!(matches!(
            set("", &SPEED, &Value::Bool(true)),
            Err(EditError::WrongValue { .. })
        ));
        assert!(matches!(
            set("", &SPEED, &Value::Number(f64::NAN)),
            Err(EditError::WrongValue { .. })
        ));
        assert!(matches!(
            read("[overrides.windows]\nspeed = \"fast\"\n", &SPEED),
            Err(EditError::WrongValue { .. })
        ));
    }
}
