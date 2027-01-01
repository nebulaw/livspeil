// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! A setting's value, as read from its file or given to be written.

use std::fmt;

/// A setting's value.
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    /// A switch's.
    Bool(bool),
    /// A number's, or a choice's that the file writes as a number (the
    /// scale).
    Number(f64),
    /// A choice's that the file writes as a string.
    Text(String),
    /// A name the file writes as a string, or `None` for none written, so
    /// Livspeil's default: the accent's colour as the theme writes one
    /// (`#a776e8`, `oklch(0.70 0.15 300)`, `None` for neutral), a role's
    /// font family (`None` for Livspeil's).
    Name(Option<String>),
    /// A list of tables' (the window rules), each entry a [`Value::Table`];
    /// inside an entry, an array (a size).
    List(Vec<Value>),
    /// A table's, its keys in the file's order: a list of keys' (the
    /// keymap's bindings), or one entry of a list of tables (a rule).
    Table(Vec<(String, Value)>),
}

impl Value {
    /// The value of `key`, if this is a table that has it.
    #[must_use]
    pub fn get(&self, key: &str) -> Option<&Value> {
        match self {
            Value::Table(pairs) => pairs.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }
}

impl fmt::Display for Value {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Value::Bool(b) => write!(f, "{b}"),
            Value::Number(n) => write!(f, "{n}"),
            Value::Text(text) => write!(f, "\"{text}\""),
            Value::Name(Some(color)) => write!(f, "\"{color}\""),
            Value::Name(None) => f.write_str("default"),
            Value::List(items) => {
                f.write_str("[")?;
                for (index, item) in items.iter().enumerate() {
                    if index > 0 {
                        f.write_str(", ")?;
                    }
                    write!(f, "{item}")?;
                }
                f.write_str("]")
            }
            Value::Table(pairs) if pairs.is_empty() => f.write_str("{}"),
            Value::Table(pairs) => {
                f.write_str("{ ")?;
                for (index, (key, value)) in pairs.iter().enumerate() {
                    if index > 0 {
                        f.write_str(", ")?;
                    }
                    write!(f, "{key} = {value}")?;
                }
                f.write_str(" }")
            }
        }
    }
}
