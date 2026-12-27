// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: MPL-2.0

//! Shortcuts in words or symbols, as menus show them.

use livspeil_ui_core::{Key, KeyLabels, Keymap, Keystroke, NamedKey};

/// Shortcut text of a keystroke in words (`Ctrl+Shift+Z`, `F10`, `Del`);
/// see [`format_keystroke_as`].
#[must_use]
pub fn format_keystroke(k: &Keystroke) -> String {
    format_keystroke_as(k, KeyLabels::Words)
}

/// Shortcut text of a keystroke in the convention `labels`:
///
/// - [`KeyLabels::Words`]: `Ctrl+Alt+Shift+Super+Z`, `Enter`, `Esc`,
///   `Del`, `PgUp`, `F10`.
/// - [`KeyLabels::Mac`]: modifier symbols in the order Control, Option,
///   Shift, Command and no separators (`⌃⌥⇧⌘Z`), keys as macOS menus show
///   them: Return `↩`, Tab `⇥`, Escape `⎋`, Delete (backspace) `⌫`,
///   forward delete `⌦`, arrows `←→↑↓`, Home `↖`, End `↘`, Page Up `⇞`,
///   Page Down `⇟`, `Space`, `F10`. Inter has every one of these glyphs.
#[must_use]
pub fn format_keystroke_as(k: &Keystroke, labels: KeyLabels) -> String {
    let mac = labels == KeyLabels::Mac;
    let mut s = String::new();
    for (on, word, symbol) in [
        (k.modifiers.ctrl, "Ctrl+", "\u{2303}"),
        (k.modifiers.alt, "Alt+", "\u{2325}"),
        (k.modifiers.shift, "Shift+", "\u{21E7}"),
        (k.modifiers.cmd, "Super+", "\u{2318}"),
    ] {
        if on {
            s.push_str(if mac { symbol } else { word });
        }
    }
    match k.key {
        Key::Char(c) => s.extend(c.to_uppercase()),
        Key::Named(NamedKey::F(n)) => s.push_str(&format!("F{n}")),
        Key::Named(n) => s.push_str(if mac { mac_key(n) } else { word_key(n) }),
        // Never bound, so never shown.
        Key::Unnamed => {}
    }
    s
}

fn word_key(n: NamedKey) -> &'static str {
    match n {
        NamedKey::Enter => "Enter",
        NamedKey::Tab => "Tab",
        NamedKey::Space => "Space",
        NamedKey::Escape => "Esc",
        NamedKey::Backspace => "Backspace",
        NamedKey::Delete => "Del",
        NamedKey::Left => "Left",
        NamedKey::Right => "Right",
        NamedKey::Up => "Up",
        NamedKey::Down => "Down",
        NamedKey::Home => "Home",
        NamedKey::End => "End",
        NamedKey::PageUp => "PgUp",
        NamedKey::PageDown => "PgDn",
        NamedKey::F(_) => "F",
    }
}

fn mac_key(n: NamedKey) -> &'static str {
    match n {
        NamedKey::Enter => "\u{21A9}",
        NamedKey::Tab => "\u{21E5}",
        NamedKey::Space => "Space",
        NamedKey::Escape => "\u{238B}",
        NamedKey::Backspace => "\u{232B}",
        NamedKey::Delete => "\u{2326}",
        NamedKey::Left => "\u{2190}",
        NamedKey::Right => "\u{2192}",
        NamedKey::Up => "\u{2191}",
        NamedKey::Down => "\u{2193}",
        NamedKey::Home => "\u{2196}",
        NamedKey::End => "\u{2198}",
        NamedKey::PageUp => "\u{21DE}",
        NamedKey::PageDown => "\u{21DF}",
        NamedKey::F(_) => "F",
    }
}

/// The shortcut text of `action` in words: its last global binding in
/// `keymap` (see [`shortcut_for_as`]).
#[must_use]
pub fn shortcut_for(keymap: &Keymap, action: &str) -> Option<String> {
    shortcut_for_as(keymap, action, KeyLabels::Words)
}

/// The shortcut text of `action` in the convention `labels` (menus use
/// [`App::key_labels`]).
#[must_use]
pub fn shortcut_for_as(keymap: &Keymap, action: &str, labels: KeyLabels) -> Option<String> {
    keymap
        .bindings()
        .iter()
        .rev()
        .find(|b| b.context.is_none() && &*b.action == action)
        .map(|b| format_keystroke_as(&b.keystroke, labels))
}
