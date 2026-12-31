// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The lists: the window rules, changed in their sheet ([`super::rules`]),
//! and the desktop's shortcuts, changed by pressing new keys
//! ([`super::shortcuts`]).

use livspeil_settings::{File, Setting};
use livspeil_ui_core::Element;

use super::look::{group, note};
use super::rows::{RowCx, row_frame};
use super::rules::rules_list;
use super::shortcuts::shortcuts_list;

/// The list `setting`, in a group of its own.
pub(super) fn list(cx: &RowCx<'_>, setting: &'static Setting) -> Element {
    match setting.file {
        Some(File::Rules) => rules_list(cx, setting),
        Some(File::Keymap) => shortcuts_list(cx, setting),
        _ => {
            let empty = match setting.plan.and_then(livspeil_settings::plan_note) {
                Some(note) => note.to_owned(),
                None => format!("No {}.", setting.label.to_lowercase()),
            };
            let row = row_frame(setting.key, cx.theme).child(note(
                empty,
                cx.theme.colors().text_secondary,
                cx.theme,
            ));
            group(vec![row], cx.theme).key(format!("list:{}", setting.key))
        }
    }
}
