// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The toolbar over a pane, in the window's bar: back and forward, the
//! pane's name once its heading has scrolled away, and the host Livspeil
//! runs as. A view of its own, so scrolling draws only it again.

use livspeil_ui_core::{Element, Render, ViewContext, div, text};
use livspeil_ui_widgets::{IconButton, IconSize};

use super::look::{glyph, hair, note, sizes};
use super::shared::Shared;
use crate::HostMode;

/// The toolbar.
pub(super) struct Toolbar {
    pub(super) shared: Shared,
}

impl Render for Toolbar {
    fn render(&mut self, cx: &mut ViewContext<'_, Self>) -> Element {
        let shared = &self.shared;
        let theme = cx.theme().clone();
        let c = theme.colors();
        let offset = shared.scroll.read(cx).offset().y;
        let nav = shared.nav.read(cx);
        let titled = offset > sizes(&theme).titled_after;
        let (back, forward) = (nav.can_go_back(), nav.can_go_forward());
        let title = nav.title();
        let (go_back, go_forward) = (shared.clone(), shared.clone());
        let mut bar = div()
            .key("toolbar")
            .name("settings-toolbar")
            .flex_row()
            .items_center()
            .gap(4.0)
            .h(sizes(&theme).toolbar_height)
            .grow()
            .px(10.0)
            .child(
                IconButton::new("basic/bx-chevron-left", "Back")
                    .size(IconSize::S16)
                    .disabled(!back)
                    .on_click(move |_, cx| go_back.back(cx))
                    .render(&theme),
            )
            .child(
                IconButton::new("basic/bx-chevron-right", "Forward")
                    .size(IconSize::S16)
                    .disabled(!forward)
                    .on_click(move |_, cx| go_forward.forward(cx))
                    .render(&theme),
            )
            .child(
                div().grow().px(6.0).child(
                    text(title)
                        .key("toolbar-title")
                        .font_size(15.0)
                        .font_weight(650.0)
                        .text_color(c.text_primary)
                        .truncate()
                        .opacity(if titled { 1.0 } else { 0.0 }),
                ),
            )
            .child(host_pill(shared.host, &theme));
        if titled {
            bar = bar.child(
                div()
                    .absolute(livspeil_ui_layout::Rect::new(
                        0.0,
                        sizes(&theme).toolbar_height - 1.0,
                        10_000.0,
                        1.0,
                    ))
                    .bg(hair(&theme)),
            );
        }
        bar
    }
}

/// The host Livspeil runs as, in a pill.
fn host_pill(host: HostMode, theme: &livspeil_ui_theme::Theme) -> Element {
    let c = theme.colors();
    let name = match host {
        HostMode::Augmented => "Demo",
        HostMode::Nested => "Window",
        HostMode::Session => "Seat",
    };
    div()
        .name("host-pill")
        .flex_row()
        .items_center()
        .gap(6.0)
        .h(24.0)
        .px(9.0)
        .rounded(12.0)
        .border(1.0, hair(theme))
        .child(glyph("desktop", 13.0, c.text_secondary))
        .child(note(name, c.text_secondary, theme))
}
