// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The Debug mode's Input tab (A28f): where the pointer is and who holds
//! it, which element has the keys, and the last [`RECENT`] key, button and
//! scroll events, recorded by the mode only while its panels are up.
//!
//! What is typed stays private: a character key (or Space) without a
//! modifier other than Shift is recorded as "a character", never which one, so text typed into an app
//! (a password) never reaches the report or a save. Named keys (arrows,
//! Escape) and keys with a modifier (shortcuts) are recorded as written in
//! keymaps. Pointer moves are counted, not listed.

use std::collections::VecDeque;

use livspeil_inspect::{Inspector, Subject};
use livspeil_ui_core::{App, Key, KeyEvent, Keystroke, NamedKey, PointerEvent, PointerKind};

use crate::Live;

/// Events kept.
pub(super) const RECENT: usize = 32;

/// The input the mode saw while open.
#[derive(Debug, Default)]
pub(super) struct InputLog {
    recent: VecDeque<String>,
    moves: u64,
}

impl InputLog {
    fn push(&mut self, line: String) {
        if self.recent.len() == RECENT {
            self.recent.pop_front();
        }
        self.recent.push_back(line);
    }

    /// A key event, private keys hidden.
    pub(super) fn key(&mut self, event: &KeyEvent) {
        let stroke = Keystroke {
            key: event.key,
            modifiers: event.modifiers,
        };
        let shown = match event.key {
            Key::Char(_) | Key::Named(NamedKey::Space) if !shortcut(&stroke) => {
                "a character".to_owned()
            }
            _ => stroke.to_string(),
        };
        let state = match (event.pressed, event.repeat) {
            (true, true) => "repeat",
            (true, false) => "down",
            (false, _) => "up",
        };
        self.push(format!("key {shown} {state}"));
    }

    /// A pointer event, with the element under it.
    pub(super) fn pointer(&mut self, event: &PointerEvent, under: Option<String>) {
        let what = match event.kind {
            PointerKind::Move => {
                self.moves += 1;
                return;
            }
            PointerKind::Down(button) => format!("{button:?} down"),
            PointerKind::Up(button) => format!("{button:?} up"),
            PointerKind::Scroll(delta) => format!("scroll {delta:?}"),
        };
        let at = event.position;
        let under = under.map_or_else(String::new, |u| format!(" on {u}"));
        self.push(format!("{what} at {:.0},{:.0}{under}", at.x, at.y));
    }

    /// Forget what was seen (the mode closed).
    pub(super) fn clear(&mut self) {
        self.recent.clear();
        self.moves = 0;
    }
}

/// Whether `stroke` is a shortcut: a modifier other than Shift is held.
fn shortcut(stroke: &Keystroke) -> bool {
    let m = stroke.modifiers;
    m.ctrl || m.alt || m.cmd
}

/// The Input tab's report: the state now, then the recent events, newest
/// first.
pub(super) fn report(app: &App, live: &Live, log: &InputLog, out: &mut Inspector<'_>) {
    out.row(
        "pointer",
        app.pointer_position().map_or_else(
            || "outside".to_owned(),
            |p| format!("{:.0},{:.0}", p.x, p.y),
        ),
    );
    out.row("pointer hold", format!("{:?}", app.pointer_grab()));
    let focused = app.focused().and_then(|id| app.label(id));
    out.row(
        "keys go to",
        focused.unwrap_or_else(|| "nothing".to_owned()),
    );
    out.row(
        "focus ring",
        if app.focus_visible() {
            "shown"
        } else {
            "hidden"
        },
    );
    match live.desktop().focus() {
        Some(surface) => {
            out.row_about("focused window", surface, Subject::Surface(surface.bits()));
        }
        None => {
            out.row("focused window", "none");
        }
    }
    out.section("recent input", log.recent.len(), None, |out| {
        out.row("pointer moves", log.moves);
        for line in log.recent.iter().rev() {
            out.row("", line);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use livspeil_ui_core::Modifiers;

    fn key(key: Key, modifiers: Modifiers) -> KeyEvent {
        KeyEvent {
            key,
            modifiers,
            pressed: true,
            repeat: false,
            scancode: None,
        }
    }

    #[test]
    fn typed_characters_stay_private_and_shortcuts_are_named() {
        let mut log = InputLog::default();
        log.key(&key(Key::Char('p'), Modifiers::default()));
        log.key(&key(
            Key::Char('P'),
            Modifiers {
                shift: true,
                ..Modifiers::default()
            },
        ));
        log.key(&key(
            Key::Char('z'),
            Modifiers {
                ctrl: true,
                ..Modifiers::default()
            },
        ));
        log.key(&key(Key::Named(NamedKey::Escape), Modifiers::default()));
        let lines: Vec<_> = log.recent.iter().cloned().collect();
        assert_eq!(lines[0], "key a character down");
        assert_eq!(lines[1], "key a character down", "shift is not a shortcut");
        assert!(
            lines[2].contains('z') && lines[2].starts_with("key ctrl"),
            "{lines:?}"
        );
        assert!(lines[3].starts_with("key esc"), "{lines:?}");
        for _ in 0..RECENT * 2 {
            log.key(&key(Key::Char('x'), Modifiers::default()));
        }
        assert_eq!(log.recent.len(), RECENT, "bounded");
    }
}
