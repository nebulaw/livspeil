// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The colour scheme's control: a small picture of each scheme, a window on
//! its desktop, with its name under it; a ring stands around the chosen one.

use livspeil_settings::{Pick, Setting, Value};
use livspeil_ui_core::{Element, div, text};
use livspeil_ui_theme::Color;

use super::rows::RowCx;
use super::values::same;

/// A picture's size.
const THUMB: (f32, f32) = (74.0, 48.0);

/// The scheme each option shows, by its value: its desktop, its window,
/// the window's edge and the bar on it.
fn colours(value: &Value) -> (Color, Color, Color) {
    let light = matches!(value, Value::Text(t) if t == "light");
    if light {
        (
            Color::oklch(0.86, 0.0, 0.0, 1.0),
            Color::oklch(0.98, 0.0, 0.0, 1.0),
            Color::srgb(0.0, 0.0, 0.0, 0.16),
        )
    } else {
        (
            Color::BLACK,
            Color::oklch(0.15, 0.0, 0.0, 1.0),
            Color::srgb(1.0, 1.0, 1.0, 0.14),
        )
    }
}

/// The pictures of `options`, the one `now` holds chosen.
pub(super) fn thumbnails(
    cx: &RowCx<'_>,
    setting: &'static Setting,
    options: &'static [Pick],
    now: Option<&Value>,
) -> Element {
    let theme = cx.theme;
    let c = theme.colors();
    let mut row = div().flex_row().gap(14.0).name("scheme");
    for pick in options {
        let value = pick.value.value();
        let chosen = now.is_some_and(|now| same(now, &value));
        let (desktop, window, edge) = colours(&value);
        let bar = if matches!(&value, Value::Text(t) if t == "light") {
            Color::srgb(0.0, 0.0, 0.0, 0.45)
        } else {
            Color::srgb(1.0, 1.0, 1.0, 0.45)
        };
        let picture = div()
            .size(THUMB.0, THUMB.1)
            .rounded(8.0)
            .clip()
            .bg(desktop)
            .border(
                if chosen { 2.0 } else { 1.0 },
                if chosen {
                    c.text_primary
                } else {
                    c.edge_focused
                },
            )
            .child(
                div()
                    .absolute(livspeil_ui_layout::Rect::new(
                        10.0,
                        9.0,
                        THUMB.0 - 20.0,
                        THUMB.1,
                    ))
                    .bg(window)
                    .border(1.0, edge)
                    .rounded(5.0)
                    .child(
                        div()
                            .absolute(livspeil_ui_layout::Rect::new(7.0, 7.0, 24.0, 4.0))
                            .bg(bar)
                            .rounded(2.0),
                    ),
            );
        let shared = cx.shared.clone();
        let label = text(pick.label)
            .font_size(theme.metrics().body)
            .text_color(if chosen {
                c.text_primary
            } else {
                c.text_secondary
            });
        row = row.child(
            div()
                .key(format!("scheme-{}", pick.label))
                .name(format!("scheme:{}", pick.label))
                .flex_col()
                .items_center()
                .gap(6.0)
                .focusable()
                .focus_visual(|r| r.border_color(c.focus_ring))
                .semantics(|s| s.label(pick.label))
                .on_click(move |_, cx| shared.set(cx, setting, value.clone()))
                .child(picture)
                .child(label),
        );
    }
    row
}
