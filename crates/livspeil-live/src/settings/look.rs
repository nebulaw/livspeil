// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The Settings app's sizes and the pieces its views share: the owner's
//! approved design (December 31), drawn with the theme's colours, radii and
//! type, so a theme changes it as it changes every app.

use livspeil_ui_core::{Element, SharedString, div, icon, text};
use livspeil_ui_layout::style::LengthPercentageAuto;
use livspeil_ui_theme::{Color, Theme};

/// The window, frame included.
pub(super) const WINDOW: (f32, f32) = (940.0, 680.0);
/// The sidebar's width.
pub(super) const SIDEBAR: f32 = 232.0;
/// The toolbar's height.
pub(super) const TOOLBAR: f32 = 44.0;
/// The widest a pane's column gets, padding included.
pub(super) const COLUMN: f32 = 660.0;
/// A pane's heading tile.
pub(super) const HEAD_TILE: f32 = 56.0;
/// A result group's tile.
pub(super) const RESULT_TILE: f32 = 18.0;
/// The scroll offset past which the pane's heading is out of sight and the
/// toolbar says its name.
pub(super) const TITLED_AFTER: f32 = 56.0;
/// How far a row's text starts in from its group's edge.
pub(super) const ROW_INSET: f32 = 14.0;

/// Text smaller than the body: a description, a note.
pub(super) fn small(theme: &Theme) -> f32 {
    (theme.metrics().body * 0.885 * 2.0).round() / 2.0
}

/// The faint line between rows and around groups.
pub(super) fn hair(theme: &Theme) -> Color {
    theme.colors().edge_unfocused
}

/// A Boxicons glyph by its name in the schema (`palette`), outlined.
pub(super) fn glyph(name: &str, side: f32, color: Color) -> Element {
    icon(format!("basic/bx-{name}"))
        .size(side, side)
        .text_color(color)
        .hit_test(false)
}

/// Text in the body size.
pub(super) fn body(words: impl Into<SharedString>, theme: &Theme) -> Element {
    text(words)
        .font_size(theme.metrics().body)
        .text_color(theme.colors().text_primary)
}

/// Smaller text in `color`.
pub(super) fn note(words: impl Into<SharedString>, color: Color, theme: &Theme) -> Element {
    text(words).font_size(small(theme)).text_color(color)
}

/// Rows on a raised surface, a line between each two.
pub(super) fn group(rows: Vec<Element>, theme: &Theme) -> Element {
    let mut group = div()
        .flex_col()
        .w_full()
        .bg(theme.colors().surface[1])
        .border(1.0, hair(theme))
        .rounded(theme.tokens.radii.md);
    for (index, row) in rows.into_iter().enumerate() {
        if index > 0 {
            group = group.child(separator(theme));
        }
        group = group.child(row);
    }
    group
}

/// The line between two rows, from where their text starts.
fn separator(theme: &Theme) -> Element {
    div()
        .flex_row()
        .w_full()
        .h(1.0)
        .child(div().w(ROW_INSET))
        .child(div().grow().h(1.0).bg(hair(theme)))
}

/// A section's heading, above its group.
pub(super) fn heading(words: &str, theme: &Theme) -> Element {
    margins(div().px(2.0), 0.0, 7.0).child(
        text(words.to_owned())
            .font_size(theme.metrics().body)
            .font_weight(600.0)
            .text_color(theme.colors().text_primary),
    )
}

/// `element`, as wide as `widest` at most and centred in what it is in.
pub(super) fn centred(element: Element, widest: f32) -> Element {
    element.style(|s| {
        s.max_size.width = LengthPercentageAuto::length(widest);
        s.margin.left = LengthPercentageAuto::auto();
        s.margin.right = LengthPercentageAuto::auto();
    })
}

/// `element` with `top` free above it and `bottom` below.
pub(super) fn margins(element: Element, top: f32, bottom: f32) -> Element {
    element.style(|s| {
        s.margin.top = LengthPercentageAuto::length(top);
        s.margin.bottom = LengthPercentageAuto::length(bottom);
    })
}
