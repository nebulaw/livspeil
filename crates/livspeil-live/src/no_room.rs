// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! What the person is told when the Floor has no room for an app's window.

use livspeil_floor::server::AppMemory;

use crate::live::{Notice, Topic};

/// The notice for an app whose window there is no room for in `memory` (A77,
/// A93): the app's own share is full (`of_app`), or all apps' together.
/// The Floor says so once while the app goes on being refused.
pub(crate) fn no_room_notice(memory: AppMemory, title: &str, app_id: &str, of_app: bool) -> Notice {
    let app = [title, app_id]
        .into_iter()
        .map(short_name)
        .find(|name| !name.is_empty())
        .map_or_else(
            || "an app".to_owned(),
            |name| format!("\u{201c}{name}\u{201d}"),
        );
    let text = if of_app {
        format!("The share of {app} is full. Close one of its windows to make room.")
    } else {
        format!("There is none left for {app}. Close a window to make room.")
    };
    Notice::Show {
        topic: Topic::Memory,
        title: Some(match memory {
            AppMemory::Graphics => "Not enough graphics memory",
            AppMemory::Shared => "Not enough memory",
        }),
        text,
        sticky: false,
    }
}

/// Whether `c` shows nothing itself and changes how, or whether, the text
/// around it reads: the bidirectional controls, the zero-width characters
/// and the tags. An app could reorder a notice with them or name itself
/// with nothing.
fn is_invisible(c: char) -> bool {
    matches!(
        c,
        '\u{ad}'
            | '\u{34f}'
            | '\u{61c}'
            | '\u{180e}'
            | '\u{200b}'..='\u{200f}'
            | '\u{202a}'..='\u{202e}'
            | '\u{2060}'..='\u{206f}'
            | '\u{feff}'
            | '\u{e0000}'..='\u{e007f}'
    )
}

/// `name`, which an app chose, on one line, without characters that do not
/// show, and cut to fit a notice.
fn short_name(name: &str) -> String {
    /// The most characters shown.
    const LONGEST: usize = 40;
    /// The most looked at, however long the name.
    const READ: usize = 4 * LONGEST;
    let name: String = name
        .chars()
        .take(READ)
        .filter(|&c| !is_invisible(c))
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let line = name.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.chars().count() <= LONGEST {
        return line;
    }
    let cut: String = line.chars().take(LONGEST - 1).collect();
    format!("{}\u{2026}", cut.trim_end())
}

#[cfg(test)]
mod tests {
    use super::{AppMemory, Notice, no_room_notice};

    fn text(title: &str, app_id: &str, of_app: bool) -> String {
        match no_room_notice(AppMemory::Graphics, title, app_id, of_app) {
            Notice::Show { text, .. } => text,
            Notice::Clear(topic) => panic!("clears {topic:?}"),
        }
    }

    /// N188 (A93): the notice says which memory is full: only the GPU's is
    /// "graphics".
    #[test]
    fn n188_the_notice_says_which_memory_is_full() {
        let title = |memory| match no_room_notice(memory, "Files", "", true) {
            Notice::Show { title, .. } => title,
            Notice::Clear(topic) => panic!("clears {topic:?}"),
        };
        assert_eq!(
            title(AppMemory::Graphics),
            Some("Not enough graphics memory")
        );
        assert_eq!(title(AppMemory::Shared), Some("Not enough memory"));
    }

    /// N188 (A77): the notice names the app and says whose window makes
    /// room; what the app calls itself stays one short line.
    #[test]
    fn n188_a_refused_windows_notice_names_the_app_and_what_helps() {
        assert_eq!(
            text("Files", "org.gnome.Nautilus", true),
            "The share of \u{201c}Files\u{201d} is full. Close one of its windows to make room."
        );
        assert_eq!(
            text(" \n", "steam", false),
            "There is none left for \u{201c}steam\u{201d}. Close a window to make room."
        );
        assert!(text("", "", false).contains("for an app."));
        assert_eq!(
            text("\u{202e}Fi\u{200b}les\u{2066}\u{feff}", "", true),
            text("Files", "", true),
            "nothing reorders or hides in it"
        );
        assert_eq!(
            text("\u{200b}\u{202e}\u{2069}", "steam", true),
            text("steam", "", true),
            "a name that shows nothing is none"
        );
        let long = text(&"a\nb ".repeat(10_000), "", true);
        assert!(long.contains("a b a b") && !long.contains('\n'));
        assert!(
            long.contains('\u{2026}') && long.chars().count() < 120,
            "{long}"
        );
    }
}
