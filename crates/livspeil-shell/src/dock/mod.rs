// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The dock (F14.2, D123): the apps that are kept and the others that are
//! open, in a row at the bottom of the screen, and the board that stands on
//! it when it is expanded.
//!
//! Closed it is in the desktop, under the menus of apps, and leaves the
//! keyboard where it is. Expanded, the same view is drawn over everything, by
//! the board's dialog, which has the keyboard and closes it: the row is seen
//! to stay where it is. It is drawn in one of the two places at a time
//! ([`Slot`]).
//!
//! Its elements are `dock`, `dock:<app>`, `dock-find` and `dock-expand`; on
//! the board `dock-apps:<app>` and `dock-search-query`.

mod drag;
mod draw;
mod moving;
#[cfg(test)]
mod tests;

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use livspeil_desk::SurfaceId;
use livspeil_shell_messages::{Ask, Edge, WindowAsk};
use livspeil_ui_core::{Animated, App, Element, EventCx, Model, Render, View, ViewContext, div};
use livspeil_ui_layout::{Rect, Size};
use livspeil_ui_theme::{DockStyle, MotionClass, MotionSpec, PropertyKind};
use livspeil_ui_widgets::{Env, Menu, MenuAnchor, MenuItem, MenuPopup, open_menu};

use crate::apps::{IconSizes, SharedApps};
use crate::board::all::{Act, AllApps, Sizes};
use crate::board::cells::{Cell, Key, Press, cells};
use crate::board::finder::Finder;
use crate::board::kept::Kept;
use crate::board::place::{Counts, Plan, plan};
use crate::board::{Board, DOCK, Parts, Tab};
use crate::slide::Slide;
use crate::starts::Starts;
use crate::{Core, ask, menubar};

use drag::Drag;
use moving::Moving;

/// How long the title of a window is in the menu of its app.
const TITLE: usize = 48;

/// Something in the row, where it is seen and how much of it.
#[derive(Clone, Debug)]
struct Placed {
    at: Moving,
    seen: Animated<f32>,
}

/// The dock's view.
pub(crate) struct DockView {
    env: Env,
    core: Model<Core>,
    apps: SharedApps,
    starts: Starts,
    board: Option<Board>,
    kept: Kept,
    /// The apps in it, those that are kept first.
    cells: Vec<Cell>,
    screen: Size,
    plan: Plan,
    placed: BTreeMap<Key, Placed>,
    plate: Moving,
    /// How high the board is, or was before it closed.
    board_height: f32,
    drag: Option<Drag>,
    /// The room it has asked for.
    reserved: Option<u16>,
    /// A fullscreen window covers its place, and the pointer did not call it
    /// out.
    covered: bool,
    slide: Slide,
    /// How far Livspeil's mark has turned: all of it while the board is open.
    turned: Animated<f32>,
    /// It goes out, or is.
    out: bool,
    /// It is all the way out, and nothing of it is drawn.
    gone: bool,
    /// The menus are watched.
    watches_menus: bool,
    /// The menu that is open is one of its own: it stays meanwhile.
    menu: bool,
    /// What the plan was made with.
    style: Option<DockStyle>,
    /// What a press on the closing board has done already.
    pressed: Option<Key>,
}

/// Where the closed dock is in the desktop: nothing while the board is drawn.
struct Slot {
    dock: View<DockView>,
    board: Board,
}

/// The dock: a handle.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Dock {
    view: View<DockView>,
    slot: View<Slot>,
    board: Board,
}

impl std::fmt::Debug for Slot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Slot").finish_non_exhaustive()
    }
}

impl Dock {
    pub(crate) fn mount(
        app: &mut App,
        env: &Env,
        core: Model<Core>,
        apps: SharedApps,
        starts: Starts,
    ) -> Dock {
        let finder = Finder::new(std::rc::Rc::clone(&apps), starts.recents(app));
        let view = app.new_view(DockView {
            env: env.clone(),
            core,
            apps,
            starts,
            board: None,
            kept: Kept::default(),
            cells: Vec::new(),
            screen: Size::new(0.0, 0.0),
            plan: Plan::default(),
            placed: BTreeMap::new(),
            plate: Moving::new(Rect::ZERO),
            board_height: 0.0,
            drag: None,
            reserved: None,
            covered: false,
            slide: Slide::default(),
            turned: Animated::new(0.0),
            out: false,
            gone: false,
            watches_menus: false,
            menu: false,
            style: None,
            pressed: None,
        });
        let all = AllApps::mount(app, env, "dock-apps", move |cx, act| {
            on_board(view, cx, act);
        });
        let name = "dock-search";
        let parts = Parts { env, finder, name };
        let board = Board::mount(app, DOCK, parts, all, move |app, id, name| {
            starts.start(app, id, name);
        });
        board.set_content(app, move |_| Element::view(&view).key("dock"));
        board.on_close(app, move |app| turned(view, app));
        view.update(app, |v, cx| {
            v.board = Some(board);
            cx.watch(starts.id(), move |app| follow(view, app));
        });
        let slot = app.new_view(Slot { dock: view, board });
        Dock { view, slot, board }
    }

    /// The dock, for all of the screen it is on: where it is not, nothing is.
    pub(crate) fn element(self) -> Element {
        Element::view(&self.slot)
    }

    pub(crate) fn set_kept(self, app: &mut App, kept: Kept) {
        self.view.update(app, |v, _| v.kept = kept);
        follow(self.view, app);
    }

    pub(crate) fn kept(self, app: &App) -> Vec<String> {
        self.view.read(app).kept.ids().to_vec()
    }

    pub(crate) fn is_expanded(self, app: &App) -> bool {
        self.board.is_open(app)
    }

    /// Show the icons that are being read once they are.
    pub(crate) fn await_icons(self, app: &mut App) {
        await_icons(self.view, app);
    }

    /// Show the desktop as the core told it last, and the apps as they are.
    pub(crate) fn follow(self, app: &mut App) {
        follow(self.view, app);
    }
}

/// Bring the dock up to date with what the shell knows.
fn follow(view: View<DockView>, app: &mut App) {
    let (core, apps, starts) = {
        let v = view.read(app);
        (v.core, std::rc::Rc::clone(&v.apps), v.starts)
    };
    let starting = starts.on_their_way(app);
    let kept = view.read(app).kept.ids().to_vec();
    let Some((cells, size, covered)) = core.read(app).end.state().map(|state| {
        let output = state.screen.output;
        let cells = cells(state, &mut apps.borrow_mut(), &kept, &starting);
        let over = state.screen.fullscreen.is_some();
        let covered = over && state.screen.revealed != Some(Edge::Bottom);
        (cells, Size::new(output.width, output.height), covered)
    }) else {
        return;
    };
    let windows = (cells.iter())
        .filter_map(|c| Some((c.key.app()?.to_owned(), c.windows.len())))
        .collect();
    let (moved, first) = view.update(app, |v, cx| {
        let first = v.plan == Plan::default() || v.screen != size;
        let looks = |cells: &[Cell]| cells.iter().map(Cell::look).collect::<Vec<_>>();
        if looks(&v.cells) != looks(&cells) {
            cx.notify();
        }
        let places = |cells: &[Cell]| -> Vec<(Key, bool)> {
            cells.iter().map(|c| (c.key.clone(), c.kept)).collect()
        };
        let moved = places(&v.cells) != places(&cells);
        (v.cells, v.screen, v.covered) = (cells, size, covered);
        (moved, first)
    });
    if moved || first {
        settle(view, app, first);
    }
    if let Some(board) = view.read(app).board {
        board.all().follow(app, &apps);
    }
    go_out_or_in(view, app);
    starts.saw(app, windows);
    draw::pulse(view, app);
}

impl DockView {
    /// What is in the row, from left to right, but for the app that is
    /// dragged; `None` is the room that is made for that one.
    fn row(&self) -> Vec<Option<Key>> {
        let dragged = self.drag.as_ref().map(|d| &d.id);
        let is_there = |c: &&Cell| {
            c.key
                .app()
                .is_none_or(|id| Some(id) != dragged.map(|d| &**d))
        };
        let cells = self.cells.iter().filter(is_there);
        let kept = cells
            .clone()
            .filter(|c| c.kept)
            .map(|c| Some(c.key.clone()));
        let mut kept: Vec<Option<Key>> = kept.collect();
        if let Some(at) = self.drag.as_ref().and_then(|d| d.hole) {
            kept.insert(at.min(kept.len()), None);
        }
        let mut row = vec![Some(Key::Expand), Some(Key::Find)];
        row.append(&mut kept);
        row.extend(cells.filter(|c| !c.kept).map(|c| Some(c.key.clone())));
        row
    }

    fn counts(&self) -> Counts {
        let dragged = self.drag.as_ref().map(|d| d.id.as_str());
        let there = |c: &&Cell| c.key.app().is_none() || c.key.app() != dragged;
        let hole = self.drag.as_ref().is_some_and(|d| d.hole.is_some());
        let cells = self.cells.iter().filter(there);
        let kept = cells.clone().filter(|c| c.kept).count();
        Counts {
            tools: 2,
            kept: kept + usize::from(hole),
            open: cells.count() - kept,
        }
    }

    fn cell(&self, key: &Key) -> Option<&Cell> {
        self.cells.iter().find(|c| c.key == *key)
    }

    fn plan_for(&self, app: &App, counts: Counts, expanded: bool) -> Plan {
        let style = &app.theme().tokens.components.dock;
        let top = f32::from(menubar::HEIGHT);
        plan(style, self.screen, top, counts, expanded)
    }

    fn is_expanded(&self, app: &App) -> bool {
        self.board.is_some_and(|b| b.is_open(app))
    }
}

/// The motion of everything that goes to its place in the dock.
fn motion(app: &App) -> MotionSpec {
    app.motion()
        .resolve_settled(None, MotionClass::Standard, PropertyKind::Movement)
}

/// Everything goes to its place, or is there `at_once`.
fn settle(view: View<DockView>, app: &mut App, at_once: bool) {
    let (expanded, plan, closed, row, dragged) = {
        let v = view.read(app);
        let expanded = v.is_expanded(app);
        let plan = v.plan_for(app, v.counts(), expanded);
        // Windows keep clear of the closed dock, also while it is expanded.
        let closed = v.plan_for(app, v.counts(), false);
        let dragged = v.drag.as_ref().map(|d| Key::App(d.id.clone()));
        (expanded, plan, closed, v.row(), dragged)
    };
    let still = MotionSpec::Instant;
    let goes = if at_once { still } else { motion(app) };
    let fades = if at_once {
        still
    } else {
        app.motion()
            .resolve_settled(None, MotionClass::Standard, PropertyKind::Appearance)
    };
    let style = app.theme().tokens.components.dock;
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let room = (closed.row.height + style.margin).round() as u16;
    let (board, sizes, asks) = view.update(app, |v, cx| {
        let row = row.into_iter().zip(&plan.icons);
        let mut there = Vec::new();
        for (key, at) in row.filter_map(|(key, at)| Some((key?, *at))) {
            match v.placed.get_mut(&key) {
                Some(placed) => {
                    placed.at.go(at, goes);
                    placed.seen.animate_to(1.0, fades);
                }
                None => {
                    let mut seen = Animated::new(if at_once { 1.0 } else { 0.0 });
                    seen.animate_to(1.0, fades);
                    let at = Moving::new(at);
                    v.placed.insert(key.clone(), Placed { at, seen });
                }
            }
            there.push(key);
        }
        for (key, placed) in &mut v.placed {
            if !there.contains(key) && dragged.as_ref() != Some(key) {
                placed.seen.animate_to(0.0, fades);
            }
        }
        v.plate.go(plan.plate, goes);
        v.turned.animate_to(if expanded { 1.0 } else { 0.0 }, goes);
        if plan.board.height > 0.0 {
            v.board_height = plan.board.height;
        }
        let edge = style.pad - style.gap / 2.0;
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let rows = ((plan.board.height - 2.0 * edge) / plan.pitch).round() as usize;
        let sizes = Sizes {
            icon: style.icon_size,
            pitch: plan.pitch,
            columns: plan.columns,
            edge,
            rows,
        };
        let sizes = (plan.board.height > 0.0).then_some((sizes, plan.board.height));
        v.plan = plan;
        v.style = Some(style);
        cx.notify();
        let asks = v.reserved != Some(room);
        v.reserved = Some(room);
        (v.board, sizes, asks.then_some((v.core, v.starts)))
    });
    if let (Some(board), Some((sizes, height))) = (board, sizes) {
        board.all().set_sizes(app, sizes);
        board.set_height(app, height);
    }
    if let Some((core, starts)) = asks {
        starts.set_floor(app, room);
        let _ = ask(app, core, Ask::Reserve(Edge::Bottom, room));
    }
    go_on(view, app);
}

/// Move what is on its way with every frame, until all of it is there.
fn go_on(view: View<DockView>, app: &mut App) {
    app.animate(view.id(), "dock", move |app, dt| {
        view.update(app, |v, cx| {
            let mut moves = v.plate.step(dt) | v.turned.step(dt);
            let there: Vec<Option<Key>> = v.row();
            let dragged = v.drag.as_ref().map(|d| Key::App(d.id.clone()));
            v.placed.retain(|key, placed| {
                let fades = placed.seen.step(dt);
                moves |= placed.at.step(dt) || fades;
                fades || dragged.as_ref() == Some(key) || there.contains(&Some(key.clone()))
            });
            cx.notify();
            moves
        })
    });
}

/// The board opened or closed.
fn turned(view: View<DockView>, app: &mut App) {
    settle(view, app, false);
    go_out_or_in(view, app);
}

/// Open the board at `tab`, or go there; at the tab that is shown it closes.
fn turn(view: View<DockView>, app: &mut App, tab: Tab, typed: &str) {
    let Some(board) = view.read(app).board else {
        return;
    };
    // Before it is drawn there: large enough, and with the apps of now.
    let apps = std::rc::Rc::clone(&view.read(app).apps);
    apps.borrow_mut().take_icons();
    board.all().follow(app, &apps);
    board.show(app, tab, typed);
    turned(view, app);
}

/// The search or the expand icon is pressed.
fn press_tool(view: View<DockView>, app: &mut App, key: &Key) {
    let Some(board) = view.read(app).board else {
        return;
    };
    match (key, board.tab(app)) {
        (Key::Expand, Some(_)) | (Key::Find, Some(Tab::Search)) => board.close(app),
        (Key::Expand, None) => turn(view, app, DOCK.opens, ""),
        (Key::Find, _) => turn(view, app, Tab::Search, ""),
        _ => {}
    }
}

/// The pointer goes down on `key`. While the board closes that is the press:
/// what it is on is drawn anew elsewhere before the pointer is let go.
fn press_down(view: View<DockView>, app: &mut App, key: &Key) {
    let closes = (view.read(app).board).is_some_and(|b| b.is_drawn(app) && !b.is_open(app));
    view.update(app, |v, _| v.pressed = closes.then(|| key.clone()));
    if closes {
        press(view, app, key);
    }
}

/// `key` is pressed, and the pointer let go (or there is none: assistive
/// technology). A press is done already only where it was made, on the board.
fn click(view: View<DockView>, app: &mut App, key: &Key) {
    let done = view.update(app, |v, _| v.pressed.take());
    let there = (view.read(app).board).is_some_and(|b| b.is_drawn(app));
    if !there || done.as_ref() != Some(key) {
        press(view, app, key);
    }
}

/// `key` in the row is pressed.
fn press(view: View<DockView>, app: &mut App, key: &Key) {
    if matches!(key, Key::Find | Key::Expand) {
        return press_tool(view, app, key);
    }
    let Some(cell) = view.read(app).cell(key).cloned() else {
        return;
    };
    close_board(view, app);
    press_app(view, app, &cell);
}

fn press_app(view: View<DockView>, app: &mut App, cell: &Cell) {
    let (core, starts) = {
        let v = view.read(app);
        (v.core, v.starts)
    };
    match (cell.press(), cell.key.app()) {
        (Press::Show(window), _) => {
            let _ = ask(app, core, Ask::Window(window, WindowAsk::Focus));
        }
        (Press::Start, Some(id)) if !cell.starting => starts.start(app, id, &cell.name),
        _ => {}
    }
}

fn close_board(view: View<DockView>, app: &mut App) {
    if let Some(board) = view.read(app).board {
        board.close(app);
    }
}

/// What the dock knows of the installed app `id`, in it or not.
fn cell_of(view: View<DockView>, app: &App, id: &str) -> Option<Cell> {
    let v = view.read(app);
    let key = Key::App(id.to_owned());
    v.cell(&key).cloned().or_else(|| {
        Some(Cell {
            name: v.apps.borrow().title_of(id)?,
            key,
            windows: Vec::new(),
            kept: false,
            starting: false,
        })
    })
}

/// Something is done with an app on the board.
fn on_board(view: View<DockView>, cx: &mut EventCx<'_>, act: Act<'_>) {
    match act {
        Act::Choose { id, .. } => {
            if let Some(cell) = cell_of(view, cx, id) {
                close_board(view, cx);
                press_app(view, cx, &cell);
            }
        }
        Act::Menu { id, at } => {
            if let Some(cell) = cell_of(view, cx, id) {
                open_app_menu(view, cx, &cell, at);
            }
        }
        Act::Drag { id, event } => drag::dragged(view, cx, id, event, false),
        Act::Type(text) => turn(view, cx, Tab::Search, text),
    }
}

/// The menu of the app `cell`, beside `at`.
fn open_app_menu(view: View<DockView>, app: &mut App, cell: &Cell, at: Rect) {
    let env = view.read(app).env.clone();
    let menu = app_menu(view, cell);
    let beside = Rect::new(at.x, at.y - 6.0, at.width, at.height + 12.0);
    let popup = open_menu(&env, app, menu, MenuAnchor::Below(beside));
    let first = view.update(app, |v, cx| {
        v.menu = true;
        let first = !std::mem::replace(&mut v.watches_menus, true);
        if first {
            cx.watch(popup.id(), move |app| {
                // The menu may be in the middle of its change.
                app.animate(view.id(), "menu", move |app, _| {
                    go_out_or_in(view, app);
                    false
                });
            });
        }
        first
    });
    if first {
        go_out_or_in(view, app);
    }
}

/// The theme's sizes are others than those the dock is drawn with, or its
/// tile, scheme or the screen's scale others than those its icons are read
/// for.
fn resize(view: View<DockView>, app: &mut App) {
    let apps = std::rc::Rc::clone(&view.read(app).apps);
    apps.borrow_mut()
        .refresh(IconSizes::of(app.theme(), app.scale_factor()));
    settle(view, app, true);
    await_icons(view, app);
}

/// Show the icons once they are read.
fn await_icons(view: View<DockView>, app: &mut App) {
    const LOOK: Duration = Duration::from_millis(50);
    if !view.read(app).apps.borrow().reads_icons() {
        return;
    }
    app.at(Instant::now() + LOOK, view.id(), "icons", move |app| {
        let apps = std::rc::Rc::clone(&view.read(app).apps);
        apps.borrow_mut().take_icons();
        follow(view, app);
        view.update(app, |_, cx| cx.notify());
        await_icons(view, app);
    });
}

/// Its windows, with the one in use ticked; a new one; whether it is kept; and
/// its end. What does not apply is not there.
fn app_menu(view: View<DockView>, cell: &Cell) -> Menu {
    let mut menu = Menu::new();
    let act = move |label: String, does: Box<dyn Fn(&mut App)>| {
        MenuItem::new(label).on_select(move |app| does(app))
    };
    let window = |id, wanted| -> Box<dyn Fn(&mut App)> {
        Box::new(move |app| {
            close_board(view, app);
            let core = view.read(app).core;
            let _ = ask(app, core, Ask::Window(id, wanted));
        })
    };
    for its in &cell.windows {
        let title = if its.title.is_empty() {
            &cell.name
        } else {
            &its.title
        };
        let mut label: String = title.chars().take(TITLE).collect();
        if title.chars().nth(TITLE).is_some() {
            label.push('…');
        }
        if its.minimized {
            label.push_str(" (minimised)");
        } else if let Some(at) = its.elsewhere {
            label.push_str(&format!(" (workspace {at})"));
        }
        let item = act(label, window(its.id, WindowAsk::Focus));
        menu = menu.item(if its.focused {
            item.checked(true)
        } else {
            item
        });
    }
    if let Some(id) = cell.key.app() {
        if !cell.windows.is_empty() {
            menu = menu.separator();
        }
        let label = if cell.windows.is_empty() {
            "Open"
        } else {
            "New window"
        };
        let (id, name) = (id.to_owned(), cell.name.clone());
        let started = id.clone();
        menu = menu.item(act(
            label.to_owned(),
            Box::new(move |app| {
                close_board(view, app);
                let starts = view.read(app).starts;
                starts.start(app, &started, &name);
            }),
        ));
        menu = menu.separator();
        let kept = cell.kept;
        let label = if kept {
            "Remove from dock"
        } else {
            "Keep in dock"
        };
        menu = menu.item(act(
            label.to_owned(),
            Box::new(move |app| {
                view.update(app, |v, _| match kept {
                    true => v.kept.remove(&id),
                    false => v.kept.put(&id, None),
                });
                follow(view, app);
            }),
        ));
    }
    if !cell.windows.is_empty() {
        if cell.key.app().is_none() {
            menu = menu.separator();
        }
        // All that are under the icon, whatever each says its app is.
        let its: Vec<SurfaceId> = cell.windows.iter().map(|w| w.id).collect();
        menu = menu.item(act(
            "Quit".to_owned(),
            Box::new(move |app| {
                close_board(view, app);
                let core = view.read(app).core;
                for id in &its {
                    let _ = ask(app, core, Ask::Window(*id, WindowAsk::Close));
                }
            }),
        ));
    }
    menu
}

/// Out under a fullscreen window, and in again when the pointer calls it, or
/// while something of it is in use.
fn go_out_or_in(view: View<DockView>, app: &mut App) {
    let (in_use, menu, far) = {
        let v = view.read(app);
        // All menus are shown by one popup.
        let its = |m: &MenuPopup| m.is_open() && !m.is_of_bar();
        let menu = v.menu && v.env.menus().is_some_and(|m| its(m.read(app)));
        let in_use = v.is_expanded(app) || v.drag.is_some() || menu;
        (in_use, menu, v.screen.height - v.plan.plate.y)
    };
    let goes = view.update(app, |v, cx| {
        v.menu = menu;
        let out = v.covered && !in_use;
        (out != v.out).then(|| {
            (v.out, v.gone) = (out, false);
            cx.notify();
            (out, v.slide.clone())
        })
    });
    let Some((out, slide)) = goes else {
        return;
    };
    let layer = app.layer(view.id(), "dock");
    slide.go(app, (view.id(), layer, -far), out, move |app| {
        view.update(app, |v, cx| {
            v.gone = out;
            cx.notify();
        });
    });
}

impl Render for Slot {
    fn render(&mut self, cx: &mut ViewContext<'_, Self>) -> Element {
        // A view of its own needs an element of its own: one that is only
        // another view has none to be drawn again in.
        let closed = !self.board.is_drawn(cx);
        if !closed && !self.board.is_open(cx) {
            // It closes: the frame that is without it is the one that has the
            // dock here, and nobody says which that is.
            cx.notify();
        }
        div()
            .name("dock-slot")
            .hit_test(false)
            .children(closed.then(|| Element::view(&self.dock).key("dock")))
    }
}
