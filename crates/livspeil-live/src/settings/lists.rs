// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The lists: the window rules, edited in their sheet ([`super::rules`]),
//! and the desktop's shortcuts as the keymap binds them now.

use livspeil_settings::{File, Setting};
use livspeil_ui_core::{Element, div, text};
use livspeil_ui_theme::Theme;
use livspeil_ui_widgets::format_keystroke_as;

use super::look::{body, group, note};
use super::rows::{RowCx, row_frame};
use super::rules::rules_list;

/// The prefix of the desktop's own actions in the keymap.
const DESKTOP_ACTIONS: &str = "desk.";

/// The list `setting`, in a group of its own.
pub(super) fn list(cx: &RowCx<'_>, setting: &'static Setting) -> Element {
    let rows = match setting.file {
        Some(File::Rules) => return rules_list(cx, setting),
        Some(File::Keymap) => shortcuts(cx),
        _ => Vec::new(),
    };
    let rows = if rows.is_empty() {
        let empty = match setting.plan.and_then(livspeil_settings::plan_note) {
            Some(note) => note.to_owned(),
            None => format!("No {}.", setting.label.to_lowercase()),
        };
        vec![row_frame(setting.key, cx.theme).child(note(
            empty,
            cx.theme.colors().text_secondary,
            cx.theme,
        ))]
    } else {
        rows
    };
    group(rows, cx.theme).key(format!("list:{}", setting.key))
}

/// A row per binding of the desktop's actions: the action and its keys.
fn shortcuts(cx: &RowCx<'_>) -> Vec<Element> {
    let labels = cx.app.key_labels();
    let bindings = cx.app.keymap().bindings().iter();
    let desktop = bindings.filter(|b| b.action.starts_with(DESKTOP_ACTIONS) && b.context.is_none());
    desktop
        .map(|binding| {
            let keys = format_keystroke_as(&binding.keystroke, labels);
            row_frame(&format!("shortcut-{}", binding.action), cx.theme)
                .child(body(binding.action.to_string(), cx.theme).grow())
                .child(keycap(keys, cx.theme))
        })
        .collect()
}

/// Keys as a cap.
fn keycap(keys: String, theme: &Theme) -> Element {
    let c = theme.colors();
    div()
        .flex_row()
        .items_center()
        .h(24.0)
        .px(8.0)
        .rounded(theme.tokens.radii.sm)
        .bg(c.row_highlight.with_alpha(c.row_highlight.alpha * 0.6))
        .border(1.0, c.edge_unfocused)
        .child(
            text(keys)
                .font_size(theme.metrics().body - 1.0)
                .text_color(c.text_primary),
        )
}
