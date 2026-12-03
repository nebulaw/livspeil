// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Text a client gives the desktop (titles, application ids), cleaned
//! where it enters (desk spec, section 4), so no client can break or spoof
//! the title bar the desktop draws.

/// Whether `c` reorders the text around it: the bidirectional embeddings,
/// overrides and isolates (U+202A to U+202E, U+2066 to U+2069).
fn reorders(c: char) -> bool {
    matches!(c, '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
}

/// Whether `c` breaks or shifts a line: the C0 and C1 control characters
/// (tabs and line feeds among them), delete, and the line and paragraph
/// separators.
fn breaks(c: char) -> bool {
    c.is_control() || matches!(c, '\u{2028}' | '\u{2029}')
}

/// `text` as the desktop keeps it: the characters that reorder text are
/// dropped, each run of control characters becomes one space, and spaces
/// at either end are trimmed.
#[must_use]
pub fn clean_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut run = false;
    for c in text.chars().filter(|&c| !reorders(c)) {
        if breaks(c) {
            run = true;
            continue;
        }
        if run {
            out.push(' ');
            run = false;
        }
        out.push(c);
    }
    out.trim().to_owned()
}
