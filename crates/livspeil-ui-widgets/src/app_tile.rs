// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: MPL-2.0

//! An app is a raised tile with its picture on it (D124). The tile is drawn
//! here, in code, under every app's picture: the theme's
//! `[components.tile]` and `tile.*` colours, so every tile is of a piece
//! and a theme restyles them all. A picture is only what lies on the tile,
//! on the icon's whole canvas: Livspeil's own are drawn for it, and an app's
//! own logo is fitted and shadowed onto such a canvas once, as it is read.

use livspeil_ui_core::{CornerShape, Element, GradientStops, ImageData, div, icon, image};
use livspeil_ui_layout::{Rect, Vec2};
use livspeil_ui_theme::{Color, Shadow, ShadowLayer, Theme, TileStyle};

/// What an app without a picture of its own shows on its tile.
pub const NO_PICTURE: &str = "filled/bx-window";

/// The light along the top is never thinner than this, in logical pixels,
/// nor the tile's shadow nearer or sharper (the review's `max()`).
const MIN_HIGHLIGHT: f32 = 2.0;
const MIN_SHADOW_Y: f32 = 1.0;
const MIN_SHADOW_BLUR: f32 = 3.0;
/// Of the icon's side, the window an app without a picture shows.
const NO_PICTURE_SIDE: f32 = 0.46;

/// The icon of an app, `side` wide and high: the theme's tile with
/// `picture` on it, or with a window on it for an app that has none (or
/// none read yet).
#[must_use]
pub fn app_tile(picture: Option<&ImageData>, side: f32, theme: &Theme) -> Element {
    let on_it = match picture {
        Some(data) => image(data.clone()).absolute(Rect::new(0.0, 0.0, side, side)),
        None => {
            let glyph = side * NO_PICTURE_SIDE;
            let window = icon(NO_PICTURE)
                .size(glyph, glyph)
                .text_color(theme.colors().text_secondary);
            centred(window, side)
        }
    };
    raised(side, theme).child(on_it.key("picture").hit_test(false))
}

/// The raised tile of an app, `side` wide and high, with `glyph` in its
/// middle instead of a picture: for what is shown as an app without being
/// one (a pane of the Settings app in its sidebar).
#[must_use]
pub fn glyph_tile(glyph: Element, side: f32, theme: &Theme) -> Element {
    raised(side, theme).child(centred(glyph.key("glyph"), side))
}

/// A tile of an app tile's shape, flat in `color`, with `glyph` in its
/// middle: for a button that stands among apps.
#[must_use]
pub fn flat_tile(glyph: Element, side: f32, color: Color, theme: &Theme) -> Element {
    let shape = TileShape::of(side, &theme.tokens.components.tile);
    square(side)
        .child(shape.part("face", shape.rect).bg(color))
        .child(centred(glyph.key("glyph"), side))
}

/// The tile alone, `side` wide and high, lit from above: its face, the
/// light along its top, and a hairline inside its edge, over a shadow.
fn raised(side: f32, theme: &Theme) -> Element {
    let style = &theme.tokens.components.tile;
    let colors = theme.colors();
    let shape = TileShape::of(side, style);
    let face = |at: f32| {
        GradientStops::new(&[
            (0.0, colors.tile_top),
            (at, colors.tile_face),
            (1.0, colors.tile_bottom),
        ])
    };
    let stops = face(style.face_stop.clamp(0.0, 1.0))
        .unwrap_or_else(|| GradientStops::two(colors.tile_top, colors.tile_bottom));
    let r = shape.rect;
    // The light is the face drawn again a little lower, over light: what
    // shows of the light is a crescent along the top, as CSS's inset
    // shadow. The face's gradient runs on above that box to where the
    // tile begins, so the two faces are one. Layout puts boxes on whole
    // pixels: the light is whole pixels high.
    let light = (style.highlight * side)
        .max(MIN_HIGHLIGHT)
        .round()
        .min((r.height * 0.5).floor());
    let lower = Rect::new(r.x, r.y + light, r.width, r.height - light);
    let begins = -light / lower.height;
    let down = |from: f32| (Vec2::new(0.0, from), Vec2::new(0.0, 1.0));
    let ((top, bottom), (lower_top, lower_bottom)) = (down(0.0), down(begins));
    let shadow = Shadow {
        key: ShadowLayer {
            x: 0.0,
            y: (style.shadow_y * side).max(MIN_SHADOW_Y),
            blur: (style.shadow_blur * side).max(MIN_SHADOW_BLUR),
            spread: 0.0,
            alpha: colors.tile_shadow.alpha,
        },
        contact: None,
    };
    square(side)
        .child(
            shape
                .part("face", r)
                .gradient(top, bottom, stops)
                .shadow(shadow),
        )
        .child(shape.part("light", r).bg(colors.top_highlight))
        .child(
            shape
                .part("lower", lower)
                .gradient(lower_top, lower_bottom, stops),
        )
        .child(shape.part("edge", r).border(1.0, colors.tile_edge))
}

/// The box of an icon, `side` wide and high. Its parts are painted at
/// `side`, so it never shrinks in a flex row or column.
fn square(side: f32) -> Element {
    div()
        .key("icon")
        .size(side, side)
        .hit_test(false)
        .style(|s| s.flex_shrink = 0.0)
}

/// `shown` in the middle of a square of `side`.
fn centred(shown: Element, side: f32) -> Element {
    div()
        .key("middle")
        .absolute(Rect::new(0.0, 0.0, side, side))
        .flex_row()
        .items_center()
        .justify_center()
        .hit_test(false)
        .child(shown.hit_test(false))
}

/// Where a tile lies in an icon of a side, and its corners.
struct TileShape {
    rect: Rect,
    radius: f32,
    corners: CornerShape,
}

impl TileShape {
    fn of(side: f32, style: &TileStyle) -> Self {
        // Layout puts boxes on whole pixels: the inset is whole, so that the
        // tile stays in the middle of the picture drawn for it.
        let inset = (side * style.inset).round();
        let tile = (side - 2.0 * inset).max(0.0);
        TileShape {
            rect: Rect::new(inset, inset, tile, tile),
            radius: tile * style.radius,
            // CSS's superellipse(k) is |x|^n + |y|^n = 1 with n = 2^k.
            corners: CornerShape::Superellipse {
                exponent: style.squareness.exp2(),
            },
        }
    }

    /// A layer of the tile, called `key`, at `rect`.
    fn part(&self, key: &'static str, rect: Rect) -> Element {
        div()
            .key(key)
            .absolute(rect)
            .rounded(self.radius)
            .corner_shape(self.corners)
            .hit_test(false)
    }
}
