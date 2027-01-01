// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: MPL-2.0

//! Elements: the cheap description a view's `render` returns. The App diffs
//! it into the retained tree by [`ElementId`].

use std::fmt;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use livspeil_ui_layout::style::{
    AlignItems, Dimension, FlexDirection, JustifyContent, LengthPercentage, LengthPercentageAuto,
    Position, length,
};
use livspeil_ui_layout::{Corners, Rect, Style, Transform2D, Vec2, taffy};
use livspeil_ui_theme::{Color, Easing, Elevation, Material, MotionClass, Shadow};

use crate::app::{App, EventCx};
use crate::entity::{AnyView, Render, View};
use crate::image::ImageData;
use crate::input::{ClickEvent, DragEvent, ImeEvent, KeyEvent, PointerEvent};
use crate::layer::Layer;
use crate::paint::{CornerShape, GradientStops};
use crate::text_measure::FontSpec;
use livspeil_ui_theme::{FaceProfile, FontFeature, FontRole};

/// Cheaply clonable string.
pub type SharedString = Rc<str>;

/// Stable identity of an element: a hash of its parent's id and its key
/// (or its position among unkeyed siblings). Used for diffing, focus,
/// animations, per-element state and accessibility node ids.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ElementId(pub u64);

impl fmt::Debug for ElementId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ElementId({:016x})", self.0)
    }
}

const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
const FNV_PRIME: u64 = 0x0100_0000_01b3;

fn fnv(mut h: u64, bytes: &[u8]) -> u64 {
    for b in bytes {
        h ^= u64::from(*b);
        h = h.wrapping_mul(FNV_PRIME);
    }
    h
}

impl ElementId {
    /// The window root.
    pub const ROOT: ElementId = ElementId(FNV_OFFSET);

    /// The id of a child with explicit `key`.
    #[must_use]
    pub fn child(self, key: &str) -> ElementId {
        let h = fnv(fnv(self.0, &self.0.to_le_bytes()), b"k");
        ElementId(fnv(h, key.as_bytes()))
    }

    /// The id of the `index`th unkeyed child.
    #[must_use]
    pub fn child_index(self, index: usize) -> ElementId {
        let h = fnv(fnv(self.0, &self.0.to_le_bytes()), b"i");
        ElementId(fnv(h, &(index as u64).to_le_bytes()))
    }
}

/// Animated visual properties a refinement (hover, active, focus) can change.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct Refinement {
    pub(crate) background: Option<Color>,
    pub(crate) border_color: Option<Color>,
    pub(crate) opacity: Option<f32>,
    pub(crate) translate: Option<Vec2>,
    pub(crate) scale: Option<f32>,
}

impl Refinement {
    /// Background color.
    #[must_use]
    pub fn bg(mut self, c: Color) -> Self {
        self.background = Some(c);
        self
    }
    /// Border color.
    #[must_use]
    pub fn border_color(mut self, c: Color) -> Self {
        self.border_color = Some(c);
        self
    }
    /// Opacity.
    #[must_use]
    pub fn opacity(mut self, o: f32) -> Self {
        self.opacity = Some(o);
        self
    }
    /// Translation.
    #[must_use]
    pub fn translate(mut self, v: Vec2) -> Self {
        self.translate = Some(v);
        self
    }
    /// Uniform scale about the center.
    #[must_use]
    pub fn scale(mut self, s: f32) -> Self {
        self.scale = Some(s);
        self
    }
}

/// How visual changes animate.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Transition {
    /// The active profile style, retaining intentional release damping.
    ///
    /// Use this for a pointer or gesture release. The convenience
    /// [`Element::transition`] method uses [`Self::Settled`] instead.
    Motion(MotionClass),
    /// The active profile style without overshoot.
    ///
    /// This is the policy for changes started by a key, button, menu or
    /// workspace switch: nothing was thrown, so nothing bounces.
    Settled(MotionClass),
    /// A fixed tween.
    Tween(Duration, Easing),
}

/// A linear gradient across an element ([`Element::gradient_x`],
/// [`Element::gradient_y`]): its ends in fractions of the element's box.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Gradient {
    pub(crate) start: Vec2,
    pub(crate) end: Vec2,
    pub(crate) stops: GradientStops,
}

/// Base visual style.
#[derive(Clone, Debug, PartialEq)]
pub struct Visual {
    pub(crate) background: Option<Color>,
    pub(crate) gradient: Option<Gradient>,
    pub(crate) border: Option<(f32, Color)>,
    pub(crate) radii: Corners,
    pub(crate) corners: CornerShape,
    pub(crate) elevation: Option<Elevation>,
    pub(crate) shadow: Option<Shadow>,
    pub(crate) material: Option<Material>,
    pub(crate) opacity: f32,
    pub(crate) translate: Vec2,
    pub(crate) scale: f32,
    pub(crate) transform: Transform2D,
    pub(crate) clip: bool,
    pub(crate) hover: Option<Refinement>,
    pub(crate) active: Option<Refinement>,
    /// Pressed with its parent ([`Element::press_with_parent`]).
    pub(crate) press_with_parent: bool,
    pub(crate) focused: Option<Refinement>,
    pub(crate) transition: Option<Transition>,
    pub(crate) motion_scope: Option<SharedString>,
}

impl Default for Visual {
    fn default() -> Self {
        Visual {
            background: None,
            gradient: None,
            border: None,
            radii: Corners::default(),
            corners: CornerShape::Continuous,
            elevation: None,
            shadow: None,
            material: None,
            opacity: 1.0,
            translate: Vec2::ZERO,
            scale: 1.0,
            transform: Transform2D::IDENTITY,
            clip: false,
            hover: None,
            active: None,
            press_with_parent: false,
            focused: None,
            transition: None,
            motion_scope: None,
        }
    }
}

/// Event phase.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    /// Root to target.
    Capture,
    /// Target to root.
    Bubble,
}

/// Which pointer events a handler wants.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PointerFilter {
    /// Button down.
    Down,
    /// Button up.
    Up,
    /// Move.
    Move,
    /// Scroll.
    Scroll,
}

pub(crate) type PointerHandler = Rc<dyn Fn(&PointerEvent, &mut EventCx<'_>)>;
pub(crate) type ClickHandler = Rc<dyn Fn(&ClickEvent, &mut EventCx<'_>)>;
pub(crate) type DragHandler = Rc<dyn Fn(&DragEvent, &mut EventCx<'_>)>;
pub(crate) type DragAtPress = Rc<dyn Fn(&App) -> bool>;
pub(crate) type KeyHandler = Rc<dyn Fn(&KeyEvent, &mut EventCx<'_>)>;
pub(crate) type TextHandler = Rc<dyn Fn(&str, &mut EventCx<'_>)>;
pub(crate) type ImeHandler = Rc<dyn Fn(&ImeEvent, &mut EventCx<'_>)>;
pub(crate) type ActionHandler = Rc<dyn Fn(&mut EventCx<'_>)>;
pub(crate) type WindowHandler = Rc<dyn Fn(crate::WindowRequest, &mut EventCx<'_>)>;

/// Event handlers of one element.
#[derive(Default)]
pub(crate) struct Handlers {
    pub(crate) pointer: Vec<(PointerFilter, Phase, PointerHandler)>,
    pub(crate) click: Option<ClickHandler>,
    pub(crate) drag: Option<DragHandler>,
    pub(crate) drag_at_press: Option<DragAtPress>,
    pub(crate) key: Vec<(Phase, KeyHandler)>,
    pub(crate) text: Option<TextHandler>,
    pub(crate) ime: Option<ImeHandler>,
    pub(crate) grab: Option<crate::grab::GrabHandler>,
    pub(crate) actions: Vec<(SharedString, ActionHandler)>,
    /// The element is a window around its subtree ([`Element::on_window_request`]).
    pub(crate) window: Option<WindowHandler>,
}

impl fmt::Debug for Handlers {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Handlers")
            .field("pointer", &self.pointer.len())
            .field("click", &self.click.is_some())
            .field("drag", &self.drag.is_some())
            .field("window", &self.window.is_some())
            .field("key", &self.key.len())
            .field(
                "actions",
                &self.actions.iter().map(|a| &*a.0).collect::<Vec<_>>(),
            )
            .finish_non_exhaustive()
    }
}

/// The content and font of a text element; unset attributes come from
/// the theme (body face and size, regular weight, primary text color).
#[derive(Clone, Debug, PartialEq)]
pub struct TextSpec {
    pub(crate) text: SharedString,
    pub(crate) face: FontRole,
    /// A family of its own in place of the role's (a preview of a
    /// family); where it is missing the role's default draws.
    pub(crate) family: Option<Arc<FaceProfile>>,
    pub(crate) size: Option<f32>,
    pub(crate) weight: Option<f32>,
    pub(crate) features: Vec<FontFeature>,
    pub(crate) color: Option<Color>,
    pub(crate) tracking: f32,
    pub(crate) truncate: bool,
    pub(crate) nowrap: bool,
}

impl TextSpec {
    /// The resolved font.
    pub(crate) fn font(&self, theme: &livspeil_ui_theme::Theme) -> FontSpec {
        let size = self.size.unwrap_or_else(|| theme.metrics().body);
        FontSpec {
            face: self.face,
            profile: self
                .family
                .clone()
                .unwrap_or_else(|| Arc::clone(theme.tokens.typography.get(self.face))),
            size,
            weight: self.weight.unwrap_or(FontSpec::REGULAR),
            features: self.features.clone(),
            tracking: self.tracking,
        }
    }
}

/// The content of an icon element; an unset color is the theme's primary
/// text color.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct IconSpec {
    pub(crate) name: SharedString,
    pub(crate) color: Option<Color>,
}

#[derive(Debug)]
pub(crate) enum ElementKind {
    Div,
    Text(TextSpec),
    Icon(IconSpec),
    Image(ImageData),
    View(AnyView),
}

/// An element: layout style, visuals, handlers and children.
#[derive(Debug)]
pub struct Element {
    pub(crate) key: Option<SharedString>,
    pub(crate) name: Option<SharedString>,
    pub(crate) kind: ElementKind,
    pub(crate) style: Style,
    pub(crate) visual: Visual,
    pub(crate) children: Vec<Element>,
    pub(crate) handlers: Option<Box<Handlers>>,
    pub(crate) tab_index: Option<i32>,
    pub(crate) focus_scope: bool,
    pub(crate) focus_home: bool,
    pub(crate) keeps_focus: bool,
    pub(crate) claims_keys: bool,
    pub(crate) key_context: Option<SharedString>,
    pub(crate) layer: Option<Layer>,
    pub(crate) cull: bool,
    pub(crate) hit_test: bool,
    pub(crate) semantics: Option<Box<crate::semantics::Semantics>>,
    pub(crate) wires: Vec<crate::wire::Wire>,
    pub(crate) surface: Option<crate::paint::SurfaceId>,
}

/// A container element.
#[must_use]
pub fn div() -> Element {
    Element::new(ElementKind::Div)
}

/// A text element, sized by the installed
/// [`TextMeasurer`](crate::TextMeasurer).
#[must_use]
pub fn text(text: impl Into<SharedString>) -> Element {
    Element::new(ElementKind::Text(TextSpec {
        text: text.into(),
        face: FontRole::Sans,
        family: None,
        size: None,
        weight: None,
        features: Vec::new(),
        color: None,
        tracking: 0.0,
        truncate: false,
        nowrap: false,
    }))
}

/// Edge length of an icon element that is not given a size.
const ICON_SIZE: f32 = 16.0;

/// An icon element: the renderer's icon `name` (a Boxicons name such as
/// `filled/bx-copy`), tinted with [`Element::text_color`]. It is 16x16 and does
/// not shrink; set another size with [`Element::size`]. The icon is drawn
/// square and centered in the element. The core does not know which names
/// exist; the renderer draws a placeholder for unknown ones.
#[must_use]
pub fn icon(name: impl Into<SharedString>) -> Element {
    let mut el = Element::new(ElementKind::Icon(IconSpec {
        name: name.into(),
        color: None,
    }));
    el.style.flex_shrink = 0.0;
    el.size(ICON_SIZE, ICON_SIZE)
}

/// An image element: `data` stretched over the element, cut by its corner
/// radii. It is as large as the image has pixels and does not shrink; set
/// another size with [`Element::size`].
#[must_use]
#[allow(clippy::cast_precision_loss)]
pub fn image(data: ImageData) -> Element {
    let (w, h) = (data.width() as f32, data.height() as f32);
    let mut el = Element::new(ElementKind::Image(data));
    el.style.flex_shrink = 0.0;
    el.size(w, h)
}

impl<V: Render> From<View<V>> for Element {
    fn from(view: View<V>) -> Self {
        Element::new(ElementKind::View(view.into_any()))
    }
}

impl Element {
    /// Whether this element stands for a view ([`Element::view`]). Such an
    /// element takes a key; its style and layer are the view's own root's.
    #[must_use]
    pub fn is_view(&self) -> bool {
        matches!(self.kind, ElementKind::View(_))
    }

    fn new(kind: ElementKind) -> Self {
        Element {
            key: None,
            name: None,
            kind,
            // Every element is a containing block (CSS `position:
            // relative`), so absolutely positioned children are placed in
            // their parent, not in the nearest positioned ancestor.
            style: Style {
                position: Position::Relative,
                ..Style::default()
            },
            visual: Visual::default(),
            children: Vec::new(),
            handlers: None,
            tab_index: None,
            focus_scope: false,
            focus_home: false,
            keeps_focus: false,
            claims_keys: false,
            key_context: None,
            layer: None,
            cull: false,
            hit_test: true,
            semantics: None,
            wires: Vec::new(),
            surface: None,
        }
    }

    /// Embed a view; it renders separately and only when it is notified.
    ///
    /// The element only places the view: of what is set on it, just the key
    /// is kept. Style, layer and handlers belong on the view's own root.
    #[must_use]
    pub fn view<V: Render>(view: &View<V>) -> Element {
        Element::from(*view)
    }

    // ---- identity ----

    /// Explicit key: the element keeps its id (state, focus, animations)
    /// when siblings are reordered.
    #[must_use]
    pub fn key(mut self, key: impl Into<SharedString>) -> Self {
        self.key = Some(key.into());
        self
    }

    /// Debug name for dumps (defaults to the key or kind).
    #[must_use]
    pub fn name(mut self, name: impl Into<SharedString>) -> Self {
        self.name = Some(name.into());
        self
    }

    // ---- children ----

    /// Add a child.
    #[must_use]
    pub fn child(mut self, child: impl Into<Element>) -> Self {
        self.children.push(child.into());
        self
    }

    /// Add children.
    #[must_use]
    pub fn children(mut self, children: impl IntoIterator<Item = Element>) -> Self {
        self.children.extend(children);
        self
    }

    // ---- layout ----

    /// Edit the Taffy style directly (grid templates and anything else).
    #[must_use]
    pub fn style(mut self, f: impl FnOnce(&mut Style)) -> Self {
        f(&mut self.style);
        self
    }

    /// Fixed size.
    #[must_use]
    pub fn size(self, w: f32, h: f32) -> Self {
        self.w(w).h(h)
    }

    /// Fixed width.
    #[must_use]
    pub fn w(mut self, w: f32) -> Self {
        self.style.size.width = Dimension::length(w);
        self
    }

    /// Fixed height.
    #[must_use]
    pub fn h(mut self, h: f32) -> Self {
        self.style.size.height = Dimension::length(h);
        self
    }

    /// Full width of the parent.
    #[must_use]
    pub fn w_full(mut self) -> Self {
        self.style.size.width = Dimension::percent(1.0);
        self
    }

    /// Full height of the parent.
    #[must_use]
    pub fn h_full(mut self) -> Self {
        self.style.size.height = Dimension::percent(1.0);
        self
    }

    /// Padding on all sides.
    #[must_use]
    pub fn p(mut self, v: f32) -> Self {
        let l = LengthPercentage::length(v);
        self.style.padding = taffy::Rect {
            left: l,
            right: l,
            top: l,
            bottom: l,
        };
        self
    }

    /// Horizontal padding.
    #[must_use]
    pub fn px(mut self, v: f32) -> Self {
        let l = LengthPercentage::length(v);
        self.style.padding.left = l;
        self.style.padding.right = l;
        self
    }

    /// Vertical padding.
    #[must_use]
    pub fn py(mut self, v: f32) -> Self {
        let l = LengthPercentage::length(v);
        self.style.padding.top = l;
        self.style.padding.bottom = l;
        self
    }

    /// Gap between children.
    #[must_use]
    pub fn gap(mut self, v: f32) -> Self {
        self.style.gap = taffy::Size {
            width: length(v),
            height: length(v),
        };
        self
    }

    /// Lay children out in a row (the default).
    #[must_use]
    pub fn flex_row(mut self) -> Self {
        self.style.flex_direction = FlexDirection::Row;
        self
    }

    /// Lay children out in a column.
    #[must_use]
    pub fn flex_col(mut self) -> Self {
        self.style.flex_direction = FlexDirection::Column;
        self
    }

    /// Grow to fill free space.
    #[must_use]
    pub fn grow(mut self) -> Self {
        self.style.flex_grow = 1.0;
        self
    }

    /// Center children on the cross axis.
    #[must_use]
    pub fn items_center(mut self) -> Self {
        self.style.align_items = AlignItems::CENTER;
        self
    }

    /// Center children on the main axis.
    #[must_use]
    pub fn justify_center(mut self) -> Self {
        self.style.justify_content = JustifyContent::CENTER;
        self
    }

    /// Absolutely positioned at `rect` within the parent.
    #[must_use]
    pub fn absolute(mut self, rect: Rect) -> Self {
        self.style.position = Position::Absolute;
        self.style.inset.left = LengthPercentageAuto::length(rect.x);
        self.style.inset.top = LengthPercentageAuto::length(rect.y);
        self.size(rect.width, rect.height)
    }

    // ---- visuals ----

    /// Background color.
    #[must_use]
    pub fn bg(mut self, c: Color) -> Self {
        self.visual.background = Some(c);
        self
    }

    /// A left-to-right gradient fill (it replaces the background): `from`
    /// up to the fraction `start` of the width, then to `to` at the
    /// fraction `end`, which holds to the right edge. Not animated.
    #[must_use]
    pub fn gradient_x(mut self, from: Color, to: Color, start: f32, end: f32) -> Self {
        self.visual.gradient = Some(Gradient {
            start: Vec2::new(start, 0.0),
            end: Vec2::new(end, 0.0),
            stops: GradientStops::two(from, to),
        });
        self
    }

    /// A linear gradient fill (it replaces the background) from `start` to
    /// `end`, points in fractions of the element's box (outside 0..=1 too:
    /// a gradient that runs on beyond the box).
    #[must_use]
    pub fn gradient(mut self, start: Vec2, end: Vec2, stops: GradientStops) -> Self {
        self.visual.gradient = Some(Gradient { start, end, stops });
        self
    }

    /// How the corners are shaped (continuous unless set).
    #[must_use]
    pub fn corner_shape(mut self, shape: CornerShape) -> Self {
        self.visual.corners = shape;
        self
    }

    /// A drop shadow of its own, in place of its elevation's.
    #[must_use]
    pub fn shadow(mut self, shadow: Shadow) -> Self {
        self.visual.shadow = Some(shadow);
        self
    }

    /// Inner border.
    #[must_use]
    pub fn border(mut self, width: f32, c: Color) -> Self {
        self.visual.border = Some((width, c));
        self
    }

    /// Uniform corner radius.
    #[must_use]
    pub fn rounded(mut self, r: f32) -> Self {
        self.visual.radii = Corners::all(r);
        self
    }

    /// Per-corner radii.
    #[must_use]
    pub fn radii(mut self, r: Corners) -> Self {
        self.visual.radii = r;
        self
    }

    /// Shadow.
    #[must_use]
    pub fn elevation(mut self, e: Elevation) -> Self {
        self.visual.elevation = Some(e);
        self
    }

    /// Surface material (recipe resolved from the theme and tier).
    #[must_use]
    pub fn material(mut self, m: Material) -> Self {
        self.visual.material = Some(m);
        self
    }

    /// Opacity of the element and its subtree.
    #[must_use]
    pub fn opacity(mut self, o: f32) -> Self {
        self.visual.opacity = o;
        self
    }

    /// Translation (animatable).
    #[must_use]
    pub fn translate(mut self, v: Vec2) -> Self {
        self.visual.translate = v;
        self
    }

    /// Uniform scale about the center (animatable).
    #[must_use]
    pub fn scale(mut self, s: f32) -> Self {
        self.visual.scale = s;
        self
    }

    /// An extra static transform about the center.
    #[must_use]
    pub fn transform(mut self, t: Transform2D) -> Self {
        self.visual.transform = t;
        self
    }

    /// Clip children to the bounds (and hit testing with them).
    ///
    /// What is clipped does not size the box either: its layout overflow
    /// is hidden in both axes, so, as a CSS scroll container, it has no
    /// automatic minimum size and a flex item holding more than fits
    /// shrinks to the room there is instead of overflowing its parent
    /// (D125). A scroll view's root clips, and gets this with it.
    #[must_use]
    pub fn clip(mut self) -> Self {
        self.visual.clip = true;
        self.style.overflow = livspeil_ui_layout::taffy::Point {
            x: livspeil_ui_layout::style::Overflow::Hidden,
            y: livspeil_ui_layout::style::Overflow::Hidden,
        };
        self
    }

    /// Visual changes while hovered.
    #[must_use]
    pub fn hover(mut self, f: impl FnOnce(Refinement) -> Refinement) -> Self {
        self.visual.hover = Some(f(Refinement::default()));
        self
    }

    /// Visual changes while pressed.
    #[must_use]
    pub fn active(mut self, f: impl FnOnce(Refinement) -> Refinement) -> Self {
        self.visual.active = Some(f(Refinement::default()));
        self
    }

    /// Show the pressed look ([`Element::active`]) while the parent is
    /// pressed too: what a button holds, which takes no input itself.
    #[must_use]
    pub fn press_with_parent(mut self) -> Self {
        self.visual.press_with_parent = true;
        self
    }

    /// Visual changes while focused from the keyboard.
    #[must_use]
    pub fn focus_visual(mut self, f: impl FnOnce(Refinement) -> Refinement) -> Self {
        self.visual.focused = Some(f(Refinement::default()));
        self
    }

    /// Animate visual changes with the settled motion policy.
    ///
    /// Built-in profiles use bounded curves. A configured spring is also
    /// clamped here because this path is used for ordinary UI changes, not a
    /// pointer-release hand-off.
    #[must_use]
    pub fn transition(mut self, class: MotionClass) -> Self {
        self.visual.transition = Some(Transition::Settled(class));
        self
    }

    /// Animate visual changes with a tween, or not at all (`None`).
    #[must_use]
    pub fn transition_with(mut self, t: Option<Transition>) -> Self {
        self.visual.transition = t;
        self
    }

    /// Motion scope (`[overrides.<scope>]` in `motion.toml`).
    #[must_use]
    pub fn motion_scope(mut self, scope: impl Into<SharedString>) -> Self {
        self.visual.motion_scope = Some(scope.into());
        self
    }

    /// Text size (text elements).
    #[must_use]
    pub fn font_size(mut self, size: f32) -> Self {
        if let ElementKind::Text(t) = &mut self.kind {
            t.size = Some(size);
        }
        self
    }

    /// Font weight, CSS 1..=1000 (text elements; default 400).
    #[must_use]
    pub fn font_weight(mut self, weight: f32) -> Self {
        if let ElementKind::Text(t) = &mut self.kind {
            t.weight = Some(weight);
        }
        self
    }

    /// Add an OpenType feature, e.g. [`FontFeature::TNUM`] (text
    /// elements). A later setting of the same tag replaces an earlier one.
    #[must_use]
    pub fn font_feature(mut self, feature: FontFeature) -> Self {
        if let ElementKind::Text(t) = &mut self.kind {
            t.features.retain(|f| f.tag != feature.tag);
            t.features.push(feature);
        }
        self
    }

    /// Draw in the face for headings and display (text elements).
    #[must_use]
    pub fn heading(mut self) -> Self {
        if let ElementKind::Text(t) = &mut self.kind {
            t.face = FontRole::Display;
        }
        self
    }

    /// Draw in the mono face (text elements).
    #[must_use]
    pub fn mono(mut self) -> Self {
        if let ElementKind::Text(t) = &mut self.kind {
            t.face = FontRole::Mono;
        }
        self
    }

    /// Draw in `family`, set by Livspeil's profile of it, in place of the
    /// role's family (text elements): a family's name shown in that family.
    /// Where it is not installed, the role's default draws.
    #[must_use]
    pub fn font_family(mut self, family: &str) -> Self {
        if let ElementKind::Text(t) = &mut self.kind {
            t.family = Some(Arc::new(FaceProfile::of(family)));
        }
        self
    }

    /// Extra letter spacing in em (text elements; unset, the face's own).
    #[must_use]
    pub fn tracking(mut self, em: f32) -> Self {
        if let ElementKind::Text(t) = &mut self.kind {
            t.tracking = em;
        }
        self
    }

    /// Keep the text on one line and, when its box is narrower than the
    /// text, cut it at a grapheme boundary and end it with an ellipsis
    /// (text elements). Its min-content width is zero, so it shrinks in
    /// flex rows instead of pushing its siblings out; give it
    /// [`Element::grow`] or a width to let it take the room there is. The
    /// full text stays in the element's semantics (its accessible label).
    #[must_use]
    pub fn truncate(mut self) -> Self {
        if let ElementKind::Text(t) = &mut self.kind {
            t.truncate = true;
        }
        self
    }

    /// Keep the text on one line: its min-content width is all of it, so
    /// a flex item holding it never shrinks below it (text elements). For
    /// a label that a wrap would break, such as a button's, a keycap or a
    /// tab's title; other text wraps between words and can shrink to its
    /// widest one (D125).
    #[must_use]
    pub fn nowrap(mut self) -> Self {
        if let ElementKind::Text(t) = &mut self.kind {
            t.nowrap = true;
        }
        self
    }

    /// Text color (text and icon elements).
    #[must_use]
    pub fn text_color(mut self, c: Color) -> Self {
        match &mut self.kind {
            ElementKind::Text(t) => t.color = Some(c),
            ElementKind::Icon(i) => i.color = Some(c),
            ElementKind::Div | ElementKind::Image(_) | ElementKind::View(_) => {}
        }
        self
    }

    // ---- behavior ----

    /// Apply `layer`'s properties to this element and its subtree (see
    /// [`Layer`]).
    #[must_use]
    pub fn layer(mut self, layer: Layer) -> Self {
        self.layer = Some(layer);
        self
    }

    /// Neither paint nor hit the children (and own wires) outside the
    /// visible area: the clips above this element mapped into its space.
    /// For large content moving under a clip (a canvas, a long list).
    /// Children are tested by their own box, so they must not draw far
    /// outside it.
    #[must_use]
    pub fn cull_offscreen(mut self) -> Self {
        self.cull = true;
        self
    }

    /// Whether the element can be the target of pointer events (children
    /// still can). Default true.
    #[must_use]
    pub fn hit_test(mut self, on: bool) -> Self {
        self.hit_test = on;
        self
    }

    /// Show the external picture `id` filling the element, above its
    /// background and below its children, cut by its corner radii.
    #[must_use]
    pub fn surface(mut self, id: crate::paint::SurfaceId) -> Self {
        self.surface = Some(id);
        self
    }

    /// Focusable, in tab order (tab index 0).
    #[must_use]
    pub fn focusable(self) -> Self {
        self.tab_index(0)
    }

    /// Focusable with a tab index: positive indices come first in
    /// ascending order, then 0 in tree order; negative indices are
    /// focusable by pointer or code but skipped by Tab.
    #[must_use]
    pub fn tab_index(mut self, index: i32) -> Self {
        self.tab_index = Some(index);
        self
    }

    /// Tab traversal stays inside this subtree while focus is in it.
    #[must_use]
    pub fn focus_scope(mut self) -> Self {
        self.focus_scope = true;
        self
    }

    /// The window's home for keys: with nothing focused (a press on
    /// something that takes no focus, the focused element removed), or only
    /// something around it, keys, text and actions go here as if it were
    /// focused, instead of to the window alone, so an app's shortcuts are
    /// never cut off. It need not be focusable. With several, the first in
    /// tree order.
    #[must_use]
    pub fn focus_home(mut self) -> Self {
        self.focus_home = true;
        self
    }

    /// A press here leaves the focus where it is: for a menubar or a tool
    /// bar, which act on what has it.
    #[must_use]
    pub fn keeps_focus(mut self) -> Self {
        self.keeps_focus = true;
        self
    }

    /// While `claims` and this element has the focus, or is around what has
    /// it, every key is its own, the shortcuts of what is around it too: a
    /// key handler above that takes keys for itself (a desktop's shortcuts,
    /// in the capture phase) asks [`App::keys_claimed`] and lets the key
    /// through. For a field that records a shortcut, which must be able to
    /// take any.
    #[must_use]
    pub fn claims_keys(mut self, claims: bool) -> Self {
        self.claims_keys = claims;
        self
    }

    /// Key context for keymap bindings (`[contexts.<name>]`).
    #[must_use]
    pub fn key_context(mut self, name: impl Into<SharedString>) -> Self {
        self.key_context = Some(name.into());
        self
    }

    pub(crate) fn handlers_mut(&mut self) -> &mut Handlers {
        self.handlers.get_or_insert_with(Box::default)
    }

    /// Pointer handler for `filter` events in `phase`.
    #[must_use]
    pub fn on_pointer(
        mut self,
        filter: PointerFilter,
        phase: Phase,
        f: impl Fn(&PointerEvent, &mut EventCx<'_>) + 'static,
    ) -> Self {
        self.handlers_mut()
            .pointer
            .push((filter, phase, Rc::new(f)));
        self
    }

    /// Pointer down (bubble).
    #[must_use]
    pub fn on_pointer_down(self, f: impl Fn(&PointerEvent, &mut EventCx<'_>) + 'static) -> Self {
        self.on_pointer(PointerFilter::Down, Phase::Bubble, f)
    }

    /// Pointer up (bubble).
    #[must_use]
    pub fn on_pointer_up(self, f: impl Fn(&PointerEvent, &mut EventCx<'_>) + 'static) -> Self {
        self.on_pointer(PointerFilter::Up, Phase::Bubble, f)
    }

    /// Pointer move (bubble).
    #[must_use]
    pub fn on_pointer_move(self, f: impl Fn(&PointerEvent, &mut EventCx<'_>) + 'static) -> Self {
        self.on_pointer(PointerFilter::Move, Phase::Bubble, f)
    }

    /// Scroll (bubble).
    #[must_use]
    pub fn on_scroll(self, f: impl Fn(&PointerEvent, &mut EventCx<'_>) + 'static) -> Self {
        self.on_pointer(PointerFilter::Scroll, Phase::Bubble, f)
    }

    /// Click with the left button (and `ui.activate` when focused).
    #[must_use]
    pub fn on_click(mut self, f: impl Fn(&ClickEvent, &mut EventCx<'_>) + 'static) -> Self {
        self.handlers_mut().click = Some(Rc::new(f));
        self
    }

    /// Drag gesture (the deepest element with a drag handler under the
    /// pointer-down position receives it).
    #[must_use]
    pub fn on_drag(mut self, f: impl Fn(&DragEvent, &mut EventCx<'_>) + 'static) -> Self {
        self.handlers_mut().drag = Some(Rc::new(f));
        self
    }

    /// Start the drag of [`Self::on_drag`] with the press itself while `when`
    /// says so, and not once the pointer went past the drag threshold: for
    /// what moves by itself and is caught by the press. If the pointer never
    /// goes that far the drag is cancelled at its release, and a click is
    /// still a click.
    #[must_use]
    pub fn drag_at_press(mut self, when: impl Fn(&App) -> bool + 'static) -> Self {
        self.handlers_mut().drag_at_press = Some(Rc::new(when));
        self
    }

    /// Key handler in `phase` (focused path), before keymap actions.
    #[must_use]
    pub fn on_key(
        mut self,
        phase: Phase,
        f: impl Fn(&KeyEvent, &mut EventCx<'_>) + 'static,
    ) -> Self {
        self.handlers_mut().key.push((phase, Rc::new(f)));
        self
    }

    /// Text input (focused path, bubble).
    #[must_use]
    pub fn on_text_input(mut self, f: impl Fn(&str, &mut EventCx<'_>) + 'static) -> Self {
        self.handlers_mut().text = Some(Rc::new(f));
        self
    }

    /// IME events (focused path, bubble).
    #[must_use]
    pub fn on_ime(mut self, f: impl Fn(&ImeEvent, &mut EventCx<'_>) + 'static) -> Self {
        self.handlers_mut().ime = Some(Rc::new(f));
        self
    }

    /// Handle a named action (dispatched from the focused element upward).
    #[must_use]
    pub fn on_action(mut self, action: &str, f: impl Fn(&mut EventCx<'_>) + 'static) -> Self {
        self.handlers_mut()
            .actions
            .push((action.into(), Rc::new(f)));
        self
    }
}
