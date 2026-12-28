// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: MPL-2.0

//! The paint boundary: a renderer-agnostic list of primitives.
//!
//! `livspeil-ui-render` implements [`Painter`] and turns a [`Scene`] into
//! GPU work. Coordinates are logical pixels in window space before the
//! enclosing `PushTransform`s are applied.

use std::fmt::Write as _;

use livspeil_ui_layout::geometry::num;
use livspeil_ui_layout::{Corners, Rect, Transform2D, Vec2};
use livspeil_ui_theme::{Color, Elevation, Material, MaterialRecipe, Shadow, Theme};

use crate::element::{ElementId, SharedString};
use crate::image::ImageData;
use crate::layer::Layers;
use crate::text_measure::FontSpec;
use crate::tree::Tree;

/// A fill.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Fill {
    /// Solid color.
    Solid(Color),
    /// Linear gradient between two points (interpolated in OKLab).
    LinearGradient {
        /// Where offset 0 lies.
        start: Vec2,
        /// Where offset 1 lies.
        end: Vec2,
        /// Its colors.
        stops: GradientStops,
    },
}

/// A gradient's colors: one to [`GradientStops::MAX`] stops, each an offset
/// from 0 at the start to 1 at the end, in order. Before the first stop
/// the gradient is its color, after the last one too.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GradientStops {
    stops: [(f32, Color); GradientStops::MAX],
    len: usize,
}

impl GradientStops {
    /// The most stops a gradient holds (the renderer's limit).
    pub const MAX: usize = 4;

    /// `from` at the start to `to` at the end.
    #[must_use]
    pub fn two(from: Color, to: Color) -> Self {
        GradientStops {
            stops: [(0.0, from), (1.0, to), (1.0, to), (1.0, to)],
            len: 2,
        }
    }

    /// `stops`, each `(offset, color)`; `None` when there are none or more
    /// than [`GradientStops::MAX`], or when an offset is outside 0..=1 or
    /// before the one ahead of it.
    #[must_use]
    pub fn new(stops: &[(f32, Color)]) -> Option<Self> {
        let in_order = stops.windows(2).all(|w| w[0].0 <= w[1].0);
        let in_range = stops.iter().all(|(o, _)| (0.0..=1.0).contains(o));
        if stops.is_empty() || stops.len() > Self::MAX || !in_order || !in_range {
            return None;
        }
        let mut out = [stops[stops.len() - 1]; Self::MAX];
        out[..stops.len()].copy_from_slice(stops);
        Some(GradientStops {
            stops: out,
            len: stops.len(),
        })
    }

    /// The stops, in order.
    #[must_use]
    pub fn as_slice(&self) -> &[(f32, Color)] {
        &self.stops[..self.len]
    }
}

/// How a quad's corners are shaped.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum CornerShape {
    /// Continuous corners: a superellipse whose curvature blends into the
    /// edges, with the 45-degree inset of a circle of the radius (the
    /// "squircle" of macOS and iOS).
    #[default]
    Continuous,
    /// A superellipse `|x|^n + |y|^n = R^n` whose box `R` is the radius, as
    /// CSS `corner-shape: superellipse(k)` with `n = 2^k`; `n` is kept in
    /// 2..=16 (2 is circular).
    Superellipse {
        /// The exponent `n`.
        exponent: f32,
    },
}

/// A quad's drop shadow: an elevation's from the theme, or the element's own.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct QuadShadow {
    /// The elevation it is, if it is the theme's.
    pub elevation: Option<Elevation>,
    /// Its layers.
    pub layers: Shadow,
}

/// An inner border (hairline when width is 1 physical pixel).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Border {
    /// Width in logical pixels.
    pub width: f32,
    /// Color.
    pub color: Color,
}

/// A rounded rectangle.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Quad {
    /// The element that painted it.
    pub element: ElementId,
    /// Bounds.
    pub rect: Rect,
    /// Corner radii.
    pub radii: Corners,
    /// How the corners are shaped.
    pub corners: CornerShape,
    /// Fill (`None`: no fill, for example a focus ring).
    pub fill: Option<Fill>,
    /// Inner border.
    pub border: Option<Border>,
    /// Drop shadow (two layers).
    pub shadow: Option<QuadShadow>,
    /// Backdrop material recipe; the fill is the material's tint.
    pub material: Option<(Material, MaterialRecipe)>,
}

/// A text run: unshaped text in its layout box; the renderer shapes it
/// (`livspeil-ui-paint` with `livspeil-ui-text`).
#[derive(Clone, Debug, PartialEq)]
pub struct TextRun {
    /// The element that painted it.
    pub element: ElementId,
    /// Layout box.
    pub rect: Rect,
    /// Text.
    pub text: SharedString,
    /// Font size, weight and features.
    pub font: FontSpec,
    /// Color.
    pub color: Color,
    /// One line, cut with an ellipsis when wider than `rect`.
    pub truncate: bool,
}

/// An icon: the renderer rasterizes the named shape for its size on screen
/// (`livspeil-ui-paint` with `livspeil-ui-icons`) and tints it.
#[derive(Clone, Debug, PartialEq)]
pub struct IconRun {
    /// The element that painted it.
    pub element: ElementId,
    /// Layout box; the icon is the largest square centered in it.
    pub rect: Rect,
    /// Icon name.
    pub name: SharedString,
    /// Color.
    pub color: Color,
}

/// An image filling an element ([`image`](crate::image())).
#[derive(Clone, Debug, PartialEq)]
pub struct ImageRun {
    /// The element that painted it.
    pub element: ElementId,
    /// Bounds; the image fills them.
    pub rect: Rect,
    /// Corner radii that cut it.
    pub radii: Corners,
    /// Its pixels.
    pub data: ImageData,
}

/// Names a picture an element shows that something else draws (a 3D view, a
/// video). The app chooses the number; the host asks for the picture of
/// each id it paints.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SurfaceId(pub u64);

/// An external picture filling an element ([`SurfaceId`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SurfaceRun {
    /// The element that painted it.
    pub element: ElementId,
    /// Bounds; the picture fills them.
    pub rect: Rect,
    /// Corner radii that cut it.
    pub radii: Corners,
    /// Which picture.
    pub surface: SurfaceId,
    /// Drawn where there is no picture (none yet, or a renderer without
    /// one).
    pub placeholder: Color,
}

/// One paint command. Push/Pop pairs nest.
#[derive(Clone, Debug, PartialEq)]
pub enum PaintCmd {
    /// Multiply the current transform by this one (applied first).
    PushTransform(Transform2D),
    /// Undo the last `PushTransform`.
    PopTransform,
    /// Multiply opacity for subsequent commands.
    PushOpacity(f32),
    /// Undo the last `PushOpacity`.
    PopOpacity,
    /// Intersect the clip with a rounded rect.
    PushClip {
        /// Clip rect.
        rect: Rect,
        /// Radii.
        radii: Corners,
    },
    /// Undo the last `PushClip`.
    PopClip,
    /// Draw a quad.
    Quad(Quad),
    /// Draw text.
    Text(TextRun),
    /// Draw an icon.
    Icon(IconRun),
    /// Draw an image.
    Image(ImageRun),
    /// Show an external picture.
    Surface(SurfaceRun),
    /// Stroke a wire (cubic Bézier).
    Wire(crate::wire::Wire),
}

/// A frame's display list.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Scene {
    /// Commands in paint order.
    pub commands: Vec<PaintCmd>,
}

/// Implemented by renderers.
pub trait Painter {
    /// Draw a scene.
    fn paint(&mut self, scene: &Scene);
}

/// A painter that keeps the last scene (tests, screenshots).
#[derive(Debug, Default)]
pub struct RecordingPainter {
    /// Scenes painted so far.
    pub scenes: Vec<Scene>,
}

impl Painter for RecordingPainter {
    fn paint(&mut self, scene: &Scene) {
        self.scenes.push(scene.clone());
    }
}

fn color(c: Color) -> String {
    let [l, ch, h] = c.to_oklch();
    format!(
        "oklch({} {} {} / {})",
        num(l),
        num(ch),
        num(h.round()),
        num(c.alpha)
    )
}

impl Scene {
    /// A readable dump for golden tests; `name` maps element ids to labels.
    pub fn dump(&self, name: impl Fn(ElementId) -> String) -> String {
        let mut out = String::new();
        let mut depth = 0usize;
        for cmd in &self.commands {
            if matches!(
                cmd,
                PaintCmd::PopTransform | PaintCmd::PopOpacity | PaintCmd::PopClip
            ) {
                depth = depth.saturating_sub(1);
            }
            out.push_str(&"  ".repeat(depth));
            match cmd {
                PaintCmd::PushTransform(t) => {
                    let _ = write!(out, "transform {t}");
                    depth += 1;
                }
                PaintCmd::PushOpacity(o) => {
                    let _ = write!(out, "opacity {}", num(*o));
                    depth += 1;
                }
                PaintCmd::PushClip { rect, radii } => {
                    let _ = write!(out, "clip {rect} r={}", num(radii.top_left));
                    depth += 1;
                }
                PaintCmd::PopTransform | PaintCmd::PopOpacity | PaintCmd::PopClip => {
                    out.push_str("pop");
                }
                PaintCmd::Quad(q) => {
                    let _ = write!(out, "quad {} {}", name(q.element), q.rect);
                    if !q.radii.is_zero() {
                        let _ = write!(out, " r={}", num(q.radii.top_left));
                    }
                    if let CornerShape::Superellipse { exponent } = q.corners {
                        let _ = write!(out, " corners=superellipse({})", num(exponent));
                    }
                    match q.fill {
                        Some(Fill::Solid(c)) => {
                            let _ = write!(out, " fill={}", color(c));
                        }
                        Some(Fill::LinearGradient { stops, .. }) => {
                            let colors: Vec<String> =
                                stops.as_slice().iter().map(|(_, c)| color(*c)).collect();
                            let _ = write!(out, " gradient={}", colors.join(".."));
                        }
                        None => {}
                    }
                    if let Some(b) = q.border {
                        let _ = write!(out, " border={} {}", num(b.width), color(b.color));
                    }
                    match q.shadow.map(|s| s.elevation) {
                        Some(Some(e)) => {
                            let _ = write!(out, " shadow={e:?}");
                        }
                        Some(None) => out.push_str(" shadow=own"),
                        None => {}
                    }
                    if let Some((m, r)) = q.material {
                        let _ = write!(out, " material={m:?} blur={}", num(r.blur));
                    }
                }
                PaintCmd::Text(t) => {
                    let _ = write!(
                        out,
                        "text {} {} {:?} size={}",
                        name(t.element),
                        t.rect,
                        &*t.text,
                        num(t.font.size),
                    );
                    if t.font.weight != FontSpec::REGULAR {
                        let _ = write!(out, " weight={}", num(t.font.weight));
                    }
                    if !t.font.features.is_empty() {
                        let f: Vec<String> =
                            t.font.features.iter().map(ToString::to_string).collect();
                        let _ = write!(out, " features={}", f.join(","));
                    }
                    if t.truncate {
                        out.push_str(" truncate");
                    }
                    let _ = write!(out, " color={}", color(t.color));
                }
                PaintCmd::Icon(i) => {
                    let _ = write!(
                        out,
                        "icon {} {} {} color={}",
                        name(i.element),
                        i.rect,
                        i.name,
                        color(i.color)
                    );
                }
                PaintCmd::Image(i) => {
                    // Not its id, which differs from run to run.
                    let _ = write!(
                        out,
                        "image {} {} {}x{}",
                        name(i.element),
                        i.rect,
                        i.data.width(),
                        i.data.height()
                    );
                    if !i.radii.is_zero() {
                        let _ = write!(out, " r={}", num(i.radii.top_left));
                    }
                }
                PaintCmd::Surface(s) => {
                    let _ = write!(
                        out,
                        "surface {} {} id={}",
                        name(s.element),
                        s.rect,
                        s.surface.0
                    );
                    if !s.radii.is_zero() {
                        let _ = write!(out, " r={}", num(s.radii.top_left));
                    }
                }
                PaintCmd::Wire(w) => {
                    let p = |p: livspeil_ui_layout::Point| format!("{},{}", num(p.x), num(p.y));
                    let _ = write!(
                        out,
                        "wire {} {} {} {} {} w={} color={}",
                        name(w.element),
                        p(w.from),
                        p(w.c1),
                        p(w.c2),
                        p(w.to),
                        num(w.width),
                        color(w.color)
                    );
                }
            }
            out.push('\n');
        }
        out
    }
}

/// Painting counters.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PaintStats {
    /// Nodes painted.
    pub painted: usize,
    /// Children of culling elements skipped as outside the visible area.
    pub culled: usize,
}

pub(crate) struct PaintInput<'a> {
    pub(crate) tree: &'a Tree,
    pub(crate) layers: &'a Layers,
    pub(crate) viewport: Rect,
    pub(crate) theme: &'a Theme,
    pub(crate) focus: Option<ElementId>,
    pub(crate) focus_visible: bool,
}

/// Paint the whole tree.
pub(crate) fn paint(input: &PaintInput<'_>) -> (Scene, PaintStats) {
    let mut scene = Scene::default();
    let mut stats = PaintStats::default();
    if let Some(root) = input.tree.root {
        paint_node(input, root, input.viewport, &mut scene, &mut stats);
    }
    (scene, stats)
}

/// `visible`: the visible area in the parent's space.
fn paint_node(
    input: &PaintInput<'_>,
    id: ElementId,
    visible: Rect,
    scene: &mut Scene,
    stats: &mut PaintStats,
) {
    let Some(node) = input.tree.nodes.get(&id) else {
        return;
    };
    let opacity = node.opacity(input.layers);
    if opacity <= 0.001 {
        return;
    }
    stats.painted += 1;
    let cmds = &mut scene.commands;
    let transform = node.transform(input.layers);
    let visible = node.clip_inside(transform, visible);
    let transformed = !transform.is_identity();
    if transformed {
        cmds.push(PaintCmd::PushTransform(transform));
    }
    let faded = opacity < 0.999;
    if faded {
        cmds.push(PaintCmd::PushOpacity(opacity));
    }

    let v = &node.visual;
    let bg = node.anims.bg.value();
    let border_color = node.anims.border.value();
    let material = v.material.map(|m| (m, input.theme.material(m)));
    let shadow = v
        .shadow
        .map(|layers| QuadShadow {
            elevation: None,
            layers,
        })
        .or_else(|| {
            let e = v.elevation.or(material.and_then(|(_, r)| r.elevation))?;
            Some(QuadShadow {
                elevation: Some(e),
                layers: input.theme.shadow(e),
            })
        });
    let fill = match material {
        Some((_, r)) if r.tint.alpha > 0.0 => Some(Fill::Solid(r.tint)),
        _ if v.gradient.is_some() => v.gradient.map(|g| {
            let r = node.bounds;
            let at = |u: Vec2| Vec2::new(r.x + r.width * u.x, r.y + r.height * u.y);
            Fill::LinearGradient {
                start: at(g.start),
                end: at(g.end),
                stops: g.stops,
            }
        }),
        _ if bg.alpha > 0.0 => Some(Fill::Solid(bg)),
        _ => None,
    };
    let border = v
        .border
        .map(|(w, _)| Border {
            width: w,
            color: border_color,
        })
        .filter(|b| b.color.alpha > 0.0)
        .or_else(|| {
            material
                .filter(|(_, r)| r.hairline > 0.0)
                .map(|(_, r)| Border {
                    width: 1.0,
                    color: Color::WHITE.with_alpha(r.hairline),
                })
        });
    if fill.is_some() || border.is_some() || shadow.is_some() || material.is_some() {
        cmds.push(PaintCmd::Quad(Quad {
            element: id,
            rect: node.bounds,
            radii: v.radii,
            corners: v.corners,
            fill,
            border,
            shadow,
            material,
        }));
    }
    if let Some(surface) = node.surface {
        cmds.push(PaintCmd::Surface(SurfaceRun {
            element: id,
            rect: node.bounds,
            radii: v.radii,
            surface,
            placeholder: input.theme.colors().surface[1],
        }));
    }
    if let Some(t) = &node.text {
        cmds.push(PaintCmd::Text(TextRun {
            element: id,
            rect: node.bounds,
            text: t.text.clone(),
            font: t.font(input.theme),
            color: t.color.unwrap_or(input.theme.colors().text_primary),
            truncate: t.truncate,
        }));
    }
    if let Some(i) = &node.icon {
        cmds.push(PaintCmd::Icon(IconRun {
            element: id,
            rect: node.bounds,
            name: i.name.clone(),
            color: i.color.unwrap_or(input.theme.colors().text_primary),
        }));
    }
    if let Some(data) = &node.image {
        cmds.push(PaintCmd::Image(ImageRun {
            element: id,
            rect: node.bounds,
            radii: v.radii,
            data: data.clone(),
        }));
    }
    let o = node.bounds.origin();
    for w in &node.wires {
        let wire = crate::wire::Wire {
            element: id,
            from: w.from + o,
            c1: w.c1 + o,
            c2: w.c2 + o,
            to: w.to + o,
            ..*w
        };
        if !node.cull || wire.bounds().intersects(&visible) {
            cmds.push(PaintCmd::Wire(wire));
        }
    }

    if !node.children.is_empty() {
        if v.clip {
            scene.commands.push(PaintCmd::PushClip {
                rect: node.bounds,
                radii: v.radii,
            });
        }
        for c in &node.children {
            if node.cull
                && let Some(child) = input.tree.nodes.get(c)
                && node.culls(input.layers, child, visible)
            {
                stats.culled += 1;
                continue;
            }
            paint_node(input, *c, visible, scene, stats);
        }
        if v.clip {
            scene.commands.push(PaintCmd::PopClip);
        }
    }

    if input.focus == Some(id) && input.focus_visible {
        scene.commands.push(PaintCmd::Quad(Quad {
            element: id,
            rect: node.bounds.inflate(2.0),
            radii: v.radii.grow(2.0),
            corners: v.corners,
            fill: None,
            border: Some(Border {
                width: 2.0,
                color: input.theme.colors().focus_ring,
            }),
            shadow: None,
            material: None,
        }));
    }
    if faded {
        scene.commands.push(PaintCmd::PopOpacity);
    }
    if transformed {
        scene.commands.push(PaintCmd::PopTransform);
    }
}
