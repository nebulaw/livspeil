// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The Boxicons glyph that stands for an app in the launcher, from the
//! `Categories` of its desktop entry.

use crate::apps::AppEntry;

/// Categories of the freedesktop menu specification and their glyphs. The
/// first one an app has wins, so what an app is comes before the broad group
/// it is in: a browser is a globe before it is a network tool.
const GLYPHS: &[(&str, &str)] = &[
    ("TerminalEmulator", "filled/bx-terminal"),
    ("WebBrowser", "filled/bx-globe"),
    ("Email", "filled/bx-envelope"),
    ("InstantMessaging", "filled/bx-message-circle-dots-2"),
    ("Chat", "filled/bx-message-circle-dots-2"),
    ("FileManager", "filled/bx-folder"),
    ("Calculator", "filled/bx-calculator"),
    ("Calendar", "filled/bx-calendar"),
    ("Photography", "filled/bx-camera"),
    ("Game", "filled/bx-joystick"),
    // Code editors list both; a plain editor lists only the second.
    ("Development", "filled/bx-code"),
    ("TextEditor", "filled/bx-pencil"),
    ("Graphics", "filled/bx-image"),
    // Players of both list both: video is the more telling one.
    ("Video", "filled/bx-video"),
    ("Audio", "filled/bx-music"),
    ("AudioVideo", "filled/bx-music"),
    ("Education", "filled/bx-book-content"),
    ("Science", "filled/bx-book-content"),
    ("Office", "filled/bx-briefcase"),
    ("Settings", "filled/bx-gear"),
    ("System", "filled/bx-microchip"),
    ("Network", "filled/bx-globe"),
    ("Utility", "filled/bx-spanner"),
];

/// For a program that runs in a terminal and names no known category.
const TERMINAL: &str = "filled/bx-terminal";
/// For any other app.
const OTHER: &str = "filled/bx-window";

/// The icon name of the glyph for `app`; there always is one.
pub(crate) fn app_glyph(app: &AppEntry) -> &'static str {
    GLYPHS
        .iter()
        .find(|(category, _)| app.categories.iter().any(|c| c == category))
        .map_or(if app.terminal { TERMINAL } else { OTHER }, |(_, glyph)| {
            glyph
        })
}

#[cfg(test)]
mod tests {
    use livspeil_ui_icons::IconId;

    use super::*;
    use crate::apps::parse;

    fn glyph(body: &str) -> &'static str {
        let text = format!("[Desktop Entry]\nType=Application\nName=A\nExec=a\n{body}");
        app_glyph(&parse("a.desktop", &text).unwrap())
    }

    #[test]
    fn what_an_app_is_comes_before_its_broad_group() {
        assert_eq!(glyph("Categories=Network;WebBrowser;\n"), "filled/bx-globe");
        assert_eq!(
            glyph("Categories=System;TerminalEmulator;\n"),
            "filled/bx-terminal"
        );
        assert_eq!(
            glyph("Categories=AudioVideo;Audio;Video;Player;\n"),
            "filled/bx-video"
        );
        assert_eq!(
            glyph("Categories=TextEditor;Development;IDE;\n"),
            "filled/bx-code"
        );
        assert_eq!(glyph("Categories=Settings;System;\n"), "filled/bx-gear");
    }

    #[test]
    fn an_app_without_a_known_category_still_has_a_glyph() {
        for body in ["", "Categories=\n", "Categories=;;X-Mine;\n"] {
            assert_eq!(glyph(body), OTHER, "{body:?}");
            assert_eq!(glyph(&format!("{body}Terminal=true\n")), TERMINAL);
        }
    }

    #[test]
    fn every_glyph_is_embedded() {
        for name in GLYPHS.iter().map(|(_, g)| *g).chain([TERMINAL, OTHER]) {
            assert!(IconId::from_name(name).is_some(), "{name}");
        }
    }
}
