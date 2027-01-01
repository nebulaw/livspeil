// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: MPL-2.0

//! The menu bar.

use std::fmt;
use std::rc::Rc;

use livspeil_ui_core::{
    App, Element, ElementId, EventCx, MouseButton, PointerKind, Render, SharedString, View,
    ViewContext, actions as core, div, icon, text,
};
use livspeil_ui_layout::{Point, Rect};
use livspeil_ui_text::{LayoutOptions, TextLayout};
use livspeil_ui_theme::Material;

use super::place::Place;
use super::popup::{Take, change, let_go, open_with, point};
use super::{Menu, MenuAnchor, MenuPopup, close_menu};
use crate::env::Env;
use crate::keymap::actions;
use crate::semantics::{Role, SemanticAction, Semantics};
use crate::style::{self, metrics};

/// The space between two titles of a bar, which is the first one's.
const GAP: f32 = 2.0;

/// The first title in words is the app's name.
fn title_weight(i: usize, mark: bool) -> f32 {
    if i == usize::from(mark) { 600.0 } else { 400.0 }
}

fn title_padding(m: &style::Metrics) -> f32 {
    m.pad_x - 2.0
}

/// A horizontal menu bar (Frost) with one title per menu.
///
/// - Titles do not react to the pointer passing over them. Press one to
///   open its menu; while one is open, moving over another title switches
///   to it; pressing the open title closes it.
/// - Or press a title, drag to an item and let go there to choose it; let
///   go off the menu and nothing is done.
/// - A title takes a press over the whole height of the bar.
/// - A menu is there at once. The chosen item blinks once as it closes,
///   while what it does is done already.
/// - F10 (`menu.focus_bar`, via [`crate::WidgetRoot`]) focuses the bar:
///   Left/Right move between titles, Down/Enter/Space open the menu with
///   its first item highlighted, Escape returns focus. Alt+letter opens
///   the menu whose title starts with the letter.
/// - In an open menu, Left/Right at the top level switch to the
///   neighbouring menu.
pub struct MenuBar {
    env: Env,
    pub(super) menus: Vec<(SharedString, Rc<Menu>)>,
    /// The icon and its side drawn in place of the first menu's title.
    mark: Option<(SharedString, f32)>,
    pub(super) open: Option<usize>,
    highlighted: Option<usize>,
    name: Option<SharedString>,
    /// Inside another bar, this high and with this space before the first
    /// title ([`MenuBar::plain`]).
    plain: Option<(f32, f32)>,
    restore: Option<ElementId>,
}

impl fmt::Debug for MenuBar {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MenuBar")
            .field("open", &self.open)
            .field("highlighted", &self.highlighted)
            .finish_non_exhaustive()
    }
}

impl MenuBar {
    /// A menu bar; register it with [`Env::set_menubar`] for F10 and
    /// Alt+letter.
    #[must_use]
    pub fn new(env: &Env) -> Self {
        MenuBar {
            env: env.clone(),
            menus: Vec::new(),
            mark: None,
            open: None,
            highlighted: None,
            name: None,
            plain: None,
            restore: None,
        }
    }

    /// Add a menu.
    #[must_use]
    pub fn menu(mut self, title: impl Into<SharedString>, menu: Menu) -> Self {
        self.menus.push((title.into(), Rc::new(menu)));
        self
    }

    /// Draw the first menu's title as the icon `name`, `side` wide, as macOS
    /// does with its Apple menu. The title still names the menu: for screen
    /// readers, its letter key and its element.
    #[must_use]
    pub fn mark(mut self, name: impl Into<SharedString>, side: f32) -> Self {
        self.mark = Some((name.into(), side));
        self
    }

    /// Element name (default `menubar`).
    #[must_use]
    pub fn name(mut self, n: impl Into<SharedString>) -> Self {
        self.name = Some(n.into());
        self
    }

    /// Part of a bar that is `height` high: no surface of its own, and as
    /// wide as its titles. The `space` before the first one is that title's,
    /// so a press in the corner of the screen is on it.
    #[must_use]
    pub fn plain(mut self, height: f32, space: f32) -> Self {
        self.plain = Some((height, space));
        self
    }

    /// Have these menus from now on. The open one is the one with its title,
    /// and shows what is in it now, or closes when there is none; so does
    /// each submenu, by the words of its item.
    pub fn set_menus(view: View<MenuBar>, app: &mut App, menus: Vec<(SharedString, Menu)>) {
        let menus = menus
            .into_iter()
            .map(|(title, menu)| (title, Rc::new(menu)));
        let popup = MenuBar::popup(view, app);
        let moved = view.update(app, |b, cx| {
            let was = std::mem::replace(&mut b.menus, menus.collect());
            // Two may have the same title: the same menu before another.
            let now = |i: Option<usize>| {
                let (title, menu) = was.get(i?)?;
                let mut all = b.menus.iter();
                let same = all.position(|(t, m)| t == title && m.id() == menu.id());
                same.or_else(|| b.menus.iter().position(|(t, _)| t == title))
            };
            let (open, highlighted) = (now(b.open), now(b.highlighted));
            (b.open, b.highlighted) = (open, highlighted);
            let titles = |menus: &[(SharedString, Rc<Menu>)]| -> Vec<SharedString> {
                menus.iter().map(|(title, _)| title.clone()).collect()
            };
            let (was, now) = (titles(&was), titles(&b.menus));
            if was != now {
                cx.notify();
            }
            open.is_some_and(|i| was.get(..=i) != now.get(..=i))
        });
        let Some(popup) = popup else {
            return;
        };
        MenuBar::show_open(view, app, popup);
        if moved {
            MenuBar::follow_title(view, app);
        }
    }

    /// Replace menu `index` (for example to update check marks after a
    /// choice), also in the open popup. Returns whether `index` exists.
    pub fn replace_menu(view: View<MenuBar>, app: &mut App, index: usize, menu: Menu) -> bool {
        let popup = MenuBar::popup(view, app);
        let there = view.update(app, |b, _| {
            let slot = b.menus.get_mut(index);
            slot.map(|slot| slot.1 = Rc::new(menu)).is_some()
        });
        if let (true, Some(popup)) = (there, popup) {
            MenuBar::show_open(view, app, popup);
        }
        there
    }

    /// Show in `popup` what the open menu is now, or close it when it is gone.
    fn show_open(view: View<MenuBar>, app: &mut App, popup: View<MenuPopup>) {
        let b = view.read(app);
        match b.open {
            Some(i) => {
                let menu = Rc::clone(&b.menus[i].1);
                change(popup, app, menu, None, Some((view, i)));
            }
            None => close_menu(&b.env.clone(), app),
        }
    }

    /// Hang the open menu from where its title is once the titles have been
    /// laid out: the frame after the next.
    fn follow_title(view: View<MenuBar>, app: &mut App) {
        let mut laid_out = false;
        app.animate(view.id(), "follow", move |app, _| {
            if !std::mem::replace(&mut laid_out, true) {
                return true;
            }
            let b = view.read(app);
            if let (Some(i), Some(popup)) = (b.open, MenuBar::popup(view, app))
                && let Some(rect) = b.title_rect(app, i)
            {
                let (menu, place) = (Rc::clone(&b.menus[i].1), Place::At(MenuAnchor::Below(rect)));
                change(popup, app, menu, Some(place), Some((view, i)));
            }
            false
        });
    }

    /// The open menu's index.
    #[must_use]
    pub fn open_menu(&self) -> Option<usize> {
        self.open
    }

    /// The keyboard-highlighted title.
    #[must_use]
    pub fn highlighted(&self) -> Option<usize> {
        self.highlighted
    }

    /// The popup, while it shows a menu of this bar.
    fn popup(view: View<MenuBar>, app: &App) -> Option<View<MenuPopup>> {
        let popup = view.read(app).env.menu_popup()?;
        popup.read(app).is_of(view).then_some(popup)
    }

    /// How wide each of `titles` would be, the first of them at the start of
    /// the bar: to know how many fit.
    #[must_use]
    pub fn title_widths<'a>(
        &self,
        app: &App,
        titles: impl IntoIterator<Item = &'a SharedString>,
    ) -> Vec<f32> {
        let m = metrics(app.theme());
        let mut fonts = self.env.fonts();
        let mut width = |(i, title): (usize, &SharedString)| {
            let shown = match self.mark.as_ref().filter(|_| i == 0) {
                Some((_, side)) => side.ceil(),
                None => {
                    let weight = title_weight(i, self.mark.is_some());
                    let style = style::ui_text_style(app.theme(), m.font, weight);
                    TextLayout::new(&mut fonts, title, &style, LayoutOptions::default())
                        .width()
                        .ceil()
                }
            };
            let space = self.plain.map_or(0.0, |(_, space)| space);
            let before = if i == 0 { space } else { 0.0 };
            before + shown + 2.0 * title_padding(&m) + GAP
        };
        titles.into_iter().enumerate().map(&mut width).collect()
    }

    fn element_name(&self) -> &str {
        self.name.as_deref().unwrap_or("menubar")
    }

    /// Where the menu of title `i` hangs from: as wide as what lights up,
    /// and as high as the bar.
    fn title_rect(&self, app: &App, i: usize) -> Option<Rect> {
        let title = app.find(self.element_name())?.child(&format!("title-{i}"));
        let (all, lit) = (
            app.visual_bounds(title)?,
            app.visual_bounds(title.child("lit"))?,
        );
        Some(Rect::new(lit.x, all.y, lit.width, all.height))
    }

    pub(super) fn title_at(&self, app: &App, p: Point) -> Option<usize> {
        let bar = app.find(self.element_name())?;
        let title = |i: &usize| app.visual_bounds(bar.child(&format!("title-{i}")));
        (0..self.menus.len()).find(|i| title(i).is_some_and(|r| r.contains(p)))
    }

    /// Open menu `i` (wrapping); `keyboard` highlights its first item.
    pub fn open_index(view: View<MenuBar>, app: &mut App, i: usize, keyboard: bool) {
        let (env, menu, rect) = {
            let b = view.read(app);
            let n = b.menus.len();
            if n == 0 {
                return;
            }
            let i = i % n;
            (
                b.env.clone(),
                b.menus[i].1.clone(),
                b.title_rect(app, i).unwrap_or(Rect::ZERO),
            )
        };
        let i = i % view.read(app).menus.len();
        view.update(app, |b, cx| {
            b.open = Some(i);
            b.highlighted = Some(i);
            cx.notify();
        });
        open_with(
            &env,
            app,
            menu,
            MenuAnchor::Below(rect),
            Some((view, i)),
            if keyboard {
                Take::FirstItem
            } else {
                Take::Focus
            },
        );
    }

    /// Focus the bar for keyboard navigation (F10).
    pub fn focus(view: View<MenuBar>, app: &mut App) {
        let (env, name) = {
            let b = view.read(app);
            (b.env.clone(), b.element_name().to_owned())
        };
        close_menu(&env, app);
        let prev = app.focused();
        if let Some(id) = app.find(&name) {
            view.update(app, |b, cx| {
                if prev != Some(id) {
                    b.restore = prev;
                }
                b.highlighted = Some(0);
                cx.notify();
            });
            env.focus(app, id);
        }
    }

    /// Open the menu whose title starts with `c` (Alt+letter); returns
    /// whether one matched. A bar that is not in the tree (registered but
    /// not shown) opens nothing.
    pub fn open_mnemonic(view: View<MenuBar>, app: &mut App, c: char) -> bool {
        if app.find(view.read(app).element_name()).is_none() {
            return false;
        }
        let hit = view.read(app).menus.iter().position(|(t, _)| {
            t.chars()
                .next()
                .is_some_and(|f| f.to_lowercase().eq(c.to_lowercase()))
        });
        if let Some(i) = hit {
            MenuBar::open_index(view, app, i, true);
        }
        hit.is_some()
    }

    /// Semantics: `MenuBar` with a `MenuItem` per title.
    #[must_use]
    pub fn semantics(&self) -> Semantics {
        let mut s = Semantics::new(Role::MenuBar);
        for (i, (t, _)) in self.menus.iter().enumerate() {
            let mut p = Semantics::new(Role::MenuItem)
                .label(&**t)
                .expanded(self.open == Some(i))
                .interactive(false, &[SemanticAction::Expand]);
            p.focusable = false;
            s = s.child(p);
        }
        s
    }
}

impl Render for MenuBar {
    fn render(&mut self, cx: &mut ViewContext<'_, Self>) -> Element {
        let view = cx.view();
        let theme = cx.theme().clone();
        let m = metrics(&theme);
        let c = theme.colors();
        let focused = self.env.is_focused(cx, self.element_name());
        let sem = self.semantics();
        let (height, space) = self.plain.unwrap_or((m.height, 0.0));
        let bar = div()
            .name(self.element_name().to_owned())
            .h(height)
            .flex_row();
        let bar = match self.plain {
            Some(_) => bar,
            None => bar.w_full().px(4.0).material(Material::Frost),
        };
        // Its menus act on what has the focus, which a press leaves there.
        let mut bar = bar.tab_index(-1).keeps_focus().key_context("MenuBar");
        for (i, (title, _)) in self.menus.iter().enumerate() {
            let on = self.open == Some(i) || (focused && self.highlighted == Some(i));
            let lit = div()
                .key("lit")
                .h(height - 6.0)
                .px(title_padding(&m))
                .items_center()
                .rounded(theme.tokens.radii.xs)
                .bg(if on {
                    style::row_highlight(&theme)
                } else {
                    style::row_highlight(&theme).with_alpha(0.0)
                })
                .hit_test(false)
                .child(match self.mark.as_ref().filter(|_| i == 0) {
                    Some((name, side)) => icon(name.clone())
                        .size(*side, *side)
                        .text_color(c.text_primary),
                    None => text(title.clone())
                        .font_size(m.font)
                        .font_weight(title_weight(i, self.mark.is_some()))
                        .text_color(c.text_primary),
                });
            // All of the bar's height is the title's, up to the next one.
            let el = div()
                .key(format!("title-{i}"))
                .name(format!("menubar:{title}"))
                .h_full()
                .flex_row()
                .items_center()
                .child(div().key("space").w(if i == 0 { space } else { 0.0 }))
                .child(lit)
                .child(div().key("gap").w(GAP))
                .on_pointer_down(move |ev, cx| {
                    if ev.kind != PointerKind::Down(MouseButton::Left) {
                        return;
                    }
                    let open = view.read(cx).open;
                    if open == Some(i) {
                        let env = view.read(cx).env.clone();
                        close_menu(&env, cx);
                    } else {
                        MenuBar::open_index(view, cx, i, false);
                    }
                    cx.stop_propagation();
                })
                // The press holds the pointer: it goes on to the menu here.
                .on_pointer_move(move |ev, cx| {
                    if let Some(popup) = MenuBar::popup(view, cx) {
                        point(popup, cx, ev.position);
                    }
                })
                .on_pointer_up(move |ev, cx| {
                    if ev.kind == PointerKind::Up(MouseButton::Left)
                        && let Some(popup) = MenuBar::popup(view, cx)
                    {
                        let_go(popup, cx, ev.position);
                    }
                });
            let el = match sem.children.get(i) {
                Some(p) => p.apply(el),
                None => el,
            };
            bar = bar.child(el);
        }
        let bar = sem.apply(bar);
        let nav = move |dir: isize| {
            move |cx: &mut EventCx<'_>| {
                view.update(cx, |b, vcx| {
                    let n = b.menus.len();
                    if n == 0 {
                        return;
                    }
                    let cur = b.highlighted.unwrap_or(0);
                    #[allow(clippy::cast_possible_wrap)]
                    let next = (cur.cast_signed() + dir).rem_euclid(n.cast_signed());
                    b.highlighted = Some(next.cast_unsigned());
                    vcx.notify();
                });
            }
        };
        let open = move |cx: &mut EventCx<'_>| {
            let i = view.read(cx).highlighted.unwrap_or(0);
            MenuBar::open_index(view, cx, i, true);
        };
        bar.on_action(actions::NEXT, nav(1))
            .on_action(actions::PREV, nav(-1))
            .on_action(actions::OPEN, open)
            .on_action(core::ACTIVATE, open)
            .on_action(core::CANCEL, move |cx| {
                let (env, restore) = view.update(cx, |b, vcx| {
                    b.highlighted = None;
                    vcx.notify();
                    (b.env.clone(), b.restore.take())
                });
                env.give_back(cx, restore);
            })
    }
}
