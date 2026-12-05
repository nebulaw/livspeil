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
//!
//! When the screen has a cursor plane, the same arrow goes there instead
//! ([`cursor_image`], spec slice T3): the host sends the picture once and
//! then only where the pointer is, so a move draws nothing; the view then
//! draws no arrow ([`Live::hardware_pointer`](crate::Live)).

use livspeil_ui_core::{
    Element, Layer, Model, Phase, PointerFilter, PointerGrab, Render, View, ViewContext, div, icon,
};
use livspeil_ui_icons::{IconId, IconRasterizer};
use livspeil_ui_theme::Color;

use crate::Live;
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

/// The arrow for a cursor plane of `size` pixels at `scale`: ARGB8888
/// pixels (B, G, R, A bytes, premultiplied) with the arrow at the top
/// left, `edge` under `fill` as the view draws them, and the tip. `None`
/// when the arrow does not fit (a small plane at a large scale): the view
/// draws it then.
#[must_use]
pub fn cursor_image(
    scale: f32,
    edge: Color,
    fill: Color,
    size: (u32, u32),
) -> Option<(Vec<u8>, (i32, i32))> {
    let px = POINTER_SIZE * scale;
    if !(px.is_finite() && px >= 1.0) || px.ceil() > size.0.min(size.1) as f32 {
        return None;
    }
    let mut raster = IconRasterizer::new();
    let mut mask = |name| IconId::from_name(name).and_then(|id| raster.rasterize(id, px).ok());
    let (outer, inner) = (mask("lv-pointer-edge")?, mask("lv-pointer")?);
    let (e, f) = (edge.to_srgb(), fill.to_srgb());
    let (w, h) = (size.0 as usize, size.1 as usize);
    let mut pixels = vec![0u8; w * h * 4];
    let side = outer.side as usize;
    for y in 0..side.min(h) {
        for x in 0..side.min(w) {
            let ae = f32::from(outer.data[y * side + x]) / 255.0 * e[3];
            let af = f32::from(inner.data.get(y * side + x).copied().unwrap_or(0)) / 255.0 * f[3];
            // The fill over the edge, premultiplied.
            let alpha = af + ae * (1.0 - af);
            let channel = |c: usize| f[c] * af + e[c] * ae * (1.0 - af);
            let at = (y * w + x) * 4;
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
            pixels[at] = byte(channel(2));
            pixels[at + 1] = byte(channel(1));
            pixels[at + 2] = byte(channel(0));
            pixels[at + 3] = byte(alpha);
        }
    }
    #[allow(clippy::cast_possible_truncation)]
    let hotspot = (
        (HOTSPOT.x * scale).round() as i32,
        (HOTSPOT.y * scale).round() as i32,
    );
    Some((pixels, hotspot))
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

/// The app's root on the seat: the widget root, and the pointer above it
/// (unless the cursor plane shows it).
pub(crate) struct SeatPointer {
    content: View<WidgetRoot>,
    live: Model<Live>,
}

impl SeatPointer {
    pub(crate) fn new(content: View<WidgetRoot>, live: Model<Live>) -> Self {
        SeatPointer { content, live }
    }
}

impl Render for SeatPointer {
    fn render(&mut self, cx: &mut ViewContext<'_, Self>) -> Element {
        let viewport = cx.viewport();
        if self.live.read(cx).hardware_pointer() {
            return div()
                .size(viewport.width, viewport.height)
                .child(self.content);
        }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_cursor_picture_is_the_arrow_with_its_tip() {
        let white = Color::srgb(1.0, 1.0, 1.0, 1.0);
        let black = Color::srgb(0.0, 0.0, 0.0, 1.0);
        let (pixels, hot) = cursor_image(1.0, black, white, (64, 64)).unwrap();
        assert_eq!(pixels.len(), 64 * 64 * 4);
        assert_eq!(hot, (3, 2));
        let px = |x: usize, y: usize| &pixels[(y * 64 + x) * 4..(y * 64 + x) * 4 + 4];
        // Inside the arrow: light and opaque; the corner far from it: clear.
        let inside = px(6, 10);
        assert!(inside[3] > 250 && inside[0] > 200, "{inside:?}");
        assert_eq!(px(40, 40), [0, 0, 0, 0]);
        // Premultiplied: no channel above alpha.
        assert!(
            pixels
                .chunks(4)
                .all(|p| p[0] <= p[3] && p[1] <= p[3] && p[2] <= p[3])
        );
        // At 2 the tip doubles; at 3 a 64-pixel plane is too small.
        assert_eq!(cursor_image(2.0, black, white, (64, 64)).unwrap().1, (6, 3));
        assert!(cursor_image(3.0, black, white, (64, 64)).is_none());
    }
}
