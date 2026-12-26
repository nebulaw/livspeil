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
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::rc::Rc;

use livspeil_desk::{Launch, Layout, Rect, Surface, SurfaceId, WindowState, WorkspaceId};
use livspeil_ui_core::{
    App, Element, EntityId, Model, Phase, PointerFilter, PointerGrab, Render, Semantics, View,
    ViewContext, WindowRequest, div,
};
use livspeil_ui_layout::Vec2;
use livspeil_ui_theme::{Color, MotionClass};
use livspeil_ui_widgets::{Env, Toast, ToastId, Toasts};

use crate::client::Blank;
use crate::fade::fade;
use crate::frame::{self, DROP, Hover, Layers, MARKER, Shared, command};
use crate::keys::{self, Act};
use crate::launcher::Launcher;
use crate::live::{Live, Notice, Overlay, Topic, notice_for};
use crate::stage::{Desk, SharedShow, Show, drive};
use livspeil_shell::Shell;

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
    /// The focused window as last drawn.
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
    /// The shell, whose menubar is at the top.
    shell: Option<Shell>,
}

/// Tell Live where the pointer is on the screen's height, if a window covers
/// all of it: whatever the pointer is over there (a menu is over the desktop),
/// and that it is not there when it left or an app holds it.
fn call_out(live: Model<Live>, app: &mut App) {
    let free = app.pointer_grab() == PointerGrab::Free;
    let y = if free && live.read(app).is_covered() {
        app.pointer_position()
            .zip(app.find("desktop"))
            .and_then(|(at, desktop)| {
                let (at, screen) = (app.to_layout(desktop, at)?, app.bounds(desktop)?);
                screen.contains(at).then_some(at.y - screen.y)
            })
    } else {
        None
    };
    live.update(app, |l, cx| {
        if l.reveal(y) {
            cx.notify();
        }
    });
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
            stage: Rc::new(RefCell::new(Show::telling(
                move |app, id, size, by_hand| {
                    live.update(app, |l, _| l.ask(id, size, by_hand));
                },
            ))),
            windows: BTreeMap::new(),
            closing: BTreeMap::new(),
            focus: None,
            started: false,
            launched: Rc::new(Cell::new(1)),
            repeat: Rc::default(),
            target: Rc::default(),
            toasts: None,
            told: HashMap::new(),
            launcher: None,
            shell: None,
        }
    }

    /// Show the menubar of `shell`, and do what it asks.
    pub(crate) fn set_shell(&mut self, cx: &mut ViewContext<'_, Self>, shell: Shell) {
        let view = cx.view().id();
        cx.watch(shell.asks(), move |app| app.notify(view));
        let live = self.live;
        cx.observe_pointer(view, move |app| call_out(live, app));
        self.shell = Some(shell);
    }

    /// The shell's menubar over the stage. The room it is put in takes no
    /// pointer itself: over a fullscreen window there may be no bar.
    fn menubar(&self, width: f32) -> Element {
        let live = self.live;
        let at = livspeil_ui_layout::Rect::new(0.0, 0.0, width, 0.0);
        div()
            .key("menubar-room")
            .absolute(at)
            // As on the stage: a press here is on no client's window. Before
            // the bar's own, which keep it to themselves.
            .on_pointer(PointerFilter::Down, Phase::Capture, move |_, cx| {
                live.update(cx, |l, _| l.pointer_pressed());
            })
            .children(self.shell.map(Shell::menubar))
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
        let content = self.shared.live.update(cx, |l, _| l.content(id, &theme));
        let drawing = *self.shared.drawing.read(cx);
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

/// What a desktop key needs besides the desktop: the stage to nudge a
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
/// window but leaves it where it was) nudges the shown workspace toward the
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
    // One that fills the screen has no gaps around it to show it.
    let fills = |s: &Surface| s.is_filled() || s.is_fullscreen();
    let desktop = live.read(app).desktop();
    let far = before.is_some_and(|(id, _)| desktop.surface(id).is_some_and(fills));
    keys.stage.borrow_mut().nudge(app, toward, far);
    drive(app, keys.view, &keys.stage);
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
        let mut root = self
            .desktop_root(cx)
            .child(stage)
            .child(self.menubar(viewport.width));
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
    /// Bring the views up to date with Live: what the shell asked, the output
    /// and the area below its room, the notices, the windows of each workspace and the one
    /// shown. Returns the workspaces and the index of the one shown.
    fn sync(
        &mut self,
        cx: &mut ViewContext<'_, Self>,
        viewport: livspeil_ui_layout::Size,
    ) -> (Workspaces, usize) {
        let live = self.live;
        // What the shell asked since the last picture, its room among it.
        live.update(cx, |l, _| l.hear_shell());
        if live.read(cx).quit_requested() {
            // In a window that is the end of the desktop; a session's host
            // reads what Live says.
            cx.request_window(WindowRequest::Close);
        }
        // Windows start below that room, and below the host window's buttons.
        let reserved = live.read(cx).reserved_top(viewport.height);
        let top = reserved.max(self.inset);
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
        let everything = !self.started || changes.workspaces;
        self.update_windows(cx, focus, everything, changes.surfaces);
        for id in changes.redraw {
            if let Some(win) = self.windows.get(&id) {
                App::notify(cx, win.view.id());
            }
        }
        // The stage has said how each window that moves is seen.
        live.update(cx, |l, _| l.settle_sizes());
        // All of it is told by now, and in this picture.
        if let Some(shell) = self.shell {
            shell.hear(cx);
        }
        (workspaces, shown)
    }

    /// The stage: a group per workspace, in its own layer, with its
    /// windows and those leaving it. At rest the shown group is in
    /// place and the others are hidden; the stage moves them.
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
        for (index, (ws, _, stack)) in workspaces.iter().enumerate() {
            let layer = group_layer(cx, *ws);
            let here = *ws == shown_id;
            self.stage.borrow_mut().lay_space(cx, *ws, layer);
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
