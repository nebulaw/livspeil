// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The desktop as a view: the black backdrop and every window over it,
//! back to front.

use livspeil_desk::{Command, Rect, Surface};
use livspeil_ui_core::{Element, EventCx, Model, Render, ViewContext, div};
use livspeil_ui_theme::Color;

use crate::frame::{self, command};
use crate::keys;
use crate::live::Live;

/// The root view of Live Mode.
pub(crate) struct DesktopView {
    live: Model<Live>,
    /// Space kept free at the top for the host window's own buttons.
    inset: f32,
}

impl DesktopView {
    pub(crate) fn new(live: Model<Live>, inset: f32) -> Self {
        DesktopView { live, inset }
    }
}

/// Apply `make(focused window)` if a window has the keyboard.
fn on_focused(
    live: Model<Live>,
    cx: &mut EventCx<'_>,
    make: fn(livspeil_desk::SurfaceId) -> Command,
) {
    if let Some(id) = live.read(cx).desktop().focus() {
        command(live, cx, make(id));
    }
}

impl Render for DesktopView {
    fn render(&mut self, cx: &mut ViewContext<'_, Self>) -> Element {
        let theme = cx.theme().clone();
        let live = self.live;
        let viewport = cx.viewport();
        let area = Rect::new(
            0.0,
            self.inset,
            viewport.width,
            (viewport.height - self.inset).max(1.0),
        );
        // The workspace follows the window; this changes no view.
        live.update(cx, |l, _| l.set_area(area));
        let (surfaces, focus): (Vec<Surface>, _) = {
            let desktop = live.read(cx).desktop();
            (desktop.stack().cloned().collect(), desktop.focus())
        };
        let mut root = div()
            .name("desktop")
            .w_full()
            .h_full()
            .bg(Color::BLACK)
            // Desktop keys reach here from whatever is focused inside.
            .focusable()
            .on_action(keys::FILL, move |cx| {
                on_focused(live, cx, Command::ToggleFill)
            })
            .on_action(keys::CLOSE, move |cx| on_focused(live, cx, Command::Close));
        for surface in surfaces {
            let id = surface.id();
            let layer = cx.layer(&format!("window-{id}"));
            let content = live.update(cx, |l, _| l.content(id, &theme));
            root = root.child(frame::window(
                &surface,
                focus == Some(id),
                layer,
                live,
                content,
                &theme,
            ));
        }
        root
    }
}
