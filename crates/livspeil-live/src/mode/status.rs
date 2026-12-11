// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The stage card's status strip (A33): where the pointer is in the
//! desktop's own coordinates and what window is under it. It changes only
//! when what it says changes, not on every pointer move.

use livspeil_ui_core::{Element, Model, Render, ViewContext, div, text};

/// What the strip says.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Status {
    /// The pointer on the frame, in desk pixels (whole), if it is on it.
    pub(super) at: Option<(i32, i32)>,
    /// The title of the window under the pointer.
    pub(super) window: Option<String>,
}

/// The strip, drawing `status`.
pub(super) struct StatusStrip {
    pub(super) status: Model<Status>,
}

impl Render for StatusStrip {
    fn render(&mut self, cx: &mut ViewContext<'_, Self>) -> Element {
        let colors = *cx.theme().colors();
        let status = self.status.read(cx).clone();
        let at = status
            .at
            .map_or_else(|| "off the frame".to_owned(), |(x, y)| format!("{x}, {y}"));
        let item = |key: &'static str, s: String, primary: bool| {
            text(s)
                .key(key)
                .name(key)
                .font_size(12.0)
                .text_color(if primary {
                    colors.text_secondary
                } else {
                    colors.text_tertiary
                })
                .truncate()
        };
        div()
            .name("debug-status")
            .w_full()
            .h_full()
            .flex_row()
            .items_center()
            .gap(16.0)
            .px(14.0)
            .child(item("status-pointer", at, true))
            .children(status.window.map(|w| item("status-window", w, false)))
    }
}
