// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: MPL-2.0

//! [`Panel`] (a titled Solid or Frost surface) and [`DockView`] (panels
//! around a center on `livspeil_ui_layout::Dock`, with draggable splitters
//! and collapsible sides).

use std::fmt;
use std::rc::Rc;
use std::time::Duration;

use livspeil_ui_core::{
    Animated, App, CursorShape, DOUBLE_PRESS_TIME, DragPhase, Element, PointerKind, Render,
    SharedString, View, ViewContext, div, text,
};
use livspeil_ui_layout::style::{Dimension, LengthPercentageAuto, Position};
use livspeil_ui_layout::{Dock, DockEdge, DockSide, SplitterDrag, Vec2};
use livspeil_ui_theme::{Material, MotionClass, MotionSpec, PropertyKind, Theme};

use crate::semantics::{Role, Semantics};
use crate::style::{self, metrics};

/// Motion scope of panel animations (`[overrides.panels]`).
pub const PANEL_SCOPE: &str = "panels";

/// A panel's surface.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum PanelMaterial {
    /// Dense tools and inspectors: surface.1/2 with a hairline.
    #[default]
    Solid,
    /// Sidebars and docks: backdrop blur.
    Frost,
}

/// A titled panel: header row (title and trailing actions) over a body
/// that fills the rest and clips.
pub struct Panel {
    title: SharedString,
    material: PanelMaterial,
    actions: Vec<Element>,
    body: Vec<Element>,
    radius: Option<f32>,
}

impl fmt::Debug for Panel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Panel")
            .field("title", &self.title)
            .field("material", &self.material)
            .finish_non_exhaustive()
    }
}

impl Panel {
    /// A Solid panel.
    #[must_use]
    pub fn new(title: impl Into<SharedString>) -> Self {
        Panel {
            title: title.into(),
            material: PanelMaterial::Solid,
            actions: Vec::new(),
            body: Vec::new(),
            radius: None,
        }
    }

    /// Use the Frost material.
    #[must_use]
    pub fn frost(mut self) -> Self {
        self.material = PanelMaterial::Frost;
        self
    }

    /// Set the material.
    #[must_use]
    pub fn material(mut self, m: PanelMaterial) -> Self {
        self.material = m;
        self
    }

    /// Corner radius (default none: docked panels are square).
    #[must_use]
    pub fn rounded(mut self, r: f32) -> Self {
        self.radius = Some(r);
        self
    }

    /// A trailing header item (an icon button, a menu).
    #[must_use]
    pub fn action(mut self, el: Element) -> Self {
        self.actions.push(el);
        self
    }

    /// Body content.
    #[must_use]
    pub fn child(mut self, el: impl Into<Element>) -> Self {
        self.body.push(el.into());
        self
    }

    /// Semantics: a `Panel` (group) named by its title.
    #[must_use]
    pub fn semantics(&self) -> Semantics {
        Semantics::new(Role::Panel).label(&*self.title)
    }

    /// Build the element (fills its parent).
    #[must_use]
    pub fn render(self, theme: &Theme) -> Element {
        let m = metrics(theme);
        let c = theme.colors();
        let sem = self.semantics();
        let header = div()
            .key("header")
            .h(m.height + 4.0)
            .px(m.pad_x)
            .flex_row()
            .items_center()
            .gap(m.gap)
            .child(
                text(self.title.clone())
                    .key("title")
                    .font_size(m.font)
                    .font_weight(600.0)
                    .text_color(c.text_primary)
                    .hit_test(false)
                    .grow(),
            )
            .children(self.actions);
        let rule = div().key("rule").h(1.0).bg(style::hairline(theme));
        let body = div()
            .key("body")
            .grow()
            .flex_col()
            .clip()
            .style(|s| s.min_size.height = LengthPercentageAuto::length(0.0))
            .children(self.body);
        let el = div()
            .name(format!("panel:{}", self.title))
            .w_full()
            .h_full()
            .flex_col()
            .material(match self.material {
                PanelMaterial::Solid => Material::Solid,
                PanelMaterial::Frost => Material::Frost,
            })
            .child(header)
            .child(rule)
            .child(body);
        let el = match self.radius {
            Some(r) => el.rounded(r),
            None => el,
        };
        sem.apply(el)
    }
}

/// A gap's grip: its length along the gap and its thickness.
const GRIP: (f32, f32) = (28.0, 3.0);

/// How strongly a hovered gap fills (the primary text colour's alpha).
const GRIP_FILL: f32 = 0.06;

/// Builds a dock slot's content.
pub type SlotFn = Rc<dyn Fn(&App) -> Element>;

fn index(edge: DockEdge) -> usize {
    match edge {
        DockEdge::Left => 0,
        DockEdge::Right => 1,
        DockEdge::Top => 2,
        DockEdge::Bottom => 3,
    }
}

fn edge_name(edge: DockEdge) -> &'static str {
    match edge {
        DockEdge::Left => "left",
        DockEdge::Right => "right",
        DockEdge::Top => "top",
        DockEdge::Bottom => "bottom",
    }
}

/// Panels around a center (UI spec §9 Panel/Dock/Splitter).
///
/// - Layout: left and right panels span the full height, top and bottom
///   the space between them (as `livspeil_ui_layout::Dock`).
/// - Splitters sit on each visible panel's inner edge (a 1 px hairline
///   with a `hit_slop` grab area on both sides), show the ew/ns-resize
///   cursor, follow the pointer while dragged (sizes clamped to the
///   panel's minimum and to what leaves the center its minimum) and reset
///   to the initial size on a double press.
/// - [`DockView::set_collapsed`] / [`DockView::toggle`] collapse a side to
///   zero width with the Large spring (instant under Reduce Motion); the
///   panel keeps its full size inside and slides out of view.
pub struct DockView {
    dock: Dock,
    initial: [f32; 4],
    collapsed: [bool; 4],
    shown: [Animated<f32>; 4],
    center: SlotFn,
    slots: [Option<SlotFn>; 4],
    drag: Option<SplitterDrag>,
    pressed: Option<DockEdge>,
    last_press: Option<(DockEdge, Duration)>,
    name: Option<SharedString>,
    /// Panels drawn as cards of this radius ([`DockView::cards`]).
    cards: Option<f32>,
    /// The center drawn as a card too ([`DockView::center_card`]).
    center_card: bool,
    /// Around the cards ([`DockView::margin`]).
    margin: f32,
    /// How present the panels are ([`DockView::set_present`]).
    presence: Animated<f32>,
}

impl fmt::Debug for DockView {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DockView")
            .field("dock", &self.dock)
            .field("collapsed", &self.collapsed)
            .finish_non_exhaustive()
    }
}

impl DockView {
    /// A dock with only a center.
    #[must_use]
    pub fn new(center: impl Fn(&App) -> Element + 'static) -> Self {
        DockView {
            dock: Dock {
                hit_slop: 4.0,
                ..Dock::default()
            },
            initial: [0.0; 4],
            collapsed: [false; 4],
            shown: [Animated::new(0.0); 4],
            center: Rc::new(center),
            slots: [None, None, None, None],
            drag: None,
            pressed: None,
            last_press: None,
            name: None,
            cards: None,
            center_card: false,
            margin: 0.0,
            presence: Animated::new(1.0),
        }
    }

    /// Space between the cards and the dock's edges, closing with the
    /// panels (see [`DockView::set_present`]).
    #[must_use]
    pub fn margin(mut self, margin: f32) -> Self {
        self.margin = margin.max(0.0);
        self
    }

    /// Start with the panels away (presence 0), to come in with
    /// [`DockView::set_present`].
    #[must_use]
    pub fn absent(mut self) -> Self {
        self.presence = Animated::new(0.0);
        self
    }

    /// Draw the center as a card too (with [`DockView::cards`]' radius,
    /// squaring off as the panels leave), for a stage among the panels.
    #[must_use]
    pub fn center_card(mut self) -> Self {
        self.center_card = true;
        self
    }

    /// Stand panels and the center `gap` apart; each panel's splitter is
    /// the gap beside it, a short grip shown while hovered or dragged.
    #[must_use]
    pub fn gap(mut self, gap: f32) -> Self {
        self.dock.gap = gap.max(0.0);
        self
    }

    /// Draw each panel as a card: rounded by `radius`, on the
    /// [`Material::Pane`] surface. With a [`DockView::gap`], the cards
    /// stand on whatever is behind the dock.
    #[must_use]
    pub fn cards(mut self, radius: f32) -> Self {
        self.cards = Some(radius.max(0.0));
        self
    }

    /// The panel at `edge` keeps its size: no splitter, no drag. Call
    /// after [`DockView::panel`] for that edge.
    #[must_use]
    pub fn fixed(mut self, edge: DockEdge) -> Self {
        if let Some(side) = self.dock.side_mut(edge) {
            side.resizable = false;
        }
        self
    }

    /// Add a panel at `edge` with an initial `size` and a minimum.
    #[must_use]
    pub fn panel(
        mut self,
        edge: DockEdge,
        size: f32,
        min: f32,
        content: impl Fn(&App) -> Element + 'static,
    ) -> Self {
        let side = DockSide::new(size, min);
        match edge {
            DockEdge::Left => self.dock.left = Some(side),
            DockEdge::Right => self.dock.right = Some(side),
            DockEdge::Top => self.dock.top = Some(side),
            DockEdge::Bottom => self.dock.bottom = Some(side),
        }
        let i = index(edge);
        self.initial[i] = size;
        self.shown[i] = Animated::new(size);
        self.slots[i] = Some(Rc::new(content));
        self
    }

    /// Minimum size of the center.
    #[must_use]
    pub fn center_min(mut self, w: f32, h: f32) -> Self {
        self.dock.center_min = livspeil_ui_layout::Size::new(w, h);
        self
    }

    /// Element name (default `dock`).
    #[must_use]
    pub fn name(mut self, n: impl Into<SharedString>) -> Self {
        self.name = Some(n.into());
        self
    }

    /// The dock state (sizes, minimums).
    #[must_use]
    pub fn dock(&self) -> &Dock {
        &self.dock
    }

    /// The stored size of a side.
    #[must_use]
    pub fn size(&self, edge: DockEdge) -> Option<f32> {
        self.dock.side(edge).map(|s| s.size)
    }

    /// The size currently shown (animating while collapsing).
    #[must_use]
    pub fn shown_size(&self, edge: DockEdge) -> f32 {
        self.extent(edge)
    }

    /// The panel at `edge` as drawn: its own size (animating while it
    /// collapses) times the dock's presence.
    fn extent(&self, edge: DockEdge) -> f32 {
        self.shown[index(edge)].value() * self.presence.value()
    }

    /// How present the panels are, 0 to 1 (see [`DockView::set_present`]).
    #[must_use]
    pub fn presence(&self) -> f32 {
        self.presence.value()
    }

    /// The layout model as drawn now: each side's shown size, the gaps
    /// and margins as they are, so a host can place what it draws over the
    /// dock (`layout` of the dock's bounds inset by [`Self::shown_margin`])
    /// exactly where the panels are.
    #[must_use]
    pub fn shown_dock(&self) -> Dock {
        let mut dock = self.dock.clone();
        dock.gap = self.dock.gap * self.presence.value();
        for edge in DockEdge::ALL {
            let extent = self.extent(edge);
            if let Some(side) = dock.side_mut(edge) {
                side.size = extent;
                side.visible = extent > 0.01;
                side.min = 0.0;
            }
        }
        dock
    }

    /// The margin around the cards now ([`Self::margin`] times the
    /// presence).
    #[must_use]
    pub fn shown_margin(&self) -> f32 {
        self.margin * self.presence.value()
    }

    /// Show or hide every panel together: each closes toward its own edge
    /// (its content sliding out), the gaps, the margin and the center's
    /// corners close with them and the center grows to the whole dock, all
    /// on one spring (the large one, without overshoot: a key or a button
    /// starts it; instant under Reduce Motion). Read [`Self::presence`]
    /// to move other things in step. A change mid-way retargets from where
    /// it is.
    pub fn set_present(view: View<DockView>, app: &mut App, present: bool) {
        let spec = match app.motion().resolve(
            Some(PANEL_SCOPE),
            MotionClass::Large,
            PropertyKind::Movement,
        ) {
            MotionSpec::Spring(spring) => MotionSpec::Spring(spring.without_overshoot()),
            MotionSpec::Instant => MotionSpec::Instant,
        };
        let target = if present { 1.0 } else { 0.0 };
        let moving = view.update(app, |d, cx| {
            let moving = d.presence.animate_to(target, spec);
            cx.notify();
            moving
        });
        if moving {
            // Stepped at the frame's start, so everything drawn in a frame
            // reads the same presence.
            app.animate(view.id(), "presence", move |app, dt| {
                view.update(app, |d, cx| {
                    let moving = d.presence.step(dt);
                    cx.notify();
                    moving
                })
            });
        }
    }

    /// Whether a side is collapsed.
    #[must_use]
    pub fn is_collapsed(&self, edge: DockEdge) -> bool {
        self.collapsed[index(edge)]
    }

    /// Collapse or expand a side (animated).
    pub fn set_collapsed(view: View<DockView>, app: &mut App, edge: DockEdge, collapsed: bool) {
        view.update(app, |d, cx| {
            let i = index(edge);
            if d.collapsed[i] != collapsed {
                d.collapsed[i] = collapsed;
                if let Some(s) = d.dock.side_mut(edge) {
                    s.visible = !collapsed;
                }
                cx.notify();
            }
        });
    }

    /// Toggle a side.
    pub fn toggle(view: View<DockView>, app: &mut App, edge: DockEdge) {
        let now = view.read(app).is_collapsed(edge);
        DockView::set_collapsed(view, app, edge, !now);
    }

    fn splitter(&self, view: View<DockView>, edge: DockEdge, theme: &Theme) -> Element {
        let at = self.extent(edge);
        let slop = self.dock.hit_slop;
        let t = self.dock.splitter;
        let size = self.dock.side(edge).map_or(0.0, |s| s.size);
        let min = self.dock.side(edge).map_or(0.0, |s| s.min);
        let line_color = style::hairline(theme);
        let active = self.drag.is_some_and(|d| d.edge == edge);
        let horizontal = edge.is_horizontal();
        let gap = self.dock.gap;
        // Top and bottom run between the left and right panels and their
        // gaps.
        // Everything sits inside the margin.
        let m = self.shown_margin();
        let (inset_l, inset_r) = (
            m + self.extent(DockEdge::Left) + self.gap_shown(DockEdge::Left),
            m + self.extent(DockEdge::Right) + self.gap_shown(DockEdge::Right),
        );
        // From the dock's outer edge: the hit area and its thickness. With
        // a gap it is the gap (and the slop); without, a line on the
        // panel's inner edge.
        let (start, thickness) = if gap > 0.0 {
            (m + at - slop, self.gap_shown(edge) + 2.0 * slop)
        } else {
            (m + at - t - slop, t + 2.0 * slop)
        };
        let line = if gap > 0.0 {
            Self::grip(horizontal, slop, self.gap_shown(edge), active, theme)
        } else {
            Self::line(horizontal, slop, t, active, line_color, theme)
        };
        let el = div()
            .key(format!("splitter-{}", edge_name(edge)))
            .name(format!("splitter:{}", edge_name(edge)))
            .style(move |s| {
                s.position = Position::Absolute;
                let len = LengthPercentageAuto::length;
                let thick = Dimension::length(thickness);
                match edge {
                    DockEdge::Left => {
                        s.inset.left = len(start);
                        s.inset.top = len(m);
                        s.inset.bottom = len(m);
                        s.size.width = thick;
                    }
                    DockEdge::Right => {
                        s.inset.right = len(start);
                        s.inset.top = len(m);
                        s.inset.bottom = len(m);
                        s.size.width = thick;
                    }
                    DockEdge::Top => {
                        s.inset.top = len(start);
                        s.inset.left = len(inset_l);
                        s.inset.right = len(inset_r);
                        s.size.height = thick;
                    }
                    DockEdge::Bottom => {
                        s.inset.bottom = len(start);
                        s.inset.left = len(inset_l);
                        s.inset.right = len(inset_r);
                        s.size.height = thick;
                    }
                }
            })
            .child(line);
        let el = el
            .cursor(if horizontal {
                CursorShape::ResizeEw
            } else {
                CursorShape::ResizeNs
            })
            .on_pointer_down(move |ev, cx| {
                if !matches!(
                    ev.kind,
                    PointerKind::Down(livspeil_ui_core::MouseButton::Left)
                ) {
                    return;
                }
                let time = ev.time;
                view.update(cx, |d, vcx| {
                    let double = d.last_press.is_some_and(|(e, t)| {
                        e == edge && time.saturating_sub(t) <= DOUBLE_PRESS_TIME
                    });
                    if double {
                        let reset = d.initial[index(edge)];
                        if let Some(s) = d.dock.side_mut(edge) {
                            s.size = reset;
                        }
                        d.last_press = None;
                        d.pressed = None;
                    } else {
                        d.last_press = Some((edge, time));
                        d.pressed = Some(edge);
                    }
                    vcx.notify();
                });
            });
        let sem = Semantics::new(Role::Splitter)
            .label(format!("{} panel size", edge_name(edge)))
            .numeric(
                f64::from(size),
                f64::from(min),
                f64::from(size.max(min)),
                1.0,
            );
        sem.apply(el)
    }

    /// The gap shown beside `edge`'s panel: the dock's gap, narrowing with
    /// the panel as it collapses (so nothing jumps when it is gone).
    fn gap_shown(&self, edge: DockEdge) -> f32 {
        if self.dock.side(edge).is_none() {
            return 0.0;
        }
        (self.dock.gap * self.presence.value()).min(self.extent(edge))
    }

    /// A splitter's line on a panel's inner edge (no gap).
    fn line(
        horizontal: bool,
        slop: f32,
        t: f32,
        active: bool,
        color: livspeil_ui_theme::Color,
        theme: &Theme,
    ) -> Element {
        div()
            .key("line")
            .bg(if active { theme.accent() } else { color })
            .hit_test(false)
            .style(move |s| {
                s.position = Position::Absolute;
                if horizontal {
                    s.inset.left = LengthPercentageAuto::length(slop);
                    s.inset.top = LengthPercentageAuto::length(0.0);
                    s.size.width = Dimension::length(t);
                    s.size.height = Dimension::percent(1.0);
                } else {
                    s.inset.top = LengthPercentageAuto::length(slop);
                    s.inset.left = LengthPercentageAuto::length(0.0);
                    s.size.height = Dimension::length(t);
                    s.size.width = Dimension::percent(1.0);
                }
            })
    }

    /// A gap as a grip: it fills faintly while hovered (it is the hover
    /// target, so its parent's slop does not light the cards' edges), and
    /// shows a short rounded bar across its middle while dragged.
    fn grip(horizontal: bool, slop: f32, gap: f32, active: bool, theme: &Theme) -> Element {
        let c = theme.colors();
        let (w, h) = if horizontal {
            (GRIP.1, GRIP.0)
        } else {
            (GRIP.0, GRIP.1)
        };
        let fill = c.text_primary.with_alpha(GRIP_FILL);
        let mut strip = div()
            .key("line")
            .rounded(gap / 2.0)
            .bg(if active { fill } else { fill.with_alpha(0.0) })
            .hover(move |r| r.bg(fill))
            .items_center()
            .justify_center()
            .style(move |s| {
                s.position = Position::Absolute;
                let len = LengthPercentageAuto::length;
                if horizontal {
                    s.inset.left = len(slop);
                    s.size.width = Dimension::length(gap);
                    s.inset.top = len(0.0);
                    s.size.height = Dimension::percent(1.0);
                } else {
                    s.inset.top = len(slop);
                    s.size.height = Dimension::length(gap);
                    s.inset.left = len(0.0);
                    s.size.width = Dimension::percent(1.0);
                }
            });
        if active {
            strip = strip.child(
                div()
                    .key("grip")
                    .size(w, h)
                    .rounded(GRIP.1 / 2.0)
                    .bg(c.text_secondary)
                    .hit_test(false),
            );
        }
        strip
    }
}

impl Render for DockView {
    fn render(&mut self, cx: &mut ViewContext<'_, Self>) -> Element {
        let view = cx.view();
        let theme = cx.theme().clone();
        let spec = cx.motion().resolve(
            Some(PANEL_SCOPE),
            MotionClass::Large,
            PropertyKind::Movement,
        );
        let dt = cx.frame_delta();
        let mut moving = false;
        for edge in DockEdge::ALL {
            let i = index(edge);
            let Some(side) = self.dock.side(edge) else {
                continue;
            };
            let target = if self.collapsed[i] { 0.0 } else { side.size };
            let a = &mut self.shown[i];
            if a.target() != target {
                if self.drag.is_some_and(|d| d.edge == edge) {
                    a.set(target);
                } else {
                    a.animate_to(target, spec);
                }
            } else if a.is_animating() {
                a.step(dt);
            }
            moving |= a.is_animating();
        }
        if moving {
            cx.notify();
        }

        let slot = |d: &DockView, edge: DockEdge, app: &App| -> Option<Element> {
            let i = index(edge);
            let f = d.slots[i].as_ref()?;
            let side = d.dock.side(edge)?;
            let shown = d.extent(edge);
            if shown <= 0.01 && (d.collapsed[i] || d.presence.value() <= 0.001) {
                return None;
            }
            let full = side.size.max(shown);
            let inner = f(app);
            let horizontal = edge.is_horizontal();
            // The content keeps its full size and slides out at the
            // panel's outer edge while collapsing.
            let inner = div()
                .key("inner")
                .flex_col()
                .style(move |s| {
                    s.position = Position::Absolute;
                    s.flex_shrink = 0.0;
                    let len = LengthPercentageAuto::length;
                    match edge {
                        DockEdge::Left => s.inset.right = len(0.0),
                        DockEdge::Right => s.inset.left = len(0.0),
                        DockEdge::Top => s.inset.bottom = len(0.0),
                        DockEdge::Bottom => s.inset.top = len(0.0),
                    }
                    if horizontal {
                        s.size.width = Dimension::length(full);
                        s.size.height = Dimension::percent(1.0);
                    } else {
                        s.size.height = Dimension::length(full);
                        s.size.width = Dimension::percent(1.0);
                    }
                })
                .child(inner);
            let gap = d.gap_shown(edge);
            let wrap = div()
                .key(format!("panel-{}", edge_name(edge)))
                .clip()
                .style(move |s| {
                    s.flex_shrink = 0.0;
                    // The gap on the center's side.
                    let m = LengthPercentageAuto::length(gap);
                    match edge {
                        DockEdge::Left => s.margin.right = m,
                        DockEdge::Right => s.margin.left = m,
                        DockEdge::Top => s.margin.bottom = m,
                        DockEdge::Bottom => s.margin.top = m,
                    }
                    if horizontal {
                        s.size.width = Dimension::length(shown);
                        s.size.height = Dimension::percent(1.0);
                    } else {
                        s.size.height = Dimension::length(shown);
                        s.size.width = Dimension::percent(1.0);
                    }
                })
                .child(inner);
            let wrap = match d.cards {
                Some(radius) => wrap.rounded(radius).material(Material::Pane),
                None => wrap,
            };
            Some(wrap)
        };

        let center_min = self.dock.center_min;
        let center = div()
            .key("center")
            .grow()
            .clip()
            .flex_col()
            .style(move |s| {
                s.min_size.height = LengthPercentageAuto::length(center_min.height);
                s.min_size.width = LengthPercentageAuto::length(0.0);
            })
            .child((self.center)(cx));
        let center = match self.cards.filter(|_| self.center_card) {
            Some(radius) => center
                .rounded(radius * self.presence.value())
                .material(Material::Pane),
            None => center,
        };
        let mut middle = div()
            .key("middle")
            .grow()
            .flex_col()
            .style(move |s| s.min_size.width = LengthPercentageAuto::length(center_min.width));
        if let Some(t) = slot(self, DockEdge::Top, cx) {
            middle = middle.child(t);
        }
        middle = middle.child(center);
        if let Some(b) = slot(self, DockEdge::Bottom, cx) {
            middle = middle.child(b);
        }
        let mut root = div()
            .name(self.name.clone().unwrap_or_else(|| "dock".into()))
            .w_full()
            .h_full()
            .flex_row()
            .p(self.shown_margin());
        if let Some(l) = slot(self, DockEdge::Left, cx) {
            root = root.child(l);
        }
        root = root.child(middle);
        if let Some(r) = slot(self, DockEdge::Right, cx) {
            root = root.child(r);
        }
        for edge in DockEdge::ALL {
            if self
                .dock
                .side(edge)
                .is_some_and(|s| s.visible && s.resizable)
                && !self.collapsed[index(edge)]
                // Not while the panels come or go.
                && self.presence.value() >= 1.0
            {
                root = root.child(self.splitter(view, edge, &theme));
            }
        }
        root.on_drag(move |ev, cx| {
            let bounds = cx.bounds();
            view.update(cx, |d, vcx| {
                match ev.phase {
                    DragPhase::Start => {
                        d.drag = d.pressed.and_then(|e| d.dock.begin_drag(e));
                        // A drag is not the first press of a double press.
                        d.last_press = None;
                    }
                    DragPhase::Move | DragPhase::End | DragPhase::Cancel => {}
                }
                if let Some(drag) = d.drag {
                    // A cancelled drag goes back to where it started.
                    let total = if ev.phase == DragPhase::Cancel {
                        Vec2::ZERO
                    } else {
                        ev.total()
                    };
                    let travel = if drag.edge.is_horizontal() {
                        total.x
                    } else {
                        total.y
                    };
                    d.dock.drag(drag, travel, bounds.size());
                    vcx.notify();
                }
                if matches!(ev.phase, DragPhase::End | DragPhase::Cancel) {
                    d.drag = None;
                    d.pressed = None;
                    vcx.notify();
                }
            });
        })
        .on_pointer_up(move |_, cx| {
            view.update(cx, |d, _| d.pressed = None);
        })
    }
}
