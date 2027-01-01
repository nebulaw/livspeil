// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: MPL-2.0

//! `Scene` (core paint commands) to `DisplayList` (render primitives).

use livspeil_ui_core::{
    Border, CornerShape, Fill, IconRun, ImageRun, PaintCmd, Quad, Scene, SurfaceRun, TextRun, Wire,
};
use livspeil_ui_icons::{IconId, MAX_ICON_PX};
use livspeil_ui_layout::{Corners, Point, Rect as LRect, Transform2D};
use livspeil_ui_render::{
    Affine, Backdrop, BorderWidth, Color, CornerStyle, Curve as RCurve, DisplayList, Fill as RFill,
    GlyphSprite, GradientStop, Highlight, HighlightKind, Image as RImage, ImagePixels, Primitive,
    Quad as RQuad, Radii, Rect, Shadow as RShadow, Surface as RSurface,
};
use livspeil_ui_text::TextStyle;
use livspeil_ui_theme::{MaterialRecipe, Shadow, ShadowLayer};

use crate::PaintError;
use crate::text::{Placement, TextContext};

/// Grain on blurred materials (breaks banding on large blurs).
const MATERIAL_GRAIN: f32 = 0.012;

pub(crate) fn color(c: livspeil_ui_theme::Color) -> Color {
    Color {
        l: c.l,
        a: c.a,
        b: c.b,
        alpha: c.alpha,
    }
}

fn rect(r: LRect) -> Rect {
    Rect::new(r.x, r.y, r.width, r.height)
}

fn radii(c: Corners) -> Radii {
    Radii {
        tl: c.top_left,
        tr: c.top_right,
        br: c.bottom_right,
        bl: c.bottom_left,
    }
}

fn affine(t: Transform2D) -> Affine {
    Affine {
        m: [t.a, t.b, t.c, t.d, t.e, t.f],
    }
}

fn shadow_layer(l: ShadowLayer) -> RShadow {
    RShadow {
        offset: [l.x, l.y],
        blur: l.blur,
        spread: l.spread,
        color: Color::BLACK.with_alpha(l.alpha),
    }
}

/// Two-layer elevation shadow: key layer below, contact layer above.
pub(crate) fn shadows(s: Option<Shadow>) -> Vec<RShadow> {
    let Some(s) = s else { return Vec::new() };
    let mut v = vec![shadow_layer(s.key)];
    v.extend(s.contact.map(shadow_layer));
    v
}

/// The core's borders are inner borders; a width of one logical pixel or
/// less is the design system's hairline and stays one physical pixel at
/// every scale.
fn border_width(w: f32) -> BorderWidth {
    if w <= 1.0 {
        BorderWidth::Hairline
    } else {
        BorderWidth::Logical(w)
    }
}

fn fill(f: Fill, r: LRect) -> RFill {
    match f {
        Fill::Solid(c) => RFill::Solid(color(c)),
        Fill::LinearGradient { start, end, stops } => {
            let unit = |x: f32, o: f32, len: f32| if len > 0.0 { (x - o) / len } else { 0.0 };
            RFill::Linear {
                start: [unit(start.x, r.x, r.width), unit(start.y, r.y, r.height)],
                end: [unit(end.x, r.x, r.width), unit(end.y, r.y, r.height)],
                stops: stops
                    .as_slice()
                    .iter()
                    .map(|&(offset, c)| GradientStop {
                        offset,
                        color: color(c),
                    })
                    .collect(),
            }
        }
    }
}

/// The renderer's corners for the core's.
fn corner_style(c: CornerShape) -> CornerStyle {
    match c {
        CornerShape::Continuous => CornerStyle::Continuous,
        CornerShape::Superellipse { exponent } => CornerStyle::Superellipse { exponent },
    }
}

/// Current transform, opacity and clip while walking a scene.
#[derive(Debug, Clone, Copy)]
pub(crate) struct State {
    pub transform: Affine,
    pub opacity: f32,
    pub clip: Option<Rect>,
    /// The clip's corner radii (screen units, continuous corners).
    pub clip_radii: Radii,
}

impl Default for State {
    fn default() -> Self {
        State {
            transform: Affine::IDENTITY,
            opacity: 1.0,
            clip: None,
            clip_radii: Radii::default(),
        }
    }
}

/// The clip once the rounded rect `local` (corner radii `radii`) is pushed
/// under `transform`: the intersection of the two rectangles, each of
/// whose corners is rounded as the clip whose same corner it is (the
/// larger radius when both). Exact when one clip holds the other's
/// rounded corners (a window's content in its rounded frame); where two
/// clips cut through each other's corners it is close, not exact. Under a
/// transform that rotates, skews or mirrors, the pushed clip is its
/// bounding box, square.
fn push_clip(
    clip: Option<Rect>,
    clip_radii: Radii,
    transform: Affine,
    local: Rect,
    radii: Radii,
) -> (Rect, Radii) {
    let new = transform.bounds(local);
    let [a, b, c, d, _, _] = transform.m;
    let new_radii = if b == 0.0 && c == 0.0 && a > 0.0 && d > 0.0 {
        let k = a.min(d);
        let r = radii
            .to_array()
            .map(|v| if v.is_finite() { v.max(0.0) * k } else { 0.0 });
        Radii {
            tl: r[0],
            tr: r[1],
            br: r[2],
            bl: r[3],
        }
    } else {
        Radii::default()
    };
    let out = intersect(clip, new);
    let corners = |r: Rect| {
        [
            (r.x, r.y),
            (r.right(), r.y),
            (r.right(), r.bottom()),
            (r.x, r.bottom()),
        ]
    };
    let same = |p: (f32, f32), q: (f32, f32)| (p.0 - q.0).abs() < 1e-3 && (p.1 - q.1).abs() < 1e-3;
    let at = corners(out);
    let mut r = [0.0f32; 4];
    for (source, source_radii) in [(Some(new), new_radii), (clip, clip_radii)] {
        let Some(source) = source else { continue };
        let theirs = corners(source);
        let radii = source_radii.to_array();
        for i in 0..4 {
            if same(at[i], theirs[i]) {
                r[i] = r[i].max(radii[i]);
            }
        }
    }
    (
        out,
        Radii {
            tl: r[0],
            tr: r[1],
            br: r[2],
            bl: r[3],
        },
    )
}

fn intersect(a: Option<Rect>, b: Rect) -> Rect {
    match a {
        None => b,
        Some(a) => {
            let x0 = a.x.max(b.x);
            let y0 = a.y.max(b.y);
            let x1 = a.right().min(b.right());
            let y1 = a.bottom().min(b.bottom());
            Rect::new(x0, y0, (x1 - x0).max(0.0), (y1 - y0).max(0.0))
        }
    }
}

/// Converts `scene` into `list` at `scale` physical pixels per logical
/// pixel (glyphs are rasterized for it). Items go on `layer`.
pub(crate) fn convert(
    scene: &Scene,
    text: &mut TextContext,
    scale: f32,
    layer: i32,
    list: &mut DisplayList,
) -> Result<(), PaintError> {
    let mut stack: Vec<(Kind, State)> = Vec::new();
    let mut st = State::default();
    for cmd in &scene.commands {
        match cmd {
            PaintCmd::PushTransform(t) => {
                stack.push((Kind::Transform, st));
                st.transform = st.transform.then_after(affine(*t));
            }
            PaintCmd::PushOpacity(o) => {
                stack.push((Kind::Opacity, st));
                st.opacity *= o.clamp(0.0, 1.0);
            }
            PaintCmd::PushClip {
                rect: r,
                radii: corners,
            } => {
                stack.push((Kind::Clip, st));
                let (clip, clip_radii) = push_clip(
                    st.clip,
                    st.clip_radii,
                    st.transform,
                    rect(*r),
                    radii(*corners),
                );
                st.clip = Some(clip);
                st.clip_radii = clip_radii;
            }
            PaintCmd::PopTransform | PaintCmd::PopOpacity | PaintCmd::PopClip => {
                let want = match cmd {
                    PaintCmd::PopTransform => Kind::Transform,
                    PaintCmd::PopOpacity => Kind::Opacity,
                    _ => Kind::Clip,
                };
                match stack.pop() {
                    Some((k, prev)) if k == want => st = prev,
                    _ => return Err(PaintError::UnbalancedStack),
                }
            }
            PaintCmd::Quad(q) => quad(q, &st, layer, list),
            PaintCmd::Text(t) => text_run(t, &st, text, scale, layer, list)?,
            PaintCmd::Wire(w) => wire(w, &st, layer, list),
            PaintCmd::Surface(s) => surface(s, &st, layer, list),
            PaintCmd::Image(i) => image(i, &st, layer, list),
            PaintCmd::Icon(i) => icon_run(i, &st, text, scale, layer, list)?,
        }
    }
    if stack.is_empty() {
        Ok(())
    } else {
        Err(PaintError::UnbalancedStack)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Transform,
    Opacity,
    Clip,
}

fn surface(s: &SurfaceRun, st: &State, layer: i32, list: &mut DisplayList) {
    list.push(
        layer,
        Primitive::Surface(RSurface {
            id: s.surface.0,
            rect: rect(s.rect),
            radii: radii(s.radii),
            corners: CornerStyle::Continuous,
            placeholder: color(s.placeholder),
            clip: st.clip,
            clip_radii: st.clip_radii,
            opacity: st.opacity,
            transform: st.transform,
        }),
    );
}

fn image(i: &ImageRun, st: &State, layer: i32, list: &mut DisplayList) {
    list.push(
        layer,
        Primitive::Image(RImage {
            pixels: ImagePixels {
                id: i.data.id(),
                width: i.data.width(),
                height: i.data.height(),
                data: i.data.rgba().clone(),
            },
            rect: rect(i.rect),
            radii: radii(i.radii),
            corners: CornerStyle::Continuous,
            clip: st.clip,
            clip_radii: st.clip_radii,
            opacity: st.opacity,
            transform: st.transform,
        }),
    );
}

fn quad(q: &Quad, st: &State, layer: i32, list: &mut DisplayList) {
    let r = rect(q.rect);
    let shadows = shadows(q.shadow.map(|s| s.layers));
    let border = q
        .border
        .map(|Border { width, color: c }| livspeil_ui_render::Border {
            width: border_width(width),
            color: color(c),
        });
    if let Some((_, recipe)) = q.material
        && recipe.blur > 0.0
    {
        list.push(layer, backdrop(r, q.radii, &recipe, shadows, st));
        if let Some(b) = border {
            list.push(
                layer,
                RQuad {
                    fill: None,
                    border: Some(b),
                    clip: st.clip,
                    clip_radii: st.clip_radii,
                    opacity: st.opacity,
                    transform: st.transform,
                    radii: radii(q.radii),
                    ..RQuad::new(r, Color::TRANSPARENT)
                },
            );
        }
        return;
    }
    // Solid, Ink and opaque (T0 / reduce transparency) materials: the core
    // already put the opaque tint in the fill.
    let fill = q.fill.map(|f| fill(f, q.rect));
    if fill.is_none() && border.is_none() && shadows.is_empty() {
        return;
    }
    list.push(
        layer,
        RQuad {
            rect: r,
            radii: radii(q.radii),
            corners: corner_style(q.corners),
            fill,
            border,
            shadows,
            clip: st.clip,
            clip_radii: st.clip_radii,
            opacity: st.opacity,
            transform: st.transform,
        },
    );
}

fn backdrop(
    r: Rect,
    c: Corners,
    recipe: &MaterialRecipe,
    shadows: Vec<RShadow>,
    st: &State,
) -> Backdrop {
    let highlight = if recipe.rim > 0.0 {
        Some(Highlight {
            width: 1.0,
            color: Color::WHITE.with_alpha(recipe.rim),
            kind: HighlightKind::TopRim,
        })
    } else if recipe.highlight > 0.0 {
        Some(Highlight {
            width: 1.0,
            color: Color::WHITE.with_alpha(recipe.highlight),
            kind: HighlightKind::Full,
        })
    } else {
        None
    };
    Backdrop {
        rect: r,
        radii: radii(c),
        corners: CornerStyle::Continuous,
        blur: recipe.blur,
        saturation: recipe.saturate,
        tint: color(recipe.tint),
        highlight,
        shadows,
        grain: MATERIAL_GRAIN,
        clip: st.clip,
        clip_radii: st.clip_radii,
        opacity: st.opacity,
        transform: st.transform,
    }
}

/// A wire is one curve primitive: the renderer strokes it (and fades strokes
/// thinner than a physical pixel).
fn wire(w: &Wire, st: &State, layer: i32, list: &mut DisplayList) {
    if w.color.alpha <= 0.0 || st.opacity <= 0.0 || w.width <= 0.0 {
        return;
    }
    let point = |p: Point| [p.x, p.y];
    list.push(
        layer,
        RCurve {
            points: [point(w.from), point(w.c1), point(w.c2), point(w.to)],
            width: w.width,
            color: color(w.color),
            clip: st.clip,
            clip_radii: st.clip_radii,
            opacity: st.opacity,
            transform: st.transform,
        },
    );
}

/// Physical pixels per local pixel under a transform.
fn local_scale(scale: f32, t: Affine) -> f32 {
    let s = scale * t.det().abs().sqrt();
    if s.is_finite() && s > 0.0 { s } else { scale }
}

/// The extent taken for a text box side that layout left open (zero).
const OPEN_SIDE: f32 = 1.0e5;

/// Whether the local rectangle `r`, grown by `bleed` on every side, is
/// wholly outside the clip of `st`, so nothing of it can be seen.
fn clipped_out(r: LRect, bleed: f32, st: &State) -> bool {
    let Some(clip) = st.clip else {
        return false;
    };
    let (x0, y0) = (r.x - bleed, r.y - bleed);
    let (x1, y1) = (r.x + r.width + bleed, r.y + r.height + bleed);
    let corners = [(x0, y0), (x1, y0), (x0, y1), (x1, y1)].map(|(x, y)| st.transform.apply(x, y));
    let xs = corners.map(|c| c.0);
    let ys = corners.map(|c| c.1);
    let min = |v: [f32; 4]| v.into_iter().fold(f32::INFINITY, f32::min);
    let max = |v: [f32; 4]| v.into_iter().fold(f32::NEG_INFINITY, f32::max);
    max(xs) <= clip.x || min(xs) >= clip.right() || max(ys) <= clip.y || min(ys) >= clip.bottom()
}

fn text_run(
    t: &TextRun,
    st: &State,
    text: &mut TextContext,
    scale: f32,
    layer: i32,
    list: &mut DisplayList,
) -> Result<(), PaintError> {
    // Glyphs reach past their box by less than a line (descenders, overhang,
    // the wrap slack), so a box a line away from the clip is not seen.
    let open = |side: f32| if side > 0.0 { side } else { OPEN_SIDE };
    let extent = LRect::new(t.rect.x, t.rect.y, open(t.rect.width), open(t.rect.height));
    if clipped_out(extent, t.font.size.max(1.0), st) {
        return Ok(());
    }
    let style = crate::text::text_style(&t.font);
    let width = if t.rect.width > 0.0 {
        t.rect.width + text.width_slack
    } else {
        0.0
    };
    // Truncating text stays on one line, cut with an ellipsis when its box
    // is narrower than it.
    let cut = if t.truncate {
        livspeil_ui_text::truncate_end(&t.text, width, |s| text.natural_width(s, &style))
    } else {
        None
    };
    // Labels are laid out at their measured width; only wrap when the box
    // is narrower than the text (a paragraph given a width by its view).
    let natural = text.natural_width(&t.text, &style);
    let max_width = (!t.truncate && width > 0.0 && natural > width + 0.5).then_some(width);
    draw_text(
        text,
        cut.as_deref().unwrap_or(&t.text),
        &style,
        TextDraw {
            origin: (t.rect.x, t.rect.y),
            max_width,
            color: color(t.color),
            scale,
            layer,
        },
        st,
        list,
    )
}

/// Inputs of [`draw_text`].
#[derive(Debug, Clone, Copy)]
pub(crate) struct TextDraw {
    pub origin: (f32, f32),
    pub max_width: Option<f32>,
    pub color: Color,
    pub scale: f32,
    pub layer: i32,
}

pub(crate) fn draw_text(
    text: &mut TextContext,
    s: &str,
    style: &TextStyle,
    d: TextDraw,
    st: &State,
    list: &mut DisplayList,
) -> Result<(), PaintError> {
    if s.trim().is_empty() || d.color.alpha <= 0.0 || st.opacity <= 0.0 {
        return Ok(());
    }
    // Under translation and uniform scale (pressed buttons, zoomed
    // canvases) glyphs are rasterized at the effective scale and snapped
    // to the screen's pixel grid: the layout origin is moved through the
    // transform and only the pure scale stays on the sprites, so texels
    // still map 1:1 to pixels. Rotation or skew resamples the sprites.
    let [a, b, c, dd, _, _] = st.transform.m;
    let uniform = b == 0.0 && c == 0.0 && a > 0.0 && (a - dd).abs() < 1e-6;
    let (origin, raster_scale, transform) = if uniform {
        let (sx, sy) = st.transform.apply(d.origin.0, d.origin.1);
        (
            (sx / a, sy / a),
            local_scale(d.scale, st.transform),
            Affine::scale(a, a),
        )
    } else {
        (d.origin, d.scale, st.transform)
    };
    let glyphs = text
        .glyphs(
            s,
            style,
            Placement {
                origin,
                max_width: d.max_width,
                scale: raster_scale,
            },
        )
        .map_err(PaintError::Text)?;
    if glyphs.is_empty() {
        return Ok(());
    }
    list.push(
        d.layer,
        livspeil_ui_render::Glyphs {
            atlas: text.atlas_id(),
            glyphs,
            color: d.color,
            clip: st.clip,
            clip_radii: st.clip_radii,
            opacity: st.opacity,
            transform,
        },
    );
    Ok(())
}

/// Icons are rasterized in steps of this many physical pixels, which
/// bounds the atlas entries made while a scale animates (a pressed button).
const ICON_SIZE_STEP: f32 = 0.25;

/// Draws an icon as one sprite from the atlas, the largest square centered
/// in its box. Under translation and uniform scale it is rasterized at its
/// size on screen and its top left snapped to a physical pixel, so texels
/// map 1:1 to pixels; rotation or skew resamples it. The transform is the
/// one quads get, so an icon moves with its parent. An unknown name draws
/// an outlined box.
fn icon_run(
    i: &IconRun,
    st: &State,
    text: &mut TextContext,
    scale: f32,
    layer: i32,
    list: &mut DisplayList,
) -> Result<(), PaintError> {
    let side = i.rect.width.min(i.rect.height);
    if side <= 0.0 || i.color.alpha <= 0.0 || st.opacity <= 0.0 || clipped_out(i.rect, 1.0, st) {
        return Ok(());
    }
    let x = i.rect.x + (i.rect.width - side) * 0.5;
    let y = i.rect.y + (i.rect.height - side) * 0.5;
    let Some(id) = IconId::from_name(&i.name) else {
        unknown_icon(Rect::new(x, y, side, side), i, st, layer, list);
        return Ok(());
    };
    let raster_scale = local_scale(scale, st.transform);
    let size_px =
        ((side * raster_scale / ICON_SIZE_STEP).round() * ICON_SIZE_STEP).max(ICON_SIZE_STEP);
    let raster_px = size_px.min(MAX_ICON_PX);
    let Some(texels) = text.icon(id, raster_px).map_err(PaintError::Text)? else {
        return Ok(());
    };
    // Only beyond the rasterizer's largest size are texels stretched.
    let dest = texels.width as f32 * (size_px / raster_px) / raster_scale;
    let [a, b, c, d, _, _] = st.transform.m;
    let uniform = b == 0.0 && c == 0.0 && a > 0.0 && (a - d).abs() < 1e-6;
    let (origin, transform) = if uniform {
        let (cx, cy) = st.transform.apply(x + side * 0.5, y + side * 0.5);
        let snap = |center: f32| (center * scale - size_px * 0.5).round() / raster_scale;
        ((snap(cx), snap(cy)), Affine::scale(a, a))
    } else {
        ((x, y), st.transform)
    };
    list.push(
        layer,
        livspeil_ui_render::Glyphs {
            atlas: text.atlas_id(),
            glyphs: vec![GlyphSprite {
                rect: Rect::new(origin.0, origin.1, dest, dest),
                texels: [texels.x, texels.y, texels.width, texels.height],
            }],
            color: color(i.color),
            clip: st.clip,
            clip_radii: st.clip_radii,
            opacity: st.opacity,
            transform,
        },
    );
    Ok(())
}

/// The visible stand-in for a name the icon set does not have.
fn unknown_icon(r: Rect, i: &IconRun, st: &State, layer: i32, list: &mut DisplayList) {
    let c = color(i.color);
    list.push(
        layer,
        RQuad {
            fill: None,
            border: Some(livspeil_ui_render::Border {
                width: BorderWidth::Logical(1.5),
                color: c.with_alpha(c.alpha * 0.8),
            }),
            radii: Radii::all(r.w * 0.25),
            clip: st.clip,
            clip_radii: st.clip_radii,
            opacity: st.opacity,
            transform: st.transform,
            ..RQuad::new(r, Color::TRANSPARENT)
        },
    );
}

/// Whether an error means "make room in the atlas and paint again".
pub(crate) fn needs_room(e: &PaintError) -> bool {
    matches!(e, PaintError::Text(t) if crate::text::needs_room(t))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(tl: f32, tr: f32, br: f32, bl: f32) -> Radii {
        Radii { tl, tr, br, bl }
    }

    #[test]
    fn a_clip_keeps_the_rounded_corners_it_shares() {
        let frame = Rect::new(10.0, 10.0, 200.0, 100.0);
        let (clip, radii) = push_clip(
            None,
            Radii::default(),
            Affine::IDENTITY,
            frame,
            Radii::all(8.0),
        );
        assert_eq!((clip, radii), (frame, Radii::all(8.0)));
        // A body along the frame's bottom, its own bottom corners rounded:
        // both bottom corners shared, the top ones are inside the frame.
        let body = Rect::new(10.0, 40.0, 200.0, 70.0);
        let (clip, radii) = push_clip(
            Some(clip),
            radii,
            Affine::IDENTITY,
            body,
            r(0.0, 0.0, 8.0, 8.0),
        );
        assert_eq!((clip, radii), (body, r(0.0, 0.0, 8.0, 8.0)));
        // A square clip inside it: no corner shared, all square.
        let inner = Rect::new(20.0, 50.0, 50.0, 20.0);
        let (_, radii) = push_clip(Some(clip), radii, Affine::IDENTITY, inner, Radii::default());
        assert_eq!(radii, Radii::default());
        // Scaled by 2: the corners too. Rotated: square.
        let (_, radii) = push_clip(
            None,
            Radii::default(),
            Affine::scale(2.0, 2.0),
            frame,
            Radii::all(8.0),
        );
        assert_eq!(radii, Radii::all(16.0));
        let (_, radii) = push_clip(
            None,
            Radii::default(),
            Affine::rotate_about(0.3, 0.0, 0.0),
            frame,
            Radii::all(8.0),
        );
        assert_eq!(radii, Radii::default());
    }

    #[test]
    fn the_core_holds_no_more_gradient_stops_than_the_renderer() {
        assert_eq!(
            livspeil_ui_core::GradientStops::MAX,
            livspeil_ui_render::MAX_GRADIENT_STOPS
        );
    }

    #[test]
    fn corner_shapes_and_gradient_stops_pass_to_the_renderer_unchanged() {
        let shape = CornerShape::Superellipse { exponent: 2.75 };
        assert_eq!(
            corner_style(shape),
            CornerStyle::Superellipse { exponent: 2.75 }
        );
        assert_eq!(
            corner_style(CornerShape::Continuous),
            CornerStyle::Continuous
        );
        let grey = |l: f32| livspeil_ui_theme::Color::oklch(l, 0.0, 0.0, 1.0);
        let stops = livspeil_ui_core::GradientStops::new(&[
            (0.0, grey(0.9)),
            (0.6, grey(0.8)),
            (1.0, grey(0.7)),
        ])
        .unwrap();
        let r = LRect::new(10.0, 20.0, 40.0, 80.0);
        let f = Fill::LinearGradient {
            start: livspeil_ui_layout::Vec2::new(10.0, 20.0),
            end: livspeil_ui_layout::Vec2::new(10.0, 100.0),
            stops,
        };
        let RFill::Linear { start, end, stops } = fill(f, r) else {
            panic!("not linear")
        };
        assert_eq!((start, end), ([0.0, 0.0], [0.0, 1.0]));
        let offsets: Vec<f32> = stops.iter().map(|s| s.offset).collect();
        assert_eq!(offsets, [0.0, 0.6, 1.0]);
    }
}
