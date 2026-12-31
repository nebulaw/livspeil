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
    /// The accent's: a colour as the theme writes one (`#a776e8`,
    /// `oklch(0.70 0.15 300)`), or `None` for neutral.
    Color(Option<String>),
}

impl fmt::Display for Value {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Value::Bool(b) => write!(f, "{b}"),
            Value::Number(n) => write!(f, "{n}"),
            Value::Text(text) => write!(f, "\"{text}\""),
            Value::Color(Some(color)) => write!(f, "\"{color}\""),
            Value::Color(None) => f.write_str("neutral"),
        }
    }
}
