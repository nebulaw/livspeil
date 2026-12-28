// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! How an app's icon is drawn.

use livspeil_ui_core::{Element, ImageData, div, icon, image};
use livspeil_ui_theme::Theme;

use crate::board::finder::NO_ICON;

/// The icon of an app, `side` wide and high; a plain tile with a window on it
/// for one that has none, or none yet read.
pub(crate) fn app_icon(data: Option<&ImageData>, side: f32, theme: &Theme) -> Element {
    match data {
        Some(data) => image(data.clone())
            .key("icon")
            .size(side, side)
            .hit_test(false),
        None => {
            let glyph = icon(NO_ICON)
                .size(side * 0.5, side * 0.5)
                .text_color(theme.colors().text_primary);
            tile(glyph, side, theme.colors().surface[3])
        }
    }
}

/// `glyph` in the middle of a tile of `color`. It is a little smaller than its
/// place, as apps draw their icons.
pub(crate) fn tile(glyph: Element, side: f32, color: livspeil_ui_theme::Color) -> Element {
    let inset = side * 0.047;
    let side = side - 2.0 * inset;
    div()
        .key("icon")
        .size(side, side)
        .rounded(side * 0.23)
        .flex_row()
        .items_center()
        .justify_center()
        .bg(color)
        .hit_test(false)
        .child(glyph.key("glyph").hit_test(false))
}
