// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: MPL-2.0

//! The open menus: one system of them at a time, drawn over everything.

mod navigate;

use std::fmt;
use std::rc::Rc;

use livspeil_ui_core::{
    App, Element, ElementId, EventCx, Key, KeyEvent, NamedKey, Phase, PointerFilter, Render,
    Role as CoreRole, View, ViewContext, actions as core, div,
};
use livspeil_ui_layout::{Point, Rect, Vec2};
use livspeil_ui_theme::{Material, MotionClass};

use super::bar::MenuBar;
use super::level::{Level, PAD, level_rows, level_semantics, new_level, row_height, row_top};
use super::place::{MenuAnchor, place_submenu};
use super::{Menu, MenuEntry, MenuItem};
use crate::env::{Dismiss, Env, OverlayKey, OverlayKind, PopupBuilder};
use crate::keymap::actions;
use crate::scroll::ScrollView;
use crate::semantics::Semantics;
use crate::style;

pub(super) use navigate::{hover, let_go, point};
use navigate::{key_escape, key_left, key_right, point_off, step, type_ahead};

/// How long a chosen item of a menu bar's menu is unlit, and then lit again,
/// before the menu fades: it blinks once. What it does is done at once.
const BLINK: f32 = 0.05;

/// Delay before hovering an item opens its submenu (or closes another).
pub const SUBMENU_DELAY: f32 = 0.2;

/// Key of the popup in the overlay layer.
const POPUP_KEY: &str = "menu-popup";

#[derive(Clone, Copy, Debug, PartialEq)]
struct Intent {
    level: usize,
    index: usize,
    elapsed: f32,
}

/// The open menus (one menu system is open at a time; [`Env`] owns the
/// popup). A full-window element in the overlay layer: Glass levels for
/// the menu and its open submenus; pressing outside closes.
///
/// Keyboard (context `Menu`): Up/Down move over enabled items (wrapping),
/// Home/End, Right opens a submenu (or the next menu bar menu), Left
/// closes one (or the previous menu bar menu), Enter/Space choose, Escape
/// closes one level, Tab closes all, typing a letter highlights the next
/// item starting with it.
pub struct MenuPopup {
    env: Env,
    levels: Vec<Level>,
    /// The levels of a menu that closed, shown inert while they fade out.
    closing: Vec<Level>,
    /// The chosen item of `closing` blinks: they do not fade yet.
    blinks: bool,
    /// The scroll view of each level depth (made when a level first needs
    /// one, then reused).
    scrolls: Vec<View<ScrollView>>,
    intent: Option<Intent>,
    /// Whether it has the keyboard: one that opened by itself, under a resting
    /// pointer, has it only once it is pressed.
    keyboard: bool,
    restore: Option<ElementId>,
    bar: Option<(View<MenuBar>, usize)>,
}

impl fmt::Debug for MenuPopup {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MenuPopup")
            .field("levels", &self.levels.len())
            .field("intent", &self.intent)
            .finish_non_exhaustive()
    }
}

impl MenuPopup {
    /// Whether a menu is open.
    #[must_use]
    pub fn is_open(&self) -> bool {
        !self.levels.is_empty()
    }

    /// Number of open levels (menu plus submenus).
    #[must_use]
    pub fn depth(&self) -> usize {
        self.levels.len()
    }

    /// The highlighted item of each open level.
    #[must_use]
    pub fn highlighted(&self) -> Vec<Option<usize>> {
        self.levels.iter().map(|l| l.highlighted).collect()
    }

    /// The rect of each open level, in window coordinates.
    #[must_use]
    pub fn rects(&self) -> Vec<Rect> {
        self.levels.iter().map(|l| l.rect).collect()
    }

    /// Semantics of the deepest level: `Menu` with item parts.
    #[must_use]
    pub fn semantics(&self) -> Option<Semantics> {
        let l = self.levels.last()?;
        Some(level_semantics(l))
    }
}

/// The popup of `env` (created on first use).
fn popup_view(env: &Env, app: &mut App) -> View<MenuPopup> {
    if let Some(v) = env.menu_popup() {
        return v;
    }
    let v = app.new_view(MenuPopup {
        env: env.clone(),
        levels: Vec::new(),
        closing: Vec::new(),
        blinks: false,
        scrolls: Vec::new(),
        intent: None,
        keyboard: false,
        restore: None,
        bar: None,
    });
    env.set_menu_popup(v);
    v
}

/// Open `menu` at `anchor`; it takes keyboard focus (returned on close)
/// and fades in. Replaces any open menu.
pub fn open_menu(env: &Env, app: &mut App, menu: Menu, anchor: MenuAnchor) -> View<MenuPopup> {
    open_with(env, app, Rc::new(menu), anchor, None, Take::Focus)
}

/// Open `menu` at `anchor` for a pointer that rests there. Nobody asked for
/// it, so the keyboard stays where it is: typing goes on there and closes the
/// menu, and Escape only closes it. A press in it gives it the keyboard.
pub fn open_menu_on_rest(
    env: &Env,
    app: &mut App,
    menu: Menu,
    anchor: MenuAnchor,
) -> View<MenuPopup> {
    open_with(env, app, Rc::new(menu), anchor, None, Take::Nothing)
}

/// What of the keyboard a menu takes as it opens.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Take {
    /// Nothing: the pointer opened it by resting.
    Nothing,
    /// The focus.
    Focus,
    /// The focus, with the first item highlighted.
    FirstItem,
}

/// Open `menu` at `anchor` for the keyboard: its first enabled item is
/// highlighted and it appears at once, without the fade.
pub fn open_menu_by_keyboard(
    env: &Env,
    app: &mut App,
    menu: Menu,
    anchor: MenuAnchor,
) -> View<MenuPopup> {
    open_with(env, app, Rc::new(menu), anchor, None, Take::FirstItem)
}

pub(super) fn open_with(
    env: &Env,
    app: &mut App,
    menu: Rc<Menu>,
    anchor: MenuAnchor,
    bar: Option<(View<MenuBar>, usize)>,
    take: Take,
) -> View<MenuPopup> {
    let view = popup_view(env, app);
    let mut level = new_level(
        env,
        app,
        menu,
        |size, vp| anchor.place(size, vp),
        None,
        take == Take::FirstItem,
    );
    // A bar's menu is there with the press, and changes with the title.
    level.appearing &= bar.is_none();
    app.stop_animation(view.id(), "blink");
    let was_open = view.read(app).is_open();
    let focused = app.focused();
    let restore_prev = view.read(app).restore;
    view.update(app, |p, cx| {
        p.levels = vec![level];
        p.closing.clear();
        p.blinks = false;
        p.intent = None;
        p.bar = bar;
        // Keep the original focus when switching between open menus.
        p.restore = if was_open { restore_prev } else { focused };
        p.keyboard = take != Take::Nothing || (was_open && p.keyboard);
        ensure_scroll(p, cx, view, 0);
        cx.notify();
    });
    reset_scroll(view, app, 0);
    let build: PopupBuilder = Rc::new(move |_, _| vec![Element::view(&view).key(POPUP_KEY)]);
    let dismiss: Dismiss = {
        let env = env.clone();
        Rc::new(move |app| close_menu(&env, app))
    };
    let kind = OverlayKind::Popup(build, dismiss);
    env.show_overlay(app, OverlayKey::Popup(view.id()), kind);
    if take != Take::Nothing
        && let Some(id) = env.overlay_child(app, POPUP_KEY)
    {
        env.focus(app, id);
    }
    view
}

/// A key on its way down to something else than the open menu: the menu is in
/// nobody's way and closes, which is all Escape does. A modifier says nothing
/// yet (the menu may be showing the keys to press with it).
pub(crate) fn key_elsewhere(env: &Env, cx: &mut EventCx<'_>, ev: &KeyEvent) {
    let elsewhere = env.menu_popup().is_some_and(|view| {
        let menu = view.read(cx);
        menu.is_open() && !menu.keyboard
    });
    if !elsewhere || !ev.pressed || ev.key == Key::Unnamed {
        return;
    }
    close_menu(env, cx);
    if ev.key == Key::Named(NamedKey::Escape) {
        cx.stop_propagation();
    }
}

/// Close every level; the keyboard goes back to where it was.
pub fn close_menu(env: &Env, app: &mut App) {
    close(env, app, None);
}

/// Close every level, for the choice of item `chosen` (its level and index)
/// if it is for one.
fn close(env: &Env, app: &mut App, chosen: Option<(usize, usize)>) {
    let Some(view) = env.menu_popup() else {
        return;
    };
    if !view.read(app).is_open() {
        return;
    }
    let (had_keyboard, restore, bar) = view.update(app, |p, cx| {
        // The levels stay, inert, while they fade out.
        p.closing = std::mem::take(&mut p.levels);
        for l in &mut p.closing {
            l.appearing = false;
        }
        p.intent = None;
        cx.notify();
        let had_keyboard = std::mem::take(&mut p.keyboard);
        (had_keyboard, p.restore.take(), p.bar.take())
    });
    match chosen {
        Some(item) if bar.is_some() && !app.motion().reduce_motion(None) => {
            blink(env, app, view, item);
        }
        _ => env.leave_overlay(app, OverlayKey::Popup(view.id())),
    }
    if let Some((bar, _)) = bar {
        bar.update(app, |b, cx| {
            b.open = None;
            cx.notify();
        });
    }
    if had_keyboard {
        env.give_back(app, restore);
    }
}

/// Blink the chosen item of the closed menu once, and then let it fade.
fn blink(env: &Env, app: &mut App, view: View<MenuPopup>, (level, index): (usize, usize)) {
    let show = move |app: &mut App, lit: bool| {
        view.update(app, |p, cx| {
            let new = lit.then_some(index);
            if let Some(l) = p.closing.get_mut(level)
                && l.highlighted != new
            {
                l.highlighted = new;
                cx.notify();
            }
        });
    };
    view.update(app, |p, _| p.blinks = true);
    show(app, false);
    let (env, mut time) = (env.clone(), 0.0);
    app.animate(view.id(), "blink", move |app, dt| {
        time += dt.max(0.0);
        if time < 2.0 * BLINK {
            show(app, time >= BLINK);
            return true;
        }
        view.update(app, |p, cx| {
            p.blinks = false;
            cx.notify();
        });
        env.leave_overlay(app, OverlayKey::Popup(view.id()));
        false
    });
}

pub(super) fn choose(view: View<MenuPopup>, app: &mut App, level: usize, index: usize) {
    let (env, entry, item_rect) = {
        let p = view.read(app);
        let Some(l) = p.levels.get(level) else {
            return;
        };
        let Some(e) = l.menu.entries.get(index) else {
            return;
        };
        let Some(r) = p.item_rect(app, level, index) else {
            return;
        };
        (p.env.clone(), e.clone(), r)
    };
    match entry {
        MenuEntry::Separator => {}
        MenuEntry::Submenu { disabled: true, .. } => {}
        MenuEntry::Item(MenuItem { disabled: true, .. }) => {}
        MenuEntry::Submenu { menu, .. } => {
            open_submenu(view, app, level, index, item_rect, menu, true);
        }
        MenuEntry::Item(item) => {
            close(&env, app, Some((level, index)));
            if let Some(f) = &item.on_select {
                f(app);
            }
            if let Some(a) = &item.action {
                app.dispatch_action(a);
            }
        }
    }
}

fn open_submenu(
    view: View<MenuPopup>,
    app: &mut App,
    level: usize,
    index: usize,
    item: Rect,
    menu: Rc<Menu>,
    keyboard: bool,
) {
    let env = view.read(app).env.clone();
    let mut sub = new_level(
        &env,
        app,
        menu,
        |size, vp| place_submenu(item, size, vp),
        Some(index),
        keyboard,
    );
    view.update(app, |p, cx| {
        sub.appearing &= p.bar.is_none();
        p.levels.truncate(level + 1);
        if let Some(l) = p.levels.get_mut(level) {
            l.highlighted = Some(index);
        }
        p.levels.push(sub);
        p.intent = None;
        ensure_scroll(p, cx, view, level + 1);
        cx.notify();
    });
    reset_scroll(view, app, level + 1);
}

/// Make sure level `li` has its scroll view.
fn ensure_scroll(p: &mut MenuPopup, app: &mut App, view: View<MenuPopup>, li: usize) {
    while p.scrolls.len() <= li {
        let at = p.scrolls.len();
        let sv = ScrollView::new(&p.env, move |app, _| level_content(view, app, at))
            .focusable(false)
            .name(format!("menu-scroll-{at}"));
        let sv = app.new_view(sv);
        p.scrolls.push(sv);
    }
}

/// Scroll a newly opened level `li` back to its top.
fn reset_scroll(view: View<MenuPopup>, app: &mut App, li: usize) {
    let sv = {
        let p = view.read(app);
        match (p.levels.get(li), p.scrolls.get(li)) {
            (Some(l), Some(sv)) if l.scrolls => *sv,
            _ => return,
        }
    };
    ScrollView::jump_to(sv, app, Vec2::ZERO);
}

/// The scrolled content of level `li` (the scroll view's builder).
fn level_content(view: View<MenuPopup>, app: &App, li: usize) -> Element {
    let p = view.read(app);
    let (levels, inert) = p.shown();
    let rows = levels
        .get(li)
        .map(|l| level_rows(view, app, l, li, inert))
        .unwrap_or_default();
    div().flex_col().w_full().children(rows)
}

impl MenuPopup {
    /// The levels on screen: the open ones, or a closed menu's while it
    /// fades out (then inert).
    fn shown(&self) -> (&[Level], bool) {
        if self.levels.is_empty() {
            (&self.closing, true)
        } else {
            (&self.levels, false)
        }
    }

    /// The deepest level at `at`, and its item there.
    fn under(&self, app: &App, at: Point) -> Option<(usize, Option<usize>)> {
        let li = self.levels.iter().rposition(|l| l.rect.contains(at))?;
        let on = |i: &usize| self.item_rect(app, li, *i).is_some_and(|r| r.contains(at));
        Some((li, (0..self.levels[li].menu.entries.len()).find(on)))
    }

    /// Item `i` of level `li` in window coordinates, after scrolling.
    fn item_rect(&self, app: &App, li: usize, i: usize) -> Option<Rect> {
        let l = self.levels.get(li)?;
        let theme = app.theme();
        let offset = match (l.scrolls, self.scrolls.get(li)) {
            (true, Some(sv)) => sv.read(app).offset().y,
            _ => 0.0,
        };
        let h = l.menu.entries.get(i).map_or(0.0, |e| row_height(e, theme));
        Some(Rect::new(
            l.rect.x + PAD,
            l.rect.y + PAD + row_top(&l.menu, i, theme) - offset,
            l.rect.width - 2.0 * PAD,
            h,
        ))
    }
}

impl Render for MenuPopup {
    fn render(&mut self, cx: &mut ViewContext<'_, Self>) -> Element {
        let view = cx.view();
        let theme = cx.theme().clone();
        let vp = cx.viewport();

        // Hover intent: open or switch submenus after the delay.
        if let Some(mut it) = self.intent {
            it.elapsed += cx.frame_delta();
            if it.elapsed >= SUBMENU_DELAY {
                self.intent = None;
                let level = self.levels.get(it.level).cloned();
                let item = self.item_rect(cx, it.level, it.index);
                if let (Some(l), Some(item)) =
                    (level.filter(|l| l.highlighted == Some(it.index)), item)
                {
                    self.levels.truncate(it.level + 1);
                    if let Some(MenuEntry::Submenu {
                        menu,
                        disabled: false,
                        ..
                    }) = l.menu.entries.get(it.index)
                    {
                        let mut sub = new_level(
                            &self.env,
                            cx,
                            menu.clone(),
                            |size, vp| place_submenu(item, size, vp),
                            Some(it.index),
                            false,
                        );
                        sub.appearing &= self.bar.is_none();
                        let scrolls = sub.scrolls;
                        self.levels.push(sub);
                        let li = self.levels.len() - 1;
                        ensure_scroll(self, cx, view, li);
                        if scrolls && let Some(sv) = self.scrolls.get(li).copied() {
                            ScrollView::jump_to(sv, cx, Vec2::ZERO);
                        }
                    }
                }
                cx.notify();
            } else {
                self.intent = Some(it);
                cx.notify();
            }
        }

        let inert = self.levels.is_empty();
        let blinks = self.blinks;
        let mut root = div()
            .name("menu-popup")
            .absolute(Rect::new(0.0, 0.0, vp.width, vp.height));
        root = if inert {
            // Fading out: nothing here takes input.
            root.hit_test(false)
        } else {
            root.tab_index(-1).focus_scope().key_context("Menu")
        };
        let scrolls = self.scrolls.clone();
        let levels = if inert {
            &mut self.closing
        } else {
            &mut self.levels
        };
        for (li, l) in levels.iter_mut().enumerate() {
            let appearing = std::mem::replace(&mut l.appearing, false);
            if appearing {
                cx.notify();
            }
            let mut level = div()
                .key(format!("level-{li}"))
                .absolute(l.rect)
                .flex_col()
                .p(PAD)
                .rounded(theme.tokens.radii.sm + 2.0)
                .material(Material::Glass)
                .opacity(if appearing || (inert && !blinks) {
                    0.0
                } else {
                    1.0
                })
                .transition(MotionClass::Standard);
            level = if inert {
                level.hit_test(false)
            } else {
                level
                    .name(format!("menu-level-{li}"))
                    .on_pointer_down(|_, cx| cx.stop_propagation())
                    .semantics(|s| s.role(CoreRole::Menu))
            };
            level = match scrolls.get(li).filter(|_| l.scrolls) {
                Some(sv) => level.child(Element::view(sv).key("scroll")),
                None => level.children(level_rows(view, cx, l, li, inert)),
            };
            root = root.child(level);
        }
        if inert {
            return root;
        }
        let env = self.env.clone();
        let env2 = env.clone();
        root.on_pointer_down(move |ev, cx| {
            // A press outside every level.
            let (bar, pos) = (view.read(cx).bar, ev.position);
            if let Some((bar, at)) = bar
                && let Some(i) = bar.read(cx).title_at(cx, pos)
            {
                if i == at {
                    close_menu(&env, cx);
                } else {
                    MenuBar::open_index(bar, cx, i, false);
                }
            } else {
                close_menu(&env, cx);
            }
            cx.stop_propagation();
        })
        // A press in it, wherever: it is used now, and the press focused it.
        .on_pointer(PointerFilter::Down, Phase::Capture, move |_, cx| {
            view.update(cx, |p, _| p.keyboard = true);
        })
        .on_pointer_move(move |ev, cx| {
            if cx.target() != cx.element_id() {
                return;
            }
            point_off(view, cx, ev.position);
        })
        .on_action(actions::NEXT, move |cx| {
            step(view, cx, |e, h| style::step_enabled(e, h, 1, true));
        })
        .on_action(actions::PREV, move |cx| {
            step(view, cx, |e, h| style::step_enabled(e, h, -1, true));
        })
        .on_action(actions::FIRST, move |cx| {
            step(view, cx, |e, _| style::edge_enabled(e, 1));
        })
        .on_action(actions::LAST, move |cx| {
            step(view, cx, |e, _| style::edge_enabled(e, -1));
        })
        .on_action(actions::MENU_RIGHT, move |cx| key_right(view, cx))
        .on_action(actions::MENU_LEFT, move |cx| key_left(view, cx))
        .on_action(core::ACTIVATE, move |cx| {
            let (level, hl) = {
                let p = view.read(cx);
                (
                    p.levels.len().saturating_sub(1),
                    p.levels.last().and_then(|l| l.highlighted),
                )
            };
            if let Some(i) = hl {
                choose(view, cx, level, i);
            }
        })
        .on_action(core::CANCEL, move |cx| key_escape(view, cx))
        .on_action(core::FOCUS_NEXT, move |cx| close_menu(&env2, cx))
        .on_action(core::FOCUS_PREV, move |cx| {
            let env = view.read(cx).env.clone();
            close_menu(&env, cx);
        })
        .on_text_input(move |t, cx| type_ahead(view, cx, t))
    }
}
