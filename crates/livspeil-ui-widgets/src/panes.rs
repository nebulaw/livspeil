// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: MPL-2.0

//! [`PaneView`]: a window divided into titled panes, with splitters between
//! them and one pane at a time able to take the whole area.

use std::fmt;
use std::rc::Rc;
use std::time::Duration;

use livspeil_ui_core::{
    App, CursorShape, DOUBLE_PRESS_TIME, DragPhase, Element, EventCx, MouseButton, PointerKind,
    Render, SharedString, ValueRequest, View, ViewContext, actions as core, div,
};
use livspeil_ui_layout::style::{Dimension, LengthPercentageAuto, Position};
use livspeil_ui_layout::{Size, SplitAxis, SplitBranch, SplitId, SplitNode, SplitTree};
use livspeil_ui_theme::Theme;

use crate::dock::SlotFn;
use crate::keymap::actions;
use crate::semantics::{Role, SemanticAction, Semantics};
use crate::{Button, Env, Panel, style};

/// Width of the line between panes.
const GAP: f32 = 1.0;
/// How far to each side of the line a splitter can be grabbed.
const SLOP: f32 = 4.0;
/// What one arrow key press moves a splitter by.
const KEY_STEP: f32 = 0.02;
/// Flex factors below 1 in total would leave space over.
const GROW: f32 = 1000.0;

type ActionsFn = Rc<dyn Fn(&App) -> Vec<Element>>;

/// One titled pane of a [`PaneView`].
#[derive(Clone)]
pub struct Pane {
    id: SharedString,
    title: SharedString,
    content: SlotFn,
    actions: Option<ActionsFn>,
    focus: Option<SharedString>,
}

impl fmt::Debug for Pane {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Pane")
            .field("id", &self.id)
            .field("title", &self.title)
            .finish_non_exhaustive()
    }
}

impl Pane {
    /// A pane. `id` is unique in the window; its element is `pane:<id>`.
    #[must_use]
    pub fn new(
        id: impl Into<SharedString>,
        title: impl Into<SharedString>,
        content: impl Fn(&App) -> Element + 'static,
    ) -> Self {
        Pane {
            id: id.into(),
            title: title.into(),
            content: Rc::new(content),
            actions: None,
            focus: None,
        }
    }

    /// The pane's own buttons, in its header.
    #[must_use]
    pub fn actions(mut self, f: impl Fn(&App) -> Vec<Element> + 'static) -> Self {
        self.actions = Some(Rc::new(f));
        self
    }

    /// The element that takes the keyboard when the pane is maximized
    /// (default: the pane itself).
    #[must_use]
    pub fn focus_target(mut self, name: impl Into<SharedString>) -> Self {
        self.focus = Some(name.into());
        self
    }

    /// Its id.
    #[must_use]
    pub fn id(&self) -> &str {
        &self.id
    }

    fn element_name(&self) -> String {
        format!("pane:{}", self.id)
    }

    fn content_name(&self) -> String {
        format!("content:{}", self.id)
    }
}

/// Whether the keyboard is somewhere inside the element `name`.
fn focus_within(app: &App, name: &str) -> bool {
    let focused = app.focused().and_then(|f| app.visual_bounds(f));
    let area = app.find(name).and_then(|e| app.visual_bounds(e));
    focused.zip(area).is_some_and(|(f, a)| {
        // What is around it is not inside.
        f.x >= a.x && f.y >= a.y && f.right() <= a.right() && f.bottom() <= a.bottom()
    })
}

#[derive(Clone, Copy)]
struct Drag {
    split: SplitId,
    share: f32,
    extent: f32,
}

/// Panes laid out by a [`SplitTree`].
///
/// - The splitter between two parts follows the pointer, held to the
///   panes' minimum sizes; a double press restores it. Focused, arrow keys
///   move it and Enter restores it.
/// - A pane can be maximized (its header button, or `panes.maximize`, by
///   default Ctrl+B, on the pane under the pointer). The others are not
///   drawn meanwhile; its elements keep their identity.
/// - Proportions are kept when the view is resized.
pub struct PaneView {
    env: Env,
    tree: SplitTree<Pane>,
    maximized: Option<SharedString>,
    drag: Option<Drag>,
    last_press: Option<(SplitId, Duration)>,
}

impl fmt::Debug for PaneView {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PaneView")
            .field("tree", &self.tree)
            .field("maximized", &self.maximized)
            .finish_non_exhaustive()
    }
}

/// The name of the element a split's two parts share.
fn split_name(view: View<PaneView>, id: SplitId) -> String {
    format!("{}/{}", style::entity_name("panes", view.id()), id.0)
}

/// The length of a split's area along its axis, as last laid out.
fn extent(view: View<PaneView>, app: &App, id: SplitId, axis: SplitAxis) -> Option<f32> {
    let bounds = app.bounds(app.find(&split_name(view, id))?)?;
    Some(axis.of(Size::new(bounds.width, bounds.height)))
}

/// Move a splitter to the share `to` makes of what it shows now.
fn resize(
    view: View<PaneView>,
    app: &mut App,
    id: SplitId,
    axis: SplitAxis,
    to: impl FnOnce(f32) -> f32,
) {
    let Some(extent) = extent(view, app, id, axis) else {
        return;
    };
    view.update(app, |p, cx| {
        if let Some(now) = p.tree.effective_share(id, extent, GAP) {
            p.tree.set_share(id, to(now), extent, GAP);
            cx.notify();
        }
    });
}

fn restore(view: View<PaneView>, app: &mut App, id: SplitId) {
    view.update(app, |p, cx| {
        p.tree.reset(id);
        cx.notify();
    });
}

fn titles(node: &SplitNode<Pane>) -> String {
    match node {
        SplitNode::Leaf { value, .. } => value.title.to_string(),
        SplitNode::Split(s) => format!("{}, {}", titles(&s.first), titles(&s.second)),
    }
}

/// One part of a split.
fn part(key: &'static str, axis: SplitAxis, share: f32, min: Size) -> Element {
    div().key(key).flex_col().style(move |s| {
        s.flex_grow = share * GROW;
        s.flex_shrink = 1.0;
        s.flex_basis = Dimension::length(0.0);
        let (w, h) = match axis {
            SplitAxis::Row => (min.width, 0.0),
            SplitAxis::Column => (0.0, min.height),
        };
        s.min_size.width = LengthPercentageAuto::length(w);
        s.min_size.height = LengthPercentageAuto::length(h);
    })
}

/// Let `el` take the space its column parent gives it, however small.
fn filling(el: Element) -> Element {
    el.grow().style(|s| {
        s.min_size.width = LengthPercentageAuto::length(0.0);
        s.min_size.height = LengthPercentageAuto::length(0.0);
    })
}

impl PaneView {
    /// The panes of `tree`.
    #[must_use]
    pub fn new(env: &Env, tree: SplitTree<Pane>) -> Self {
        PaneView {
            env: env.clone(),
            tree,
            maximized: None,
            drag: None,
            last_press: None,
        }
    }

    /// The tree and its shares.
    #[must_use]
    pub fn tree(&self) -> &SplitTree<Pane> {
        &self.tree
    }

    /// The pane that has the whole area, if one does.
    #[must_use]
    pub fn maximized(&self) -> Option<&str> {
        self.maximized.as_deref()
    }

    fn pane(&self, id: &str) -> Option<&Pane> {
        self.tree.panes().into_iter().find(|p| p.id() == id)
    }

    /// Give the pane `id` the whole area, or with `None` show them all.
    /// The keyboard follows if it was in a pane that is no longer shown.
    pub fn set_maximized(view: View<PaneView>, app: &mut App, id: Option<&str>) {
        let panes = view.read(app);
        let target = id.and_then(|id| panes.pane(id)).cloned();
        let env = panes.env.clone();
        if let Some(pane) = &target
            && !focus_within(app, &pane.content_name())
        {
            let name = pane
                .focus
                .as_deref()
                .map_or_else(|| pane.element_name(), str::to_owned);
            if let Some(el) = app.find(&name) {
                env.focus(app, el);
            }
        }
        view.update(app, |p, cx| {
            let id = target.map(|t| t.id);
            if p.maximized != id {
                p.maximized = id;
                p.drag = None;
                cx.notify();
            }
        });
    }

    /// The pane around `point`.
    fn pane_at(
        view: View<PaneView>,
        app: &App,
        point: livspeil_ui_layout::Point,
    ) -> Option<String> {
        view.read(app).tree.panes().into_iter().find_map(|p| {
            let bounds = app.bounds(app.find(&p.element_name())?)?;
            bounds.contains(point).then(|| p.id.to_string())
        })
    }

    fn focused_pane(view: View<PaneView>, app: &App) -> Option<String> {
        let bounds = app.visual_bounds(app.focused()?)?;
        PaneView::pane_at(view, app, bounds.center())
    }

    /// Maximize the pane under the pointer (or else the one with the
    /// keyboard), or restore all panes if one is maximized.
    pub fn toggle_maximize(view: View<PaneView>, app: &mut App) {
        if view.read(app).maximized.is_some() {
            PaneView::set_maximized(view, app, None);
            return;
        }
        let under = app
            .pointer_position()
            .and_then(|p| PaneView::pane_at(view, app, p))
            .or_else(|| PaneView::focused_pane(view, app));
        if let Some(id) = under {
            PaneView::set_maximized(view, app, Some(&id));
        }
    }

    fn leaf(&self, view: View<PaneView>, app: &App, theme: &Theme, pane: &Pane) -> Element {
        let maximized = self.maximized.is_some();
        let label = if maximized { "Restore" } else { "Maximize" };
        let id = pane.id.clone();
        let button = Button::new(label)
            .ghost()
            .on_click(move |_, cx| {
                PaneView::set_maximized(view, cx, (!maximized).then_some(&*id));
            })
            .render(theme)
            .key("maximize")
            .name(format!("maximize:{}", pane.id));
        let button = Semantics::new(Role::Button)
            .label(format!("{label} {}", pane.title))
            .interactive(false, &[SemanticAction::Click, SemanticAction::Focus])
            .apply(button);
        let mut panel = Panel::new(pane.title.clone());
        for action in pane.actions.iter().flat_map(|f| f(app)) {
            panel = panel.action(action);
        }
        let content = div()
            .key("content")
            .name(pane.content_name())
            .flex_col()
            .child((pane.content)(app));
        let panel = panel.action(button).child(filling(content)).render(theme);
        filling(
            div()
                .key("pane")
                .name(pane.element_name())
                .flex_col()
                .clip()
                // Takes the keyboard when pressed; not a Tab stop.
                .tab_index(-1)
                .child(panel),
        )
    }

    fn splitter(&self, view: View<PaneView>, theme: &Theme, split: &SplitBranch<Pane>) -> Element {
        let (id, axis, share) = (split.id, split.axis, split.share);
        let row = axis == SplitAxis::Row;
        let dragging = self.drag.is_some_and(|d| d.split == id);
        let line = div()
            .key("line")
            .bg(if dragging {
                theme.accent()
            } else {
                style::hairline(theme)
            })
            .hit_test(false)
            .style(move |s| {
                s.position = Position::Absolute;
                let slop = LengthPercentageAuto::length(SLOP);
                let zero = LengthPercentageAuto::length(0.0);
                if row {
                    (s.inset.left, s.inset.top, s.inset.bottom) = (slop, zero, zero);
                    s.size.width = Dimension::length(GAP);
                } else {
                    (s.inset.top, s.inset.left, s.inset.right) = (slop, zero, zero);
                    s.size.height = Dimension::length(GAP);
                }
            });
        let el = div()
            .key("splitter")
            .name(format!("splitter:{}", id.0))
            .style(move |s| {
                s.position = Position::Absolute;
                let before = LengthPercentageAuto::length(-(GAP + SLOP));
                let zero = LengthPercentageAuto::length(0.0);
                let thick = Dimension::length(GAP + 2.0 * SLOP);
                if row {
                    (s.inset.left, s.inset.top, s.inset.bottom) = (before, zero, zero);
                    s.size.width = thick;
                } else {
                    (s.inset.top, s.inset.left, s.inset.right) = (before, zero, zero);
                    s.size.height = thick;
                }
            })
            .child(line)
            .cursor(if row {
                CursorShape::ResizeEw
            } else {
                CursorShape::ResizeNs
            })
            .key_context("Splitter")
            .focusable()
            .on_pointer_down(move |ev, cx| {
                if !matches!(ev.kind, PointerKind::Down(MouseButton::Left)) {
                    return;
                }
                let time = ev.time;
                view.update(cx, |p, vcx| {
                    let double = p.last_press.is_some_and(|(s, t)| {
                        s == id && time.saturating_sub(t) <= DOUBLE_PRESS_TIME
                    });
                    if double {
                        p.tree.reset(id);
                        p.last_press = None;
                        vcx.notify();
                    } else {
                        p.last_press = Some((id, time));
                    }
                });
            })
            .on_drag(move |ev, cx| drag(view, cx, id, axis, ev.phase, ev.total()))
            .on_action(core::INCREMENT, move |cx| {
                resize(view, cx, id, axis, |s| s + KEY_STEP);
            })
            .on_action(core::DECREMENT, move |cx| {
                resize(view, cx, id, axis, |s| s - KEY_STEP);
            })
            .on_action(core::ACTIVATE, move |cx| restore(view, cx, id));
        let semantics = Semantics::new(Role::Splitter)
            .label(format!("Size of {}", titles(&split.first)))
            .numeric(
                f64::from(share) * 100.0,
                0.0,
                100.0,
                f64::from(KEY_STEP) * 100.0,
            )
            .interactive(
                false,
                &[
                    SemanticAction::Increment,
                    SemanticAction::Decrement,
                    SemanticAction::SetValue,
                    SemanticAction::Focus,
                ],
            );
        semantics.apply(el).on_set_value(move |request, cx| {
            if let ValueRequest::Number(percent) = request {
                #[allow(clippy::cast_possible_truncation)]
                let share = (*percent / 100.0) as f32;
                resize(view, cx, id, axis, |_| share);
            }
        })
    }

    fn node(
        &self,
        view: View<PaneView>,
        app: &App,
        theme: &Theme,
        node: &SplitNode<Pane>,
    ) -> Element {
        let split = match node {
            SplitNode::Leaf { value, .. } => return self.leaf(view, app, theme, value),
            SplitNode::Split(split) => split,
        };
        let el = div().key("split").name(split_name(view, split.id));
        let el = filling(match split.axis {
            SplitAxis::Row => el.flex_row(),
            SplitAxis::Column => el.flex_col(),
        });
        let (first_min, second_min) = (split.first.min_size(GAP), split.second.min_size(GAP));
        // With a pane maximized, only the way down to it is built, under
        // the same keys, so its elements stay the ones they were.
        if let Some(id) = &self.maximized {
            let in_first = split.first.contains(&|p| p.id == *id);
            let (key, child) = if in_first {
                ("first", &split.first)
            } else {
                ("second", &split.second)
            };
            let whole = part(key, split.axis, 1.0, Size::new(0.0, 0.0));
            return el.child(whole.child(self.node(view, app, theme, child)));
        }
        el.gap(GAP)
            .child(
                part("first", split.axis, split.share, first_min).child(self.node(
                    view,
                    app,
                    theme,
                    &split.first,
                )),
            )
            .child(
                part("second", split.axis, 1.0 - split.share, second_min)
                    .child(self.node(view, app, theme, &split.second))
                    // Last, so it is above both panes where it overlaps.
                    .child(self.splitter(view, theme, split)),
            )
    }
}

fn drag(
    view: View<PaneView>,
    cx: &mut EventCx<'_>,
    id: SplitId,
    axis: SplitAxis,
    phase: DragPhase,
    total: livspeil_ui_layout::Vec2,
) {
    if !view.is_alive(cx) {
        return;
    }
    if phase == DragPhase::Start {
        let Some(extent) = extent(view, cx, id, axis) else {
            return;
        };
        view.update(cx, |p, vcx| {
            // From what is shown, which minimums may hold off the stored
            // share, so the splitter follows the pointer at once.
            p.drag = p.tree.effective_share(id, extent, GAP).map(|share| Drag {
                split: id,
                share,
                extent,
            });
            // A drag is not the first press of a double press.
            p.last_press = None;
            vcx.notify();
        });
    }
    view.update(cx, |p, vcx| {
        let Some(d) = p.drag.filter(|d| d.split == id) else {
            return;
        };
        let travel = match (phase, axis) {
            // A cancelled drag puts the splitter back.
            (DragPhase::Cancel, _) => 0.0,
            (_, SplitAxis::Row) => total.x,
            (_, SplitAxis::Column) => total.y,
        };
        let free = d.extent - GAP;
        if free > 0.0 {
            p.tree.set_share(id, d.share + travel / free, d.extent, GAP);
        }
        if matches!(phase, DragPhase::End | DragPhase::Cancel) {
            p.drag = None;
        }
        vcx.notify();
    });
}

impl Render for PaneView {
    fn render(&mut self, cx: &mut ViewContext<'_, Self>) -> Element {
        let view = cx.view();
        let theme = cx.theme().clone();
        div()
            .name("panes")
            .w_full()
            .h_full()
            .flex_col()
            .on_action(actions::MAXIMIZE_PANE, move |cx| {
                PaneView::toggle_maximize(view, cx);
            })
            .child(self.node(view, cx, &theme, self.tree.root()))
    }
}
