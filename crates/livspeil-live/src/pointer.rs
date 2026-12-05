// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Live's pointer on the real seat (spec slice T2): no outer desktop draws
//! one there, so Live does, above everything (the desktop, the launcher,
//! menus, toasts).
//!
//! The arrow is two icons of the set, `lv-pointer-edge` dark and
//! `lv-pointer` light inside it, in a layer of its own: a move only
//! changes the layer's transform, so nothing is laid out again. It never
//! takes a hit (what is under it gets the pointer), and it hides while the
//! pointer is locked for an app (a game holding it).

use livspeil_ui_core::{
    Element, Layer, Phase, PointerFilter, PointerGrab, Render, View, ViewContext, div, icon,
};
use livspeil_ui_layout::{Point, Rect, Transform2D, Vec2};
use livspeil_ui_widgets::WidgetRoot;

/// The arrow's size, in logical pixels.
pub const POINTER_SIZE: f32 = 24.0;

/// Where the tip is in the arrow's box (`lv-pointer-edge` has it at 3,
/// 1.5 of 24).
const HOTSPOT: Vec2 = Vec2::new(POINTER_SIZE * 3.0 / 24.0, POINTER_SIZE * 1.5 / 24.0);

/// The layer's transform for the pointer at `at`.
fn place(at: Point) -> Transform2D {
    Transform2D::translate(Vec2::new(at.x - HOTSPOT.x, at.y - HOTSPOT.y))
}

/// Move `layer` to the pointer, hidden while it is locked or not known yet.
fn follow(app: &mut livspeil_ui_core::App, layer: Layer) {
    let shown = app.pointer_grab() != PointerGrab::Locked;
    match app.pointer_position() {
        Some(at) if shown => {
            layer.set_transform(app, place(at));
            layer.set_opacity(app, 1.0);
        }
        _ => {
            layer.set_opacity(app, 0.0);
        }
    }
}

/// The app's root on the seat: the widget root, and the pointer above it.
pub(crate) struct SeatPointer {
    content: View<WidgetRoot>,
}

impl SeatPointer {
    pub(crate) fn new(content: View<WidgetRoot>) -> Self {
        SeatPointer { content }
    }
}

impl Render for SeatPointer {
    fn render(&mut self, cx: &mut ViewContext<'_, Self>) -> Element {
        let colors = *cx.theme().colors();
        let layer = cx.layer("pointer");
        follow(cx, layer);
        let whole = Rect::new(0.0, 0.0, POINTER_SIZE, POINTER_SIZE);
        let arrow = div()
            .key("pointer")
            .name("pointer")
            .absolute(whole)
            .hit_test(false)
            .layer(layer)
            .child(
                icon("lv-pointer-edge")
                    .size(POINTER_SIZE, POINTER_SIZE)
                    .absolute(whole)
                    .text_color(colors.surface[0]),
            )
            .child(
                icon("lv-pointer")
                    .size(POINTER_SIZE, POINTER_SIZE)
                    .absolute(whole)
                    .text_color(colors.text_primary),
            );
        let viewport = cx.viewport();
        div()
            .size(viewport.width, viewport.height)
            // Every move and press, before anything under the pointer sees
            // it (a press may lock the pointer for a game).
            .on_pointer(PointerFilter::Move, Phase::Capture, move |_, cx| {
                follow(cx, layer);
            })
            .on_pointer(PointerFilter::Down, Phase::Capture, move |_, cx| {
                follow(cx, layer);
            })
            .on_grab(move |_, cx| follow(cx, layer))
            .child(self.content)
            .child(arrow)
    }
}
