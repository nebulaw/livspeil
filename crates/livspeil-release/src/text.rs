// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Text from files, Git and the command line made safe to show: a
//! terminal acts on control characters, so none passes.

use std::path::Path;

/// Characters a terminal acts on, or that reorder or break what is read:
/// controls, the bidi overrides and isolates, line and paragraph separators.
fn is_unsafe(c: char) -> bool {
    c.is_control()
        || matches!(
            c,
            '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{2028}' | '\u{2029}'
        )
}

/// `s` on one line, with a space for each character that is not safe to
/// show.
pub(crate) fn one_line(s: &str) -> String {
    s.chars()
        .map(|c| if is_unsafe(c) { ' ' } else { c })
        .collect::<String>()
        .trim()
        .to_owned()
}

/// `path` for people: as it is, with U+FFFD for each character that is not
/// safe to show in a terminal.
#[must_use]
pub fn shown_path(path: &Path) -> String {
    path.to_string_lossy()
        .chars()
        .map(|c| if is_unsafe(c) { '\u{fffd}' } else { c })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_a_terminal_acts_on_passes() {
        let hostile = "a\u{1b}]0;title\u{7}b\r\nc\u{9b}31m\u{202e}d\u{2028}e";
        for text in [one_line(hostile), shown_path(Path::new(hostile))] {
            assert!(!text.chars().any(is_unsafe), "{text:?}");
            assert!(text.contains('a') && text.contains('e'), "{text:?}");
        }
        assert_eq!(
            shown_path(Path::new("/home/ünï/a b")),
            "/home/ünï/a b",
            "ordinary text stays"
        );
    }
}
