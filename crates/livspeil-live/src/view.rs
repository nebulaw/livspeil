// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The desktop as a view: the black backdrop, the workspace dots, and the
//! stage with every window of the shown workspace, back to front. While the
//! shown workspace changes, the stage also holds the one sliding out; while
//! a window closes, a still copy of it shrinks and fades on top.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use livspeil_desk::{Launch, Layout, Rect, Surface, SurfaceId, WorkspaceId};
use livspeil_ui_core::{App, Element, Model, Render, View, ViewContext, div, text};
use livspeil_ui_layout::Transform2D;
use livspeil_ui_theme::Color;
use livspeil_ui_widgets::Env;

use crate::client::Blank;
use crate::frame::{self, Hover, Shared, command};
use crate::keys::{self, Act};
use crate::live::Live;
use crate::motion::{self, Motion, Slide};

/// The root view of Live Mode.
pub(crate) struct DesktopView {
    live: Model<Live>,
    env: Env,
    /// Space kept free at the top for the host window's own buttons.
    inset: f32,
    /// The window being resized and where the resize has it now.
    preview: Option<(SurfaceId, Rect)>,
    hover: Rc<Cell<Hover>>,
    motion: Rc<RefCell<Motion>>,
    slide: Rc<RefCell<Option<Slide>>>,
    /// The shown workspace and its windows as last drawn.
    last_workspace: Option<WorkspaceId>,
    last_shown: HashMap<SurfaceId, Surface>,
    /// Windows that closed or left, drawn until they have faded.
    leaving: HashMap<SurfaceId, Surface>,
    /// Windows opened with the launch key, for their titles.
    launched: Rc<Cell<u32>>,
}

impl DesktopView {
    pub(crate) fn new(live: Model<Live>, env: Env, inset: f32) -> Self {
        DesktopView {
            live,
            env,
            inset,
            preview: None,
            hover: Rc::default(),
            motion: Rc::default(),
            slide: Rc::default(),
            last_workspace: None,
            last_shown: HashMap::new(),
            leaving: HashMap::new(),
            launched: Rc::new(Cell::new(1)),
        }
    }

    /// Draw `surface` at `rect` until the resize ends.
    pub(crate) fn preview(&mut self, surface: SurfaceId, rect: Rect) {
        self.preview = Some((surface, rect));
    }

    /// The resize ended; the desktop has the window's place again.
    pub(crate) fn preview_done(&mut self) {
        self.preview = None;
    }
}

/// Do what `act` does, to the focused window if it is about one.
fn run(live: Model<Live>, app: &mut App, act: Act) {
    let cmd = act.command(live.read(app).desktop());
    if let Some(cmd) = cmd {
        command(live, app, cmd);
    }
}

/// Open another blank window.
fn launch(live: Model<Live>, app: &mut App, count: &Cell<u32>) {
    let n = count.get() + 1;
    count.set(n);
    live.update(app, |l, cx| {
        if let Err(e) = l.launch(Launch::User, Box::new(Blank::new(format!("Window {n}")))) {
            eprintln!("livspeil-live: {e}");
        }
        cx.notify();
    });
}

/// Drive the window motion and the workspace slide until both rest; draw
/// the desktop again when a leaving window or workspace is done with.
fn drive(
    app: &mut App,
    view: View<DesktopView>,
    motion: Rc<RefCell<Motion>>,
    slide: Rc<RefCell<Option<Slide>>>,
    stage: livspeil_ui_core::Layer,
) {
    app.animate(view.id(), "motion", move |app, dt| {
        let (moving, left) = motion.borrow_mut().step(app, dt);
        let mut slid = false;
        let sliding = {
            let mut slot = slide.borrow_mut();
            match slot.as_mut() {
                Some(s) => {
                    let go = s.step(app, dt);
                    if go {
                        stage.set_transform(app, s.transform());
                    } else {
                        stage.set_transform(app, Transform2D::IDENTITY);
                        *slot = None;
                        slid = true;
                    }
                    go
                }
                None => false,
            }
        };
        if left || slid {
            view.update(app, |_, cx| cx.notify());
        }
        moving || sliding
    });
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

        let (surfaces, focus, layouts, shown, shown_id) = {
            let desktop = live.read(cx).desktop();
            let surfaces: Vec<Surface> = desktop.stack().cloned().collect();
            let layouts: Vec<Layout> = desktop.workspaces().iter().map(|w| w.layout()).collect();
            let shown = desktop.shown_workspace();
            let shown_id = desktop.workspaces().get(shown).map(|w| w.id());
            (surfaces, desktop.focus(), layouts, shown, shown_id)
        };
        let switched = self.last_workspace.is_some() && self.last_workspace != shown_id;
        let moves = matches!(motion::spec(cx), livspeil_ui_theme::MotionSpec::Spring(_));

        // A new workspace slides in; the one it replaces slides out, to
        // the side of its place in the order.
        let stage = cx.layer("stage");
        if switched && moves {
            let desktop = live.read(cx).desktop();
            let before = self
                .last_workspace
                .and_then(|w| desktop.workspaces().iter().position(|x| x.id() == w));
            if let (Some(from), Some(index)) = (self.last_workspace, before) {
                let side = if index < shown {
                    -viewport.width
                } else {
                    viewport.width
                };
                let slide = Slide::new(from, side);
                stage.set_transform(cx, slide.transform());
                *self.slide.borrow_mut() = Some(slide);
            }
        }

        // Windows gone from the shown workspace without a switch closed or
        // were sent away: they fade out where they were.
        let now: HashMap<SurfaceId, Surface> =
            surfaces.iter().map(|s| (s.id(), s.clone())).collect();
        if !switched {
            let gone: Vec<Surface> = self
                .last_shown
                .values()
                .filter(|s| !now.contains_key(&s.id()))
                .cloned()
                .collect();
            for s in gone {
                let layer = cx.layer(&format!("window-{}", s.id()));
                if self.motion.borrow_mut().vanish(cx, s.id(), s.rect(), layer) {
                    self.leaving.insert(s.id(), s);
                }
            }
        }
        {
            let desktop = live.read(cx).desktop();
            let alive = |id| desktop.surface(id).is_some();
            self.motion.borrow_mut().keep(alive);
        }
        let motion_ref = self.motion.clone();
        self.leaving
            .retain(|&id, _| !now.contains_key(&id) && motion_ref.borrow().is_vanishing(id));
        self.last_shown = now;
        self.last_workspace = shown_id;

        let shared = Shared {
            live,
            view: cx.view(),
            env: self.env.clone(),
            hover: self.hover.clone(),
            motion: self.motion.clone(),
        };

        // While a tile is resized, its neighbours follow.
        let mut previewed: HashMap<SurfaceId, Rect> = HashMap::new();
        if let Some((id, rect)) = self.preview {
            let desktop = live.read(cx).desktop();
            match desktop.placed_tiles(id, rect) {
                Some(tiles) => previewed.extend(tiles),
                None => {
                    previewed.insert(id, rect);
                }
            }
        }

        let mut stage_el =
            div()
                .key("stage")
                .name("stage")
                .layer(stage)
                .absolute(livspeil_ui_layout::Rect::new(
                    0.0,
                    0.0,
                    viewport.width,
                    viewport.height,
                ));
        let sliding = self.slide.borrow().as_ref().map(|s| (s.from, s.side));
        if let Some((from, side)) = sliding {
            let windows: Vec<Surface> = {
                let desktop = live.read(cx).desktop();
                let index = desktop.workspaces().iter().position(|w| w.id() == from);
                index.map_or_else(Vec::new, |i| desktop.stack_on(i).cloned().collect())
            };
            let mut group = div().key("leaving").absolute(livspeil_ui_layout::Rect::new(
                side,
                0.0,
                viewport.width,
                viewport.height,
            ));
            for s in windows {
                let layer = cx.layer(&format!("leaving-{}", s.id()));
                let content = live.update(cx, |l, _| l.content(s.id(), &theme));
                group = group.child(frame::window(
                    &s,
                    s.rect(),
                    false,
                    false,
                    layer,
                    &shared,
                    content,
                    &theme,
                ));
            }
            stage_el = stage_el.child(group);
        }

        let mut moving = false;
        for surface in &surfaces {
            let id = surface.id();
            let rect = previewed.get(&id).copied().unwrap_or(surface.rect());
            let layer = cx.layer(&format!("window-{id}"));
            // A resize is drawn where it is; everything else moves to its
            // new place from where it was seen.
            if previewed.contains_key(&id) {
                self.motion.borrow_mut().seen_at(id, rect);
            }
            moving |= self.motion.borrow_mut().lay(cx, id, rect, layer, !switched);
            let content = live.update(cx, |l, _| l.content(id, &theme));
            stage_el = stage_el.child(frame::window(
                surface,
                rect,
                focus == Some(id),
                true,
                layer,
                &shared,
                content,
                &theme,
            ));
        }
        for s in self.leaving.values() {
            let layer = cx.layer(&format!("window-{}", s.id()));
            let rect = motion::shrunk(s.rect());
            stage_el = stage_el.child(frame::window(
                s,
                rect,
                false,
                false,
                layer,
                &shared,
                div(),
                &theme,
            ));
            moving = true;
        }

        let launched = self.launched.clone();
        let mut root = div()
            .name("desktop")
            .w_full()
            .h_full()
            .bg(Color::BLACK)
            // Desktop keys reach here from whatever is focused inside.
            .focusable()
            .on_action(keys::LAUNCH, move |cx| launch(live, cx, &launched));
        for &(action, _, act) in keys::ACTIONS {
            root = root.on_action(action, move |cx| run(live, cx, act));
        }
        let root = root
            .child(indicator(
                &layouts,
                shown,
                self.inset,
                viewport.width,
                &theme,
            ))
            .child(stage_el);

        if moving || self.slide.borrow().is_some() {
            let view = cx.view();
            drive(cx, view, self.motion.clone(), self.slide.clone(), stage);
        }
        root
    }
}

/// The workspaces, as dots at the top: the shown one bright, and the
/// layout of the shown one beside them.
fn indicator(
    workspaces: &[Layout],
    shown: usize,
    inset: f32,
    width: f32,
    theme: &livspeil_ui_theme::Theme,
) -> Element {
    let colors = theme.colors();
    let height = inset.max(20.0);
    let dots = workspaces.iter().enumerate().map(|(i, _)| {
        div()
            .key(format!("dot-{i}"))
            .size(6.0, 6.0)
            .rounded(3.0)
            .bg(if i == shown {
                colors.text_primary
            } else {
                colors.text_tertiary
            })
    });
    let layout = match workspaces.get(shown) {
        Some(Layout::Dwindle) => "Tiled",
        _ => "Floating",
    };
    div()
        .key("workspaces")
        .name("workspaces")
        .absolute(livspeil_ui_layout::Rect::new(0.0, 0.0, width, height))
        .flex_row()
        .items_center()
        .justify_center()
        .gap(6.0)
        .hit_test(false)
        .children(dots)
        .child(
            text(layout)
                .key("layout")
                .name("layout")
                .font_size(11.0)
                .text_color(colors.text_tertiary)
                .style(|s| {
                    s.margin.left = livspeil_ui_layout::style::LengthPercentageAuto::length(6.0);
                }),
        )
}
