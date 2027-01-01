// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Reading and changing one setting in the text of its file.
//!
//! An edit changes the setting's key (and its mirrors) and nothing else:
//! the person's other keys, tables, order and comments stay, and a value
//! that is replaced keeps the comment beside it. Whether the new text is a
//! good file is the file's own parser's to say; the caller checks it
//! before writing (`specs/desk.md` 5d, 3).
//!
//! A list ([`Kind::List`]) is set as a whole, and only the entries that
//! differ change: adding, changing or removing one entry touches that
//! entry, so the other entries keep their comments, and a changed entry
//! keeps its keys that stay and the comments beside them.

use std::fmt;

use toml_edit::{ArrayOfTables, Decor, DocumentMut, InlineTable, Item, Table, TableLike};

use crate::schema::{Kind, ListOf, Setting};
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
    let mut document = parse(text)?;
    if let Kind::List(of) = setting.kind {
        put_list(document.as_table_mut(), setting, of, value)?;
        return Ok(document.to_string());
    }
    let Some(new) = toml_value(value) else {
        return reset(text, setting);
    };
    for path in paths(setting) {
        put(document.as_table_mut(), setting.key, path, new.clone())?;
    }
    Ok(document.to_string())
}

/// `text` without the setting's key (and its mirrors): its default again.
/// A list goes whole (no window rules, no shortcuts of the person's). A
/// comment on the key's line goes with it; one on lines of its own above
/// stays, above what follows. A table left empty goes too, unless it
/// carries a comment.
///
/// # Errors
/// The text is not TOML, or no file stores the setting.
pub fn reset(text: &str, setting: &Setting) -> Result<String, EditError> {
    placed(setting)?;
    let mut document = parse(text)?;
    for path in paths(setting) {
        if let Some(words) = remove(document.as_table_mut(), path) {
            // Nothing follows in its table: the words end the file.
            let trailing = document.trailing().as_str().unwrap_or_default();
            let trailing = format!("{trailing}{words}");
            document.set_trailing(trailing);
        }
    }
    Ok(document.to_string())
}

/// Whether a file stores the setting, at a place of its own.
fn placed(setting: &Setting) -> Result<(), EditError> {
    if setting.file.is_none() || setting.path.is_empty() {
        return Err(EditError::NotStored { key: setting.key });
    }
    Ok(())
}

/// The setting's default, if a file stores it as one value.
fn stored(setting: &Setting) -> Result<Value, EditError> {
    placed(setting)?;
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
        Kind::Family { .. } => "a family name, or Livspeil's".to_owned(),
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
        Kind::List(ListOf::Tables) => "a list of tables".to_owned(),
        Kind::List(ListOf::Keys) => "a table".to_owned(),
        Kind::Info | Kind::Action { .. } => "no value".to_owned(),
    }
}

/// Whether `value` is one the setting holds.
fn check(setting: &Setting, value: &Value) -> Result<(), EditError> {
    let fits = match (setting.kind, value) {
        (Kind::Switch { .. }, Value::Bool(_)) | (Kind::Accent, Value::Name(_)) => true,
        (Kind::Family { .. }, Value::Name(name)) => {
            name.as_deref().is_none_or(|n| !n.trim().is_empty())
        }
        (Kind::Number { .. }, Value::Number(n)) => n.is_finite(),
        (Kind::Choice { options, .. }, value) => options.iter().any(|p| p.value.value() == *value),
        (Kind::List(ListOf::Tables), Value::List(entries)) => entries
            .iter()
            .all(|e| matches!(e, Value::Table(_)) && writable(e)),
        (Kind::List(ListOf::Keys), table @ Value::Table(_)) => writable(table),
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

/// Whether a file can hold `value`: finite numbers, and no neutral accent
/// inside a list.
fn writable(value: &Value) -> bool {
    match value {
        Value::Number(n) => n.is_finite(),
        Value::Name(color) => color.is_some(),
        Value::Bool(_) | Value::Text(_) => true,
        Value::List(items) => items.iter().all(writable),
        Value::Table(pairs) => pairs.iter().all(|(_, v)| writable(v)),
    }
}

/// The file's value for the setting, read as the setting's kind.
fn value_of(setting: &Setting, item: &Item) -> Result<Value, EditError> {
    use toml_edit::Value as Toml;
    let wrong = || EditError::WrongValue {
        key: setting.key,
        expected: expected(setting),
    };
    match (setting.kind, item) {
        (Kind::List(ListOf::Tables), Item::ArrayOfTables(array)) => {
            let entries = array.iter().map(|t| table_value(t));
            return entries
                .collect::<Option<_>>()
                .map(Value::List)
                .ok_or_else(wrong);
        }
        (Kind::List(ListOf::Keys), item) => {
            let table = item.as_table_like().ok_or_else(wrong)?;
            return table_value(table).ok_or_else(wrong);
        }
        (Kind::List(_), _) => return Err(wrong()),
        _ => {}
    }
    let value = match (setting.kind, item.as_value()) {
        (Kind::Switch { .. }, Some(Toml::Boolean(b))) => Some(Value::Bool(*b.value())),
        (Kind::Number { .. } | Kind::Choice { .. }, Some(Toml::Integer(n))) => {
            Some(Value::Number(*n.value() as f64))
        }
        (Kind::Number { .. } | Kind::Choice { .. }, Some(Toml::Float(n))) => {
            Some(Value::Number(*n.value()))
        }
        (Kind::Choice { .. }, Some(Toml::String(s))) => Some(Value::Text(s.value().clone())),
        (Kind::Accent | Kind::Family { .. }, Some(Toml::String(s))) => {
            Some(Value::Name(Some(s.value().clone())))
        }
        _ => None,
    };
    value.ok_or_else(|| EditError::WrongValue {
        key: setting.key,
        expected: expected(setting),
    })
}

/// A table of the file as a [`Value::Table`]; `None` if it holds a value no
/// setting holds (a date).
fn table_value(table: &dyn TableLike) -> Option<Value> {
    let pairs = table.iter().map(|(key, item)| {
        let value = match item {
            Item::Value(value) => plain_value(value)?,
            Item::Table(table) => table_value(table)?,
            Item::ArrayOfTables(array) => Value::List(
                array
                    .iter()
                    .map(|t| table_value(t))
                    .collect::<Option<_>>()?,
            ),
            Item::None => return None,
        };
        Some((key.to_owned(), value))
    });
    pairs.collect::<Option<_>>().map(Value::Table)
}

/// A value of the file as a [`Value`]; `None` for a date.
fn plain_value(value: &toml_edit::Value) -> Option<Value> {
    use toml_edit::Value as Toml;
    Some(match value {
        Toml::String(s) => Value::Text(s.value().clone()),
        Toml::Integer(n) => Value::Number(*n.value() as f64),
        Toml::Float(n) => Value::Number(*n.value()),
        Toml::Boolean(b) => Value::Bool(*b.value()),
        Toml::Datetime(_) => return None,
        Toml::Array(items) => Value::List(items.iter().map(plain_value).collect::<Option<_>>()?),
        Toml::InlineTable(table) => table_value(table)?,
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
        Value::Text(text) | Value::Name(Some(text)) => text.as_str().into(),
        Value::Name(None) => return None,
        Value::List(items) => {
            let items = items.iter().map(toml_value).collect::<Option<Vec<_>>>()?;
            toml_edit::Value::Array(items.into_iter().collect())
        }
        Value::Table(pairs) => {
            let mut table = InlineTable::new();
            for (key, value) in pairs {
                table.insert(key, toml_value(value)?);
            }
            toml_edit::Value::InlineTable(table)
        }
    })
}

/// Set the list `setting` (of `of`) to `value`, changing only the entries
/// that differ.
fn put_list(
    root: &mut Table,
    setting: &Setting,
    of: ListOf,
    value: &Value,
) -> Result<(), EditError> {
    let key = setting.key;
    let path = setting.path;
    let wrong = || EditError::WrongValue {
        key,
        expected: expected(setting),
    };
    let misplaced = |depth: usize| EditError::Misplaced {
        key,
        at: path[..=depth].join("."),
    };
    let Some((last, parents)) = path.split_last() else {
        return Ok(());
    };
    let table = parent_table(root, parents, misplaced)?;
    match (of, value, table.get_mut(last)) {
        (ListOf::Tables, Value::List(entries), None) => {
            let mut array = ArrayOfTables::new();
            for entry in entries {
                array.push(new_table(entry).ok_or_else(wrong)?);
            }
            table.insert(last, Item::ArrayOfTables(array));
        }
        (ListOf::Tables, Value::List(entries), Some(Item::ArrayOfTables(array))) => {
            change_tables(array, entries).ok_or_else(wrong)?;
        }
        (ListOf::Keys, pairs @ Value::Table(_), None) => {
            table.insert(last, Item::Table(new_table(pairs).ok_or_else(wrong)?));
        }
        (ListOf::Keys, Value::Table(pairs), Some(item)) => {
            let keys = item
                .as_table_like_mut()
                .ok_or_else(|| misplaced(parents.len()))?;
            change_keys(keys, pairs).ok_or_else(wrong)?;
        }
        (_, _, Some(_)) => return Err(misplaced(parents.len())),
        _ => return Err(wrong()),
    }
    Ok(())
}

/// The table at `parents`, made where it is missing.
fn parent_table<'d>(
    root: &'d mut Table,
    parents: &[&str],
    misplaced: impl Fn(usize) -> EditError,
) -> Result<&'d mut dyn TableLike, EditError> {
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
    Ok(table)
}

/// A new table holding `entry`'s keys, in its order; `None` if `entry` is
/// not a table or holds what a file cannot.
fn new_table(entry: &Value) -> Option<Table> {
    let Value::Table(pairs) = entry else {
        return None;
    };
    let mut table = Table::new();
    for (key, value) in pairs {
        table.insert(key, Item::Value(toml_value(value)?));
    }
    Some(table)
}

/// Make `array` hold `entries`: the entries alike at its start and its end
/// stay as they are, those between are changed in place, and the rest are
/// added or removed there.
fn change_tables(array: &mut ArrayOfTables, entries: &[Value]) -> Option<()> {
    let old: Vec<Option<Value>> = array.iter().map(|t| table_value(t)).collect();
    let alike = |o: &Option<Value>, n: &Value| o.as_ref() == Some(n);
    let start = old
        .iter()
        .zip(entries)
        .take_while(|(o, n)| alike(o, n))
        .count();
    let most = old.len().min(entries.len()) - start;
    let end = old
        .iter()
        .rev()
        .zip(entries.iter().rev())
        .take(most)
        .take_while(|(o, n)| alike(o, n))
        .count();
    let (old_middle, new_middle) = (old.len() - start - end, entries.len() - start - end);
    for (offset, entry) in entries[start..start + new_middle].iter().enumerate() {
        let at = start + offset;
        if offset < old_middle {
            let Value::Table(pairs) = entry else {
                return None;
            };
            change_keys(array.get_mut(at)?, pairs)?;
        } else {
            array.insert(at, new_table(entry)?);
        }
    }
    for _ in new_middle..old_middle {
        array.remove(start + new_middle);
    }
    Some(())
}

/// Make `table` hold `pairs`: keys it does not hold go, values that differ
/// are replaced keeping the comments beside them, new keys are added.
fn change_keys(table: &mut dyn TableLike, pairs: &[(String, Value)]) -> Option<()> {
    let gone: Vec<String> = table
        .iter()
        .map(|(key, _)| key.to_owned())
        .filter(|key| !pairs.iter().any(|(k, _)| k == key))
        .collect();
    for key in gone {
        table.remove(&key);
    }
    for (key, value) in pairs {
        match table.get_mut(key) {
            Some(Item::Value(old)) => {
                if plain_value(old).as_ref() != Some(value) {
                    let decor = old.decor().clone();
                    *old = toml_value(value)?;
                    *old.decor_mut() = decor;
                }
            }
            Some(Item::Table(old)) => match value {
                Value::Table(pairs) => change_keys(old, pairs)?,
                _ => *table.get_mut(key)? = Item::Value(toml_value(value)?),
            },
            Some(item) => *item = Item::Value(toml_value(value)?),
            None => {
                table.insert(key, Item::Value(toml_value(value)?));
            }
        }
    }
    Some(())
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
    let table = parent_table(root, parents, misplaced)?;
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
/// no comment. The comment on lines of their own above it moves above what
/// follows it; with nothing after it in its table, those words are
/// returned.
fn remove(table: &mut dyn TableLike, path: &[&str]) -> Option<String> {
    match path {
        [] => None,
        [last] => {
            let above = comment_above(table, last);
            let next = table
                .iter()
                .map(|(k, _)| k)
                .skip_while(|k| k != last)
                .nth(1);
            let next = next.map(str::to_owned);
            table.remove(last);
            match next {
                Some(next) => {
                    keep_above(table, &next, &above?);
                    None
                }
                None => above,
            }
        }
        [first, rest @ ..] => {
            let item = table.get_mut(first)?;
            let child = item.as_table_like_mut()?;
            let left = remove(child, rest);
            let empty = child.is_empty();
            if empty && !commented(item) {
                table.remove(first);
            }
            left
        }
    }
}

/// The lines above `key` in `table` if a comment is among them: the
/// person's words on lines of their own, which stay when the key goes.
fn comment_above(table: &dyn TableLike, key: &str) -> Option<String> {
    let decor = match table.get(key)? {
        Item::Table(table) => table.decor(),
        Item::ArrayOfTables(_) | Item::None => return None,
        Item::Value(_) => table.key(key)?.leaf_decor(),
    };
    let prefix = decor.prefix()?.as_str()?;
    prefix.contains('#').then(|| prefix.to_owned())
}

/// Put `above` before what is above `key` in `table`.
fn keep_above(table: &mut dyn TableLike, key: &str, above: &str) {
    let prepend = |decor: &mut Decor| {
        let own = decor.prefix().and_then(|p| p.as_str()).unwrap_or_default();
        let joined = format!("{above}{own}");
        decor.set_prefix(joined);
    };
    match table.get_mut(key) {
        Some(Item::Table(child)) => prepend(child.decor_mut()),
        Some(Item::ArrayOfTables(array)) => {
            if let Some(first) = array.get_mut(0) {
                prepend(first.decor_mut());
            }
        }
        Some(Item::Value(_)) => {
            if let Some(mut found) = table.key_mut(key) {
                prepend(found.leaf_decor_mut());
            }
        }
        Some(Item::None) | None => {}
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
    use crate::schema::{Control, File, ListOf, Scale, Unit};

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

    const RULES: Setting = Setting::stored(
        File::Rules,
        "rules.rule",
        &["rule"],
        "Window rules",
        Kind::List(ListOf::Tables),
    );

    const BINDINGS: Setting = Setting::stored(
        File::Keymap,
        "keys.shortcuts",
        &["bindings"],
        "Shortcuts",
        Kind::List(ListOf::Keys),
    );

    /// A rule for windows whose app id is `app`, opening as `state`.
    fn rule(app: &str, state: &str) -> Value {
        Value::Table(vec![
            (
                "match".to_owned(),
                Value::Table(vec![("app_id".to_owned(), Value::Text(app.to_owned()))]),
            ),
            ("state".to_owned(), Value::Text(state.to_owned())),
        ])
    }

    fn rules(text: &str) -> Vec<Value> {
        match read(text, &RULES) {
            Ok(Value::List(entries)) => entries,
            other => panic!("{other:?}"),
        }
    }

    const MINE: &str = "# my rules\ndelay = 1\n\n# terminals\n[[rule]]\nmatch = { app_id = \"term\" } # mine\nstate = \"tiled\" # tiles\n\n# players\n[[rule]]\nmatch = { app_id = \"player\" }\nstate = \"floating\"\n";

    #[test]
    fn s38_a_rule_added_is_written_after_the_others_which_keep_their_comments() {
        let mut entries = rules(MINE);
        assert_eq!(entries.len(), 2);
        entries.push(rule("editor", "filled"));
        let text = set(MINE, &RULES, &Value::List(entries.clone())).unwrap();
        assert!(text.starts_with(MINE), "{text}");
        assert!(
            text.ends_with("[[rule]]\nmatch = { app_id = \"editor\" }\nstate = \"filled\"\n"),
            "{text}"
        );
        assert_eq!(rules(&text), entries);
    }

    #[test]
    fn s38_a_rule_changed_keeps_its_keys_that_stay_and_their_comments() {
        let mut entries = rules(MINE);
        entries[0] = rule("term", "floating");
        let text = set(MINE, &RULES, &Value::List(entries.clone())).unwrap();
        assert!(text.contains("# terminals\n[[rule]]\nmatch = { app_id = \"term\" } # mine\nstate = \"floating\" # tiles\n"), "{text}");
        assert!(text.contains("# players\n[[rule]]"), "{text}");
        assert_eq!(rules(&text), entries);
    }

    #[test]
    fn s38_a_rule_removed_takes_only_itself_and_the_last_removes_the_key() {
        let mut entries = rules(MINE);
        entries.remove(0);
        let text = set(MINE, &RULES, &Value::List(entries.clone())).unwrap();
        assert!(!text.contains("term"), "{text}");
        assert!(text.starts_with("# my rules\ndelay = 1\n"), "{text}");
        assert!(
            text.contains("# players\n[[rule]]\nmatch = { app_id = \"player\" }"),
            "{text}"
        );
        let text = set(&text, &RULES, &Value::List(Vec::new())).unwrap();
        assert_eq!(text, "# my rules\ndelay = 1\n");
    }

    #[test]
    fn s38_a_key_of_a_table_changes_alone() {
        let mine = "[bindings]\n\"ctrl-z\" = \"edit.undo\" # mine\n\"alt-f\" = \"desk.fill\"\n";
        let Ok(Value::Table(mut pairs)) = read(mine, &BINDINGS) else {
            panic!("a table");
        };
        pairs[1].0 = "alt-g".to_owned();
        pairs.push(("alt-f".to_owned(), Value::Text("none".to_owned())));
        let text = set(mine, &BINDINGS, &Value::Table(pairs)).unwrap();
        assert_eq!(
            text,
            "[bindings]\n\"ctrl-z\" = \"edit.undo\" # mine\n\"alt-f\" = \"none\"\nalt-g = \"desk.fill\"\n"
        );
        let empty = set(
            "",
            &BINDINGS,
            &Value::Table(vec![(
                "alt-k".to_owned(),
                Value::Text("desk.close".to_owned()),
            )]),
        );
        assert_eq!(empty.unwrap(), "[bindings]\nalt-k = \"desk.close\"\n");
    }

    #[test]
    fn s38_a_list_of_another_shape_is_refused() {
        assert!(matches!(
            set("", &RULES, &Value::List(vec![Value::Number(1.0)])),
            Err(EditError::WrongValue { .. })
        ));
        assert!(matches!(
            set("", &BINDINGS, &Value::List(Vec::new())),
            Err(EditError::WrongValue { .. })
        ));
        assert!(matches!(
            set("rule = 3\n", &RULES, &Value::List(vec![rule("a", "tiled")])),
            Err(EditError::Misplaced { .. })
        ));
    }

    #[test]
    fn s08_a_comment_on_lines_of_its_own_stays_when_the_key_goes() {
        let text = "[overrides.windows]\n# mine\nspeed = 2 # quick\nother = 1\n";
        assert_eq!(
            reset(text, &SPEED).unwrap(),
            "[overrides.windows]\n# mine\nother = 1\n"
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
