// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The desktop as views: the black backdrop, the workspace dots, and the
//! stage with one group per workspace, each holding its windows back to
//! front. Every group stays mounted; the shown one is in place and the
//! others are hidden (no opacity, no pointer, no semantics), so a switch
//! only moves layers. Each window is a view of its own, drawn again only
//! when its place, state, title, marks or focus change. A window that
//! closes or is sent away leaves as a still copy, a view too, drawn on top
//! of its group until it has faded.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use livspeil_desk::{Launch, Layout, Rect, Surface, SurfaceId, WindowState, WorkspaceId};
use livspeil_ui_core::{App, Element, Model, Render, Semantics, View, ViewContext, div, text};
use livspeil_ui_layout::Transform2D;
use livspeil_ui_theme::Color;
use livspeil_ui_widgets::Env;

use crate::client::Blank;
use crate::frame::{self, Hover, Shared, command};
use crate::keys::{self, Act};
use crate::live::Live;
use crate::motion::{Exit, Origin, Stage, Switch};

/// What a window's frame shows of it: when this changes, it is drawn again.
#[derive(Clone, Debug, PartialEq)]
struct Look {
    rect: Rect,
    state: WindowState,
    title: String,
    attention: bool,
    focused: bool,
    workspace: WorkspaceId,
}

impl Look {
    fn of(surface: &Surface, focus: Option<SurfaceId>) -> Self {
        Look {
            rect: surface.rect(),
            state: surface.state(),
            title: surface.title().to_owned(),
            attention: surface.wants_attention(),
            focused: focus == Some(surface.id()),
            workspace: surface.workspace(),
        }
    }
}

/// A window on the stage.
struct Win {
    view: View<WindowView>,
    look: Look,
}

/// A still copy of a window on its way out.
struct Leaving {
    n: u64,
    workspace: WorkspaceId,
    view: View<WindowView>,
}

/// The root view of Live Mode.
pub(crate) struct DesktopView {
    live: Model<Live>,
    env: Env,
    /// Space kept free at the top for the host window's own buttons.
    inset: f32,
    hover: Rc<Cell<Hover>>,
    stage: Rc<RefCell<Stage>>,
    windows: HashMap<SurfaceId, Win>,
    leaving: Vec<Leaving>,
    copies: u64,
    /// The shown workspace and the focused window as last drawn.
    shown: Option<WorkspaceId>,
    focus: Option<SurfaceId>,
    started: bool,
    /// Windows opened with the launch key, for their titles.
    launched: Rc<Cell<u32>>,
}

impl DesktopView {
    pub(crate) fn new(live: Model<Live>, env: Env, inset: f32) -> Self {
        DesktopView {
            live,
            env,
            inset,
            hover: Rc::default(),
            stage: Rc::default(),
            windows: HashMap::new(),
            leaving: Vec::new(),
            copies: 0,
            shown: None,
            focus: None,
            started: false,
            launched: Rc::new(Cell::new(1)),
        }
    }
}

/// One window, or a still copy of one leaving.
pub(crate) struct WindowView {
    shared: Shared,
    surface: Surface,
    focused: bool,
    /// A copy is laid out here and does nothing.
    copy: Option<Rect>,
}

impl Render for WindowView {
    fn render(&mut self, cx: &mut ViewContext<'_, Self>) -> Element {
        let theme = cx.theme().clone();
        let layer = cx.layer(FRAME);
        let id = self.surface.id();
        let (rect, content) = match self.copy {
            Some(rect) => (rect, div()),
            None => {
                let content = self.shared.live.update(cx, |l, _| l.content(id, &theme));
                (self.surface.rect(), content)
            }
        };
        frame::window(
            &self.surface,
            rect,
            self.focused,
            self.copy.is_none(),
            layer,
            &self.shared,
            content,
            &theme,
        )
    }
}

/// The key of a window view's layer.
const FRAME: &str = "frame";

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

/// Drive the stage until nothing on it moves; draw the desktop again when
/// a copy has left.
pub(crate) fn drive(app: &mut App, view: View<DesktopView>, stage: &Rc<RefCell<Stage>>) {
    if app.is_animating(view.id(), "motion") {
        return;
    }
    let stage = stage.clone();
    app.animate(view.id(), "motion", move |app, dt| {
        let (moving, left) = {
            let mut s = stage.borrow_mut();
            let moving = s.step(app, dt);
            (moving, s.motion.has_left())
        };
        if left {
            view.update(app, |_, cx| cx.notify());
        }
        moving
    });
}

/// The workspaces as the desktop has them: id, layout and windows from
/// back to front.
type Workspaces = Vec<(WorkspaceId, Layout, Vec<SurfaceId>)>;

impl DesktopView {
    /// Bring the window views up to date with the desktop, starting the
    /// motion each change needs.
    #[allow(clippy::too_many_lines)]
    fn update_windows(
        &mut self,
        cx: &mut ViewContext<'_, Self>,
        workspaces: &Workspaces,
        shown: usize,
        focus: Option<SurfaceId>,
        everything: bool,
        changed: HashSet<SurfaceId>,
    ) {
        let live = self.live;
        let shown_id = workspaces[shown].0;
        let index_of = |w: WorkspaceId| workspaces.iter().position(|x| x.0 == w);
        let before = self.shown;
        let switched = before.is_some_and(|b| b != shown_id);
        // A switch from a workspace that still exists slides; the windows
        // of both are placed at rest and move only with their groups.
        let sliding = switched && before.and_then(index_of).is_some();
        let animate = |w: WorkspaceId| w == shown_id && !sliding;

        let mut candidates = changed;
        candidates.extend(self.focus);
        candidates.extend(focus);
        if everything {
            candidates.extend(self.windows.keys().copied());
            candidates.extend(workspaces.iter().flat_map(|w| w.2.iter().copied()));
        }
        let shared = Shared {
            live,
            view: cx.view(),
            env: self.env.clone(),
            hover: self.hover.clone(),
            stage: self.stage.clone(),
        };
        let released = std::mem::take(&mut self.stage.borrow_mut().released);
        // In a fixed order, so copies are stacked the same way every time.
        let mut candidates: Vec<SurfaceId> = candidates.into_iter().collect();
        candidates.sort_unstable();
        for id in candidates {
            let surface = cx.untracked(|app| live.read(app).desktop().surface(id).cloned());
            let Some(surface) = surface else {
                // Closed: on the shown workspace it shrinks and fades out.
                if let Some(win) = self.windows.remove(&id) {
                    let here = win.look.workspace == shown_id && !switched;
                    let exit = here
                        .then(|| self.stage.borrow_mut().motion.leave(cx, id, Exit::Close))
                        .flatten();
                    self.stage.borrow_mut().motion.forget(id);
                    if let Some(plan) = exit {
                        let s = win.view.read(cx).surface.clone();
                        self.start_copy(cx, &shared, s, win.look.workspace, plan);
                    }
                    cx.release(win.view.id());
                }
                continue;
            };
            let look = Look::of(&surface, focus);
            let Some(win) = self.windows.get_mut(&id) else {
                let view = cx.new_view(WindowView {
                    shared: shared.clone(),
                    surface,
                    focused: look.focused,
                    copy: None,
                });
                cx.own(view.id());
                let layer = App::layer(cx, view.id(), FRAME);
                let open = animate(look.workspace) && self.started;
                let first = !self.started && look.workspace == shown_id;
                self.stage
                    .borrow_mut()
                    .motion
                    .open(cx, id, layer, look.rect, open || first);
                self.windows.insert(id, Win { view, look });
                continue;
            };
            if win.look == look {
                continue;
            }
            let old = std::mem::replace(&mut win.look, look.clone());
            let view = win.view;
            let moved = old.workspace != look.workspace && !switched;
            if moved && look.workspace == shown_id {
                // It came to the shown workspace: it appears as a window
                // that opens.
                let layer = App::layer(cx, view.id(), FRAME);
                self.stage
                    .borrow_mut()
                    .motion
                    .open(cx, id, layer, look.rect, true);
            } else if moved && old.workspace == shown_id {
                // Sent away: a copy slides a little toward its new
                // workspace and fades, and the window is placed there.
                let side = match (index_of(old.workspace), index_of(look.workspace)) {
                    (Some(a), Some(b)) if b < a => -1.0,
                    _ => 1.0,
                };
                let exit = self
                    .stage
                    .borrow_mut()
                    .motion
                    .leave(cx, id, Exit::Send(side));
                if let Some(plan) = exit {
                    let s = view.read(cx).surface.clone();
                    self.start_copy(cx, &shared, s, old.workspace, plan);
                }
                let layer = App::layer(cx, view.id(), FRAME);
                self.stage
                    .borrow_mut()
                    .motion
                    .open(cx, id, layer, look.rect, false);
            } else {
                let origin = if released.contains(&id) {
                    Origin::Pointer
                } else {
                    Origin::Command
                };
                self.stage.borrow_mut().motion.lay(
                    cx,
                    id,
                    look.rect,
                    animate(look.workspace),
                    origin,
                );
            }
            view.update(cx, |w, vcx| {
                w.surface = surface;
                w.focused = look.focused;
                vcx.notify();
            });
        }
        self.focus = focus;
        self.started = true;
    }

    /// Draw `surface` leaving `workspace` as `plan` says.
    fn start_copy(
        &mut self,
        cx: &mut ViewContext<'_, Self>,
        shared: &Shared,
        surface: Surface,
        workspace: WorkspaceId,
        plan: crate::motion::Leaving,
    ) {
        self.copies += 1;
        let n = self.copies;
        let view = cx.new_view(WindowView {
            shared: shared.clone(),
            surface,
            focused: false,
            copy: Some(plan.rect),
        });
        cx.own(view.id());
        let layer = App::layer(cx, view.id(), FRAME);
        self.stage
            .borrow_mut()
            .motion
            .start_copy(cx, n, layer, plan);
        self.leaving.push(Leaving { n, workspace, view });
    }

    /// Show the workspace `to` (its group on `to_layer`), from the one
    /// shown before, if it still exists: the groups slide (or crossfade),
    /// and a switch still running ends at once.
    fn switch(
        &mut self,
        cx: &mut ViewContext<'_, Self>,
        workspaces: &Workspaces,
        to: WorkspaceId,
        width: f32,
    ) {
        let Some(from) = self.shown.filter(|&f| f != to) else {
            return;
        };
        let index_of = |w: WorkspaceId| workspaces.iter().position(|x| x.0 == w);
        let (Some(a), Some(b)) = (index_of(from), index_of(to)) else {
            return;
        };
        if let Some(s) = self.stage.borrow_mut().switch.take() {
            s.finish(cx);
        }
        // The arriving windows are where they belong when they come in.
        for &id in &workspaces[b].2 {
            self.stage.borrow_mut().motion.rest(cx, id);
        }
        let side = if a < b { -width } else { width };
        let (from, to) = (group_layer(cx, from), group_layer(cx, to));
        match Switch::new(cx, from, to, side) {
            Some(s) => {
                s.show(cx);
                self.stage.borrow_mut().switch = Some(s);
            }
            None => {
                from.set_opacity(cx, 0.0);
                to.set_opacity(cx, 1.0);
            }
        }
    }
}

/// The layer of the group of workspace `id`.
fn group_layer(cx: &mut ViewContext<'_, DesktopView>, id: WorkspaceId) -> livspeil_ui_core::Layer {
    cx.layer(&format!("ws-{id:?}"))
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
        let changes = live.update(cx, |l, _| l.take_changes());

        let (workspaces, shown, focus) = {
            let desktop = live.read(cx).desktop();
            let workspaces: Workspaces = desktop
                .workspaces()
                .iter()
                .enumerate()
                .map(|(i, w)| {
                    (
                        w.id(),
                        w.layout(),
                        desktop.stack_on(i).map(Surface::id).collect(),
                    )
                })
                .collect();
            (workspaces, desktop.shown_workspace(), desktop.focus())
        };
        let shown_id = workspaces[shown].0;
        let everything = !self.started || changes.workspaces;
        self.update_windows(cx, &workspaces, shown, focus, everything, changes.surfaces);
        self.switch(cx, &workspaces, shown_id, viewport.width);
        self.shown = Some(shown_id);

        // Copies that are done, or whose workspace is gone, go.
        let left = self.stage.borrow_mut().motion.take_left();
        let exists = |w: WorkspaceId| workspaces.iter().any(|x| x.0 == w);
        let (keep, gone): (Vec<Leaving>, Vec<Leaving>) = std::mem::take(&mut self.leaving)
            .into_iter()
            .partition(|c| !left.contains(&c.n) && exists(c.workspace));
        self.leaving = keep;
        for c in gone {
            self.stage.borrow_mut().motion.drop_copy(c.n);
            cx.release(c.view.id());
        }

        let mut stage_el =
            div()
                .key("stage")
                .name("stage")
                .absolute(livspeil_ui_layout::Rect::new(
                    0.0,
                    0.0,
                    viewport.width,
                    viewport.height,
                ));
        let switching: Option<(livspeil_ui_core::Layer, livspeil_ui_core::Layer)> =
            self.stage.borrow().switch.as_ref().map(|s| (s.from, s.to));
        for (index, (ws, _, stack)) in workspaces.iter().enumerate() {
            let layer = group_layer(cx, *ws);
            let here = *ws == shown_id;
            if !switching.is_some_and(|(a, b)| layer == a || layer == b) {
                // At rest: the shown group in place, the others hidden.
                layer.set_transform(cx, Transform2D::IDENTITY);
                layer.set_opacity(cx, if here { 1.0 } else { 0.0 });
            }
            let mut group = div()
                .key(format!("ws-{ws:?}"))
                .name(format!("workspace:{}", index + 1))
                .layer(layer)
                .absolute(livspeil_ui_layout::Rect::new(
                    0.0,
                    0.0,
                    viewport.width,
                    viewport.height,
                ))
                .semantics(move |s: Semantics| s.hidden(!here));
            for id in stack {
                if let Some(win) = self.windows.get(id) {
                    group = group.child(Element::view(&win.view).key(format!("w-{id}")));
                }
            }
            for c in self.leaving.iter().filter(|c| c.workspace == *ws) {
                group = group.child(Element::view(&c.view).key(format!("leaving-{}", c.n)));
            }
            stage_el = stage_el.child(group);
        }

        let launched = self.launched.clone();
        let layouts: Vec<Layout> = workspaces.iter().map(|w| w.1).collect();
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

        let moving = {
            let s = self.stage.borrow();
            s.motion.is_moving() || s.switch.is_some()
        };
        if moving {
            let view = cx.view();
            drive(cx, view, &self.stage);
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
