// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The desktop as views: the black backdrop, the workspace dots, and the
//! stage with one group per workspace, each holding its windows back to
//! front. Every group stays mounted; the shown one is in place and the
//! others are hidden (no opacity, no pointer, no semantics), so a switch
//! only moves layers. Each window is a view of its own, drawn again only
//! when its place, state, title, marks or focus change. A window that
//! closes or is sent away stays on top of its group until it has faded;
//! where each is seen is the stage's to say ([`crate::stage`]).

use crate::drawing::{self, Drawing};
use std::cell::Cell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::rc::Rc;

use livspeil_desk::{Launch, Layout, Rect, Surface, SurfaceId, WindowState, WorkspaceId};
use livspeil_ui_core::{
    App, Element, EntityId, Model, Phase, PointerFilter, Render, Semantics, View, ViewContext, div,
    icon, text,
};
use livspeil_ui_layout::{Transform2D, Vec2};
use livspeil_ui_theme::{Color, MotionClass};
use livspeil_ui_widgets::{Env, Toast, ToastId, Toasts};

use crate::client::Blank;
use crate::frame::{self, DROP, Hover, Layers, MARKER, Shared, command};
use crate::keys::{self, Act};
use crate::launcher::Launcher;
use crate::live::{Live, Notice, Overlay, Topic, notice_for};
use crate::motion::{Bump, Switch, fade};
use crate::stage::{ContentBox, Desk, SharedShow, drive};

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
    /// Drawn as one on its way to another workspace.
    leaving: bool,
    /// The workspace it is drawn in.
    drawn_in: WorkspaceId,
}

/// A closed window on its way out, drawn on the workspace it was on.
struct Closing {
    workspace: WorkspaceId,
    view: View<WindowView>,
}

/// The root view of Live Mode.
pub(crate) struct DesktopView {
    live: Model<Live>,
    env: Env,
    /// How the windows are drawn (the Debug mode changes it).
    drawing: Model<Drawing>,
    /// Space kept free at the top for the host window's own buttons.
    inset: f32,
    hover: Rc<Cell<Hover>>,
    stage: SharedShow,
    windows: BTreeMap<SurfaceId, Win>,
    /// Closed windows that are still seen.
    closing: BTreeMap<SurfaceId, Closing>,
    /// The shown workspace (and where it was in the list) and the focused
    /// window as last drawn.
    shown: Option<WorkspaceId>,
    shown_at: Option<usize>,
    /// Windows that came from a removed shown workspace, carried across
    /// with the workspace that slides in.
    carried: Vec<SurfaceId>,
    focus: Option<SurfaceId>,
    started: bool,
    /// Windows opened with the launch key, for their titles.
    launched: Rc<Cell<u32>>,
    /// Whether the last key was a held key's repeat.
    repeat: Rc<Cell<bool>>,
    /// The tile a dragged tile would trade places with.
    target: Rc<Cell<Option<SurfaceId>>>,
    /// Where system notices are shown, and the one shown per topic.
    toasts: Option<View<Toasts>>,
    told: HashMap<Topic, (ToastId, String)>,
    /// The app launcher mod+Space opens.
    launcher: Option<Launcher>,
}

impl DesktopView {
    /// How the windows are drawn.
    pub(crate) fn drawing(&self) -> Model<Drawing> {
        self.drawing
    }

    pub(crate) fn new(live: Model<Live>, env: Env, inset: f32, drawing: Model<Drawing>) -> Self {
        DesktopView {
            live,
            env,
            drawing,
            inset,
            hover: Rc::default(),
            stage: Rc::default(),
            windows: BTreeMap::new(),
            closing: BTreeMap::new(),
            shown: None,
            shown_at: None,
            carried: Vec::new(),
            focus: None,
            started: false,
            launched: Rc::new(Cell::new(1)),
            repeat: Rc::default(),
            target: Rc::default(),
            toasts: None,
            told: HashMap::new(),
            launcher: None,
        }
    }

    /// Open `launcher` with mod+Space.
    pub(crate) fn set_launcher(&mut self, launcher: Launcher) {
        self.launcher = Some(launcher);
    }

    /// Show system notices in `toasts`.
    pub(crate) fn set_toasts(&mut self, toasts: View<Toasts>) {
        self.toasts = Some(toasts);
    }

    /// Show what the desktop has to tell the person. A notice whose topic
    /// is still shown with the same words is not shown again, so
    /// refusals in quick succession do not stack; new words about it
    /// replace the old.
    fn tell(&mut self, cx: &mut ViewContext<'_, Self>, notices: Vec<Notice>) {
        let Some(toasts) = self.toasts else {
            return;
        };
        for notice in notices {
            let topic = match &notice {
                Notice::Show { topic, .. } | Notice::Clear(topic) => *topic,
            };
            let active = toasts.read(cx).active();
            let shown = self
                .told
                .get(&topic)
                .filter(|(id, _)| active.contains(id))
                .cloned();
            match notice {
                Notice::Clear(_) => {
                    if let Some((id, _)) = shown {
                        Toasts::dismiss(toasts, cx, id);
                    }
                    self.told.remove(&topic);
                }
                Notice::Show {
                    title,
                    text,
                    sticky,
                    ..
                } => {
                    if let Some((id, was)) = shown {
                        if was == text {
                            continue;
                        }
                        Toasts::dismiss(toasts, cx, id);
                    }
                    let mut toast = Toast::new(text.clone()).tone(topic.tone());
                    if let Some(icon) = topic.icon() {
                        toast = toast.icon(icon);
                    }
                    if let Some(title) = title {
                        toast = toast.title(title);
                    }
                    if sticky {
                        toast = toast.sticky();
                    }
                    let id = Toasts::show(toasts, cx, toast);
                    self.told.insert(topic, (id, text));
                }
            }
        }
    }
}

/// The view of window `id`, if it is on the stage.
pub(crate) fn window_view(
    app: &App,
    desktop: View<DesktopView>,
    id: SurfaceId,
) -> Option<EntityId> {
    desktop.read(app).windows.get(&id).map(|w| w.view.id())
}

/// One window, or one on its way out.
pub(crate) struct WindowView {
    shared: Shared,
    surface: Surface,
    focused: bool,
    /// It closed, or goes to another workspace: it only looks like a window.
    leaving: bool,
    /// Whether its attention marker was drawn last time.
    marked: bool,
}

impl Render for WindowView {
    fn render(&mut self, cx: &mut ViewContext<'_, Self>) -> Element {
        let theme = cx.theme().clone();
        let layers = Layers {
            frame: cx.layer(FRAME),
            content: cx.layer(CONTENT),
            drop: cx.layer(DROP),
            marker: cx.layer(MARKER),
        };
        // The attention marker fades in when it appears; it goes at once.
        let marked = self.surface.wants_attention() && !self.focused;
        if marked && !self.marked && !self.leaving {
            let owner = cx.view().id();
            layers.marker.set_opacity(cx, 0.0);
            fade(cx, owner, MARKER, layers.marker, 1.0, MotionClass::Standard);
        }
        self.marked = marked;
        let id = self.surface.id();
        let rect = self.surface.rect();
        // An app's window that has closed has no content any more.
        let (content, picture) = self
            .shared
            .live
            .update(cx, |l, _| (l.content(id, &theme), l.picture(id)));
        let content = content.layer(layers.content);
        let drawing = *self.shared.drawing.read(cx);
        // The Debug mode's other drawings do not follow the frame's size.
        let picture = picture.filter(|_| drawing.windows == drawing::Windows::Full);
        let content_box = picture.map(|picture| ContentBox {
            layer: layers.content,
            picture,
            title_bar: frame::title_bar(&self.surface),
        });
        self.shared.stage.borrow_mut().fit(cx, id, content_box);
        let (surface, focused, interactive) = (&self.surface, self.focused, !self.leaving);
        drawing::window(drawing, surface, rect, layers, content, &theme, |content| {
            frame::window(
                surface,
                rect,
                focused,
                interactive,
                layers,
                &self.shared,
                content,
                &theme,
            )
        })
    }
}

/// The key of a window view's layer.
const FRAME: &str = "frame";
/// The key of the layer of what its app shows.
const CONTENT: &str = "content";

/// What a desktop key needs besides the desktop: the stage to bump a
/// window on, and whether the key is a repeat.
#[derive(Clone)]
struct Keys {
    live: Model<Live>,
    view: View<DesktopView>,
    stage: SharedShow,
    repeat: Rc<Cell<bool>>,
}

/// Do what `act` does, to the focused window if it is about one. A
/// refusal that needs no words (and an act that should move the focused
/// window but leaves it where it was) bumps the focused window toward the
/// act's direction, or sideways, unless the key is held and repeating.
fn run(keys: &Keys, app: &mut App, act: Act) {
    let live = keys.live;
    let (cmd, before) = {
        let desktop = live.read(app).desktop();
        let focused = desktop
            .focus()
            .and_then(|f| desktop.surface(f))
            .map(|s| (s.id(), s.rect()));
        (act.command(desktop), focused)
    };
    let Some(cmd) = cmd else {
        return;
    };
    let refused = match command(live, app, cmd) {
        Err(e) => notice_for(&e).is_none(),
        Ok(()) => {
            act.moves_focused() && {
                let desktop = live.read(app).desktop();
                before
                    .is_some_and(|(id, rect)| desktop.surface(id).is_some_and(|s| s.rect() == rect))
            }
        }
    };
    if !refused || keys.repeat.get() {
        return;
    }
    if before.is_none() {
        return;
    }
    let toward = act.direction().map_or(Vec2::new(1.0, 0.0), |d| {
        let p = d.step(1.0);
        Vec2::new(p.x, p.y)
    });
    // The whole shown workspace bumps, not during a switch.
    let Some(shown) = keys.view.read(app).shown else {
        return;
    };
    let layer = App::layer(app, keys.view.id(), &format!("ws-{shown:?}"));
    let bumped = {
        let mut stage = keys.stage.borrow_mut();
        if stage.switch.is_some() {
            return;
        }
        let running = stage.bump.take();
        stage.bump = Bump::new(app, layer, toward, running);
        stage.bump.is_some()
    };
    if bumped {
        drive(app, keys.view, &keys.stage);
    }
}

/// Open another blank window.
fn launch(live: Model<Live>, app: &mut App, count: &Cell<u32>) {
    let n = count.get() + 1;
    count.set(n);
    live.update(app, |l, cx| {
        // A refusal is printed, and told when it needs words.
        let _ = l.launch(Launch::User, Box::new(Blank::new(format!("Window {n}"))));
        cx.notify();
    });
}

/// The workspaces as the desktop has them: id, layout and windows from
/// back to front.
type Workspaces = Vec<(WorkspaceId, Layout, Vec<SurfaceId>)>;

impl DesktopView {
    /// Bring the window views and the stage up to date with the desktop.
    fn update_windows(
        &mut self,
        cx: &mut ViewContext<'_, Self>,
        focus: Option<SurfaceId>,
        everything: bool,
        changed: HashSet<SurfaceId>,
    ) {
        let live = self.live;
        let (viewport, scale) = (cx.viewport(), cx.scale_factor());
        let width = live.read(cx).screen(viewport, scale).0.width;
        let desk = Desk::of(live.read(cx).desktop(), width);
        self.stage.borrow_mut().follow(cx, &desk);
        // The windows of a shown workspace that was removed stay where they
        // are seen while the one they moved to comes in.
        let gone = self
            .shown
            .filter(|s| desk.spaces.iter().all(|d| d.id != *s));
        let carried = self
            .windows
            .iter()
            .filter(|(_, w)| Some(w.look.workspace) == gone);
        self.carried = carried.map(|(id, _)| *id).collect();

        let mut candidates = changed;
        candidates.extend(self.focus);
        candidates.extend(focus);
        if everything {
            candidates.extend(self.windows.keys().copied());
            let windows = desk.spaces.iter().flat_map(|s| &s.windows);
            candidates.extend(windows.map(|(id, _)| *id));
        }
        // In a fixed order, so layers are made the same way every time.
        let mut candidates: Vec<SurfaceId> = candidates.into_iter().collect();
        candidates.sort_unstable();
        for id in candidates {
            let surface = cx.untracked(|app| live.read(app).desktop().surface(id).cloned());
            match surface {
                Some(surface) => self.update_window(cx, surface, focus),
                None => self.close_window(cx, id),
            }
        }
        self.focus = focus;
        self.started = true;
    }

    /// The view of `surface` shows it as it is now, where the stage has it.
    fn update_window(
        &mut self,
        cx: &mut ViewContext<'_, Self>,
        surface: Surface,
        focus: Option<SurfaceId>,
    ) {
        let id = surface.id();
        let look = Look::of(&surface, focus);
        let rect = look.rect;
        let view = match self.windows.get_mut(&id) {
            Some(win) if win.look == look => return,
            Some(win) => {
                let view = win.view;
                view.update(cx, |w, vcx| {
                    w.surface = surface;
                    w.focused = look.focused;
                    vcx.notify();
                });
                win.look = look;
                view
            }
            None => {
                let shared = Shared {
                    live: self.live,
                    view: cx.view(),
                    env: self.env.clone(),
                    hover: self.hover.clone(),
                    target: self.target.clone(),
                    stage: self.stage.clone(),
                    drawing: self.drawing,
                };
                let view = cx.new_view(WindowView {
                    shared,
                    surface,
                    focused: look.focused,
                    leaving: false,
                    marked: false,
                });
                cx.own(view.id());
                // The drop target overlay shows only while a tile is
                // dragged over this one.
                App::layer(cx, view.id(), DROP).set_opacity(cx, 0.0);
                let (leaving, drawn_in) = (false, look.workspace);
                self.windows.insert(
                    id,
                    Win {
                        view,
                        look,
                        leaving,
                        drawn_in,
                    },
                );
                view
            }
        };
        let layer = App::layer(cx, view.id(), FRAME);
        self.stage.borrow_mut().lay(cx, id, layer, rect);
    }

    /// Window `id` has closed: its view goes, once the stage no longer shows
    /// it.
    fn close_window(&mut self, cx: &mut ViewContext<'_, Self>, id: SurfaceId) {
        let Some(Win { view, drawn_in, .. }) = self.windows.remove(&id) else {
            return;
        };
        if self.stage.borrow().is_closing(id) {
            let workspace = drawn_in;
            view.update(cx, |w, vcx| {
                (w.leaving, w.focused) = (true, false);
                vcx.notify();
            });
            self.closing.insert(id, Closing { workspace, view });
        } else {
            cx.release(view.id());
        }
    }

    /// Windows sent away look like windows again once they have arrived, and
    /// those that have closed and are gone lose their views.
    fn settle_windows(&mut self, cx: &mut ViewContext<'_, Self>) {
        for id in self.stage.borrow_mut().take_gone() {
            if let Some(c) = self.closing.remove(&id) {
                cx.release(c.view.id());
            }
        }
        for (id, win) in &mut self.windows {
            let leaving = self.stage.borrow().is_leaving(*id);
            if let Some(space) = self.stage.borrow().space(*id) {
                win.drawn_in = space;
            }
            if std::mem::replace(&mut win.leaving, leaving) != leaving {
                win.view.update(cx, |w, vcx| {
                    w.leaving = leaving;
                    vcx.notify();
                });
            }
        }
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
        let Some(b) = index_of(to) else {
            return;
        };
        // From a workspace that was removed, the one shown now comes in
        // from the side the removed one was on.
        let side = match (index_of(from), self.shown_at) {
            (Some(a), _) => {
                if a < b {
                    -1.0
                } else {
                    1.0
                }
            }
            (None, Some(a)) => removed_side(a, b),
            (None, None) => return,
        } * width;
        if let Some(s) = self.stage.borrow_mut().switch.take() {
            s.finish(cx);
        }
        if let Some(b) = self.stage.borrow_mut().bump.take() {
            b.finish(cx);
        }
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
        self.stage.borrow_mut().carry(cx, &self.carried);
    }
}

/// The side of a switch from a removed shown workspace (it was at `gone`)
/// to the one shown now (at `now`), in widths, as for a switch between two
/// that exist: the one before slides in from the left, the one after from
/// the right. The removed one's windows start that far the other way
/// inside it, so they stay where they were seen.
fn removed_side(gone: usize, now: usize) -> f32 {
    if now < gone { 1.0 } else { -1.0 }
}

/// The layer of the group of workspace `id`.
fn group_layer(cx: &mut ViewContext<'_, DesktopView>, id: WorkspaceId) -> livspeil_ui_core::Layer {
    cx.layer(&format!("ws-{id:?}"))
}

impl Render for DesktopView {
    fn render(&mut self, cx: &mut ViewContext<'_, Self>) -> Element {
        let theme = cx.theme().clone();
        let live = self.live;
        // The screen the desktop lays out for: the real one, or the Debug
        // mode's emulated one.
        let (real, scale) = (cx.viewport(), cx.scale_factor());
        let viewport = live.read(cx).screen(real, scale).0;
        let (workspaces, shown) = self.sync(cx, viewport);
        let shown_id = workspaces[shown].0;
        self.settle_windows(cx);
        let stage = self.stage_element(cx, &workspaces, shown_id, viewport, &theme);
        let dots = workspace_dots(live.read(cx).desktop(), &workspaces, shown);
        let mut root = self
            .desktop_root(cx)
            .child(indicator(&dots, shown, self.inset, viewport.width, &theme))
            .child(stage);
        // Client-owned unframed surfaces (layer-shell and X11 menus) are
        // already sorted by Live's compositor-layer contract.
        let overlays = live.read(cx).overlays().to_vec();
        for o in overlays {
            root = root.child(unframed(cx, live, o, "overlay", &theme));
            let popups = live.read(cx).popups_over_overlay(o);
            for popup in popups {
                root = root.child(unframed(cx, live, popup, "popup", &theme));
            }
        }
        let moving = self.stage.borrow().is_moving();
        if moving {
            let view = cx.view();
            drive(cx, view, &self.stage);
        }
        root
    }
}

/// A client's surface without a frame (`kind`), where Live places it.
fn unframed(
    cx: &mut ViewContext<'_, DesktopView>,
    live: Model<Live>,
    surface: Overlay,
    kind: &'static str,
    theme: &livspeil_ui_theme::Theme,
) -> Element {
    let content = live.update(cx, |l, _| l.overlay_content(surface, theme));
    let r = surface.rect;
    div()
        .key(format!("{kind}-{:?}-{}", surface.client, surface.key))
        .name(kind)
        .absolute(livspeil_ui_layout::Rect::new(r.x, r.y, r.width, r.height))
        .hit_test(surface.layer.hit_testable())
        .child(content)
}

impl DesktopView {
    /// Bring the views up to date with Live: the output and the area below
    /// the strip, the notices, the windows of each workspace and the one
    /// shown. Returns the workspaces and the index of the one shown.
    fn sync(
        &mut self,
        cx: &mut ViewContext<'_, Self>,
        viewport: livspeil_ui_layout::Size,
    ) -> (Workspaces, usize) {
        let live = self.live;
        // Windows start below the strip, whether or not the host window
        // has an inset of its own.
        let top = strip_height(self.inset);
        let area = Rect::new(0.0, top, viewport.width, (viewport.height - top).max(1.0));
        let output = Rect::new(0.0, 0.0, viewport.width.max(1.0), viewport.height.max(1.0));
        // The workspace follows the window; this changes no view.
        live.update(cx, |l, _| {
            l.set_output(output);
            l.set_area(area);
        });
        let changes = live.update(cx, |l, _| l.take_changes());
        let notices = live.update(cx, |l, _| l.take_notices());
        self.tell(cx, notices);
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
        self.update_windows(cx, focus, everything, changes.surfaces);
        for id in changes.redraw {
            if let Some(win) = self.windows.get(&id) {
                App::notify(cx, win.view.id());
            }
        }
        self.switch(cx, &workspaces, shown_id, viewport.width);
        self.shown = Some(shown_id);
        self.shown_at = Some(shown);
        (workspaces, shown)
    }

    /// The stage: a group per workspace, in its own layer, with its
    /// windows and those leaving it. At rest the shown group is in
    /// place and the others are hidden; a switch or bump moves them.
    fn stage_element(
        &self,
        cx: &mut ViewContext<'_, Self>,
        workspaces: &Workspaces,
        shown_id: WorkspaceId,
        viewport: livspeil_ui_layout::Size,
        theme: &livspeil_ui_theme::Theme,
    ) -> Element {
        let full = livspeil_ui_layout::Rect::new(0.0, 0.0, viewport.width, viewport.height);
        let live = self.live;
        let mut stage = div()
            .key("stage")
            .name("stage")
            .absolute(full)
            // After the content under it: a press on no client window
            // closes the clients' menus.
            .on_pointer(PointerFilter::Down, Phase::Bubble, move |_, cx| {
                live.update(cx, |l, _| l.pointer_pressed());
            });
        let switching: Option<(livspeil_ui_core::Layer, livspeil_ui_core::Layer)> =
            self.stage.borrow().switch.as_ref().map(|s| (s.from, s.to));
        let bumping = self.stage.borrow().bump.as_ref().map(|b| b.layer);
        for (index, (ws, _, stack)) in workspaces.iter().enumerate() {
            let layer = group_layer(cx, *ws);
            let here = *ws == shown_id;
            if !switching.is_some_and(|(a, b)| layer == a || layer == b) {
                // At rest: the shown group in place (unless it is bumping),
                // the others hidden.
                if bumping != Some(layer) {
                    layer.set_transform(cx, Transform2D::IDENTITY);
                }
                layer.set_opacity(cx, if here { 1.0 } else { 0.0 });
            }
            let mut group = div()
                .key(format!("ws-{ws:?}"))
                .name(format!("workspace:{}", index + 1))
                .layer(layer)
                .absolute(full)
                .semantics(move |s: Semantics| s.hidden(!here));
            // Its windows, but for those still on their way here; then what
            // leaves it, on top.
            let show = self.stage.borrow();
            let staying = stack.iter().filter(|id| show.space(**id) == Some(*ws));
            let sent = self
                .windows
                .keys()
                .filter(|id| show.space(**id) == Some(*ws) && !stack.contains(id));
            for id in staying.chain(sent) {
                if let Some(win) = self.windows.get(id) {
                    group = group.child(Element::view(&win.view).key(format!("w-{id}")));
                }
            }
            for (id, c) in self.closing.iter().filter(|(_, c)| c.workspace == *ws) {
                group = group.child(Element::view(&c.view).key(format!("w-{id}")));
            }
            drop(show);
            // The popups of its windows, above them all and past their edges.
            let popups = live.read(cx).popups_over(stack);
            for popup in popups {
                group = group.child(unframed(cx, live, popup, "popup", theme));
            }
            stage = stage.child(group);
        }
        stage
    }

    /// The desktop's root: black, focusable, and where Live's keys, the
    /// pointer's moves and grabs, and the desktop actions are handled.
    fn desktop_root(&self, cx: &mut ViewContext<'_, Self>) -> Element {
        let live = self.live;
        let launched = self.launched.clone();
        let repeat = self.repeat.clone();
        let launcher = self.launcher;
        let mut root = div()
            .name("desktop")
            .w_full()
            .h_full()
            .bg(Color::BLACK)
            // Desktop keys reach here from whatever is focused inside, and
            // with nothing focused (a press on what takes no focus): it is
            // the window's home for keys.
            .focusable()
            .focus_home()
            .on_key(Phase::Capture, move |ev, _| {
                if ev.pressed {
                    repeat.set(ev.repeat);
                }
            })
            // A key Live's own bindings do not take goes to the focused
            // window's client, if it reads keys (a Wayland client).
            .on_key(Phase::Bubble, move |ev, cx| {
                let locked = live.read(cx).keys_locked();
                if keys::is_live_key(cx, ev, locked) {
                    return;
                }
                // A locked desktop key does not run its action even when
                // no client takes it.
                let held = locked && keys::live_action(cx, ev).is_some();
                if live.update(cx, |l, _| l.key(ev)) || held {
                    cx.stop_propagation();
                }
            })
            // Before and after the content under the pointer saw a move,
            // the clients hear of it (so one can tell the pointer left its
            // window).
            .on_pointer(PointerFilter::Move, Phase::Capture, move |ev, cx| {
                let position = cx.layout_position(ev.position);
                live.update(cx, |l, _| {
                    l.pointer_position(position.x, position.y);
                    l.pointer_moved(true);
                });
            })
            .on_pointer_move(move |_, cx| live.update(cx, |l, _| l.pointer_moved(false)))
            // After the content that was pressed, which may be gone (a menu
            // closed by its press).
            .on_pointer_up(move |ev, cx| {
                if let livspeil_ui_core::PointerKind::Up(button) = ev.kind {
                    live.update(cx, |l, _| l.pointer_released(button));
                }
            })
            // While the host holds the pointer for a client, its raw
            // motion goes to the focused window's client.
            .on_grab(move |ev, cx| live.update(cx, |l, _| l.grab(ev)))
            .on_action(keys::LAUNCH, move |cx| launch(live, cx, &launched))
            .on_action(keys::QUIT, move |cx| {
                live.update(cx, |l, _| l.request_quit());
            })
            .on_action(keys::LAUNCHER, move |cx| {
                if let Some(l) = launcher {
                    l.open(cx);
                }
            });
        let ks = Keys {
            live,
            view: cx.view(),
            stage: self.stage.clone(),
            repeat: self.repeat.clone(),
        };
        for &(action, _, act) in keys::ACTIONS {
            let ks = ks.clone();
            root = root.on_action(action, move |cx| run(&ks, cx, act));
        }
        root
    }
}

/// The top strip's dot of each workspace: its layout, and whether a
/// window on it (not the one shown) asks for attention.
fn workspace_dots(
    desktop: &livspeil_desk::Desktop,
    workspaces: &Workspaces,
    shown: usize,
) -> Vec<Dot> {
    workspaces
        .iter()
        .enumerate()
        .map(|(i, (_, layout, stack))| Dot {
            layout: *layout,
            attention: i != shown
                && stack
                    .iter()
                    .any(|&s| desktop.surface(s).is_some_and(Surface::wants_attention)),
        })
        .collect()
}

/// A workspace as the top strip shows it.
#[derive(Clone, Copy, Debug)]
struct Dot {
    layout: Layout,
    /// A window there asks for attention (only for workspaces not shown).
    attention: bool,
}

/// Side of a workspace dot, and the space between dots.
const DOT: f32 = 6.0;
const DOT_GAP: f32 = 6.0;
/// Side of the bell in the place of a dot.
const BELL: f32 = 12.0;
/// The slot of the layout label beside the dots, and the space before it.
const LABEL: f32 = 64.0;
const LABEL_GAP: f32 = 10.0;
/// The width of "3 / 32" when the dots do not fit.
const COUNT: f32 = 48.0;
/// Room kept at the left of the strip for the host window's buttons (the
/// macOS traffic lights) when there is an inset, and at either end.
const LIGHTS: f32 = 80.0;
const END: f32 = 8.0;
/// The strip's height when the host window has no inset of its own.
const STRIP: f32 = 20.0;

/// The height of the strip at the top: the host window's inset, or enough
/// for the dots and the layout label.
fn strip_height(inset: f32) -> f32 {
    inset.max(STRIP)
}

/// The workspaces, as dots centred at the top (the shown one bright, a
/// hidden one with a window asking for attention as a bell), or as
/// "3 / 32" when the dots do not fit between the host window's buttons
/// and the edge. The layout of the shown one sits in a slot of its own to
/// the right, so its words never move the dots.
fn indicator(
    workspaces: &[Dot],
    shown: usize,
    inset: f32,
    width: f32,
    theme: &livspeil_ui_theme::Theme,
) -> Element {
    use livspeil_ui_layout::Rect as R;
    let colors = theme.colors();
    let height = strip_height(inset);
    let n = workspaces.len() as f32;
    let dots_w = n * DOT + (n - 1.0).max(0.0) * DOT_GAP;
    let start = if inset > 0.0 { LIGHTS } else { END };
    let half = width / 2.0;
    let fits = |centre: f32| {
        half - centre / 2.0 >= start && half + centre / 2.0 + LABEL_GAP + LABEL <= width - END
    };
    let centre_w = if fits(dots_w) { dots_w } else { COUNT };
    let centre = R::new(half - centre_w / 2.0, 0.0, centre_w, height);
    let mut strip = div()
        .key("workspaces")
        .name("workspaces")
        .absolute(R::new(0.0, 0.0, width, height))
        .hit_test(false);
    let middle = div()
        .key("centre")
        .absolute(centre)
        .flex_row()
        .items_center()
        .justify_center()
        .gap(DOT_GAP);
    strip = strip.child(if centre_w == dots_w {
        middle
            .name("dots")
            .children(workspaces.iter().enumerate().map(|(i, w)| {
                let dot = div()
                    .key(format!("dot-{i}"))
                    .name(format!("dot:{}", i + 1))
                    .size(DOT, DOT)
                    .rounded(DOT / 2.0)
                    .style(|s| s.flex_shrink = 0.0);
                if i == shown {
                    dot.bg(colors.text_primary)
                } else if w.attention {
                    // Over the dot's own slot, so no dot moves.
                    let over = (DOT - BELL) / 2.0;
                    dot.name(format!("dot:{}:attention", i + 1)).child(
                        icon(frame::ATTENTION_ICON)
                            .key("bell")
                            .absolute(R::new(over, over, BELL, BELL))
                            .text_color(colors.text_primary),
                    )
                } else {
                    dot.bg(colors.text_tertiary)
                }
            }))
    } else {
        middle.name("count").child(
            text(format!("{} / {}", shown + 1, workspaces.len()))
                .key("count")
                .font_size(11.0)
                .font_feature(livspeil_ui_core::FontFeature::TNUM)
                .text_color(colors.text_secondary),
        )
    });
    let layout = match workspaces.get(shown).map(|w| w.layout) {
        Some(Layout::Dwindle) => "Tiled",
        _ => "Floating",
    };
    strip.child(
        div()
            .key("layout-slot")
            .absolute(R::new(
                centre.x + centre.width + LABEL_GAP,
                0.0,
                LABEL,
                height,
            ))
            .flex_row()
            .items_center()
            .child(
                text(layout)
                    .key("layout")
                    .name("layout")
                    .font_size(11.0)
                    .text_color(colors.text_tertiary),
            ),
    )
}
