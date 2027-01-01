// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: MPL-2.0

//! One open menu of a popup, the menu itself or a submenu: its size, its rows
//! and what it says to assistive technology.

use std::rc::Rc;

use livspeil_ui_core::{App, Element, Role as CoreRole, SharedString, View, div, icon, text};
use livspeil_ui_layout::{Rect, Vec2};
use livspeil_ui_text::{LayoutOptions, TextLayout};
use livspeil_ui_theme::Theme;

use super::place::{MARGIN, Place};
use super::popup::{MenuPopup, choose, hover};
use super::{Menu, MenuEntry, MenuItem, shortcut_for_as};
use crate::env::Env;
use crate::semantics::{Role, SemanticAction, Semantics};
use crate::style::{self, metrics};

/// Padding inside a menu.
pub(super) const PAD: f32 = 4.0;
/// Height of a separator row.
const SEPARATOR: f32 = 9.0;
/// Width of the mark (check or icon) and submenu-arrow columns.
const MARK: f32 = 14.0;
/// Gap between label and shortcut.
const SHORTCUT_GAP: f32 = 24.0;

fn item_height(theme: &Theme) -> f32 {
    (metrics(theme).height - 4.0).max(22.0)
}

pub(super) fn row_height(e: &MenuEntry, theme: &Theme) -> f32 {
    match e {
        MenuEntry::Separator => SEPARATOR,
        _ => item_height(theme),
    }
}

/// Size of a menu (text measured with `env`'s fonts).
fn menu_size(env: &Env, app: &App, menu: &Menu) -> Vec2 {
    let theme = app.theme();
    let m = metrics(theme);
    let mut fonts = env.fonts();
    let style = style::ui_text_style(theme, m.font, 400.0);
    let measure = |s: &str, fonts: &mut livspeil_ui_text::FontSystem| {
        TextLayout::new(fonts, s, &style, LayoutOptions::default())
            .width()
            .ceil()
    };
    let mut label_w = 0.0_f32;
    let mut short_w = 0.0_f32;
    let mut h = 2.0 * PAD;
    for e in &menu.entries {
        h += row_height(e, theme);
        label_w = label_w.max(measure(e.label(), &mut fonts));
        if let MenuEntry::Item(i) = e
            && let Some(s) = shortcut_text(app, i)
        {
            short_w = short_w.max(measure(&s, &mut fonts));
        }
    }
    let shortcut = if short_w > 0.0 {
        SHORTCUT_GAP + short_w
    } else {
        0.0
    };
    let w = 2.0 * PAD + 2.0 * (m.pad_x - PAD).max(4.0) + 2.0 * (MARK + 4.0) + label_w + shortcut;
    Vec2::new(w.max(140.0).ceil(), h)
}

fn shortcut_text(app: &App, i: &MenuItem) -> Option<String> {
    i.shortcut.as_deref().map(str::to_owned).or_else(|| {
        i.action
            .as_deref()
            .and_then(|a| shortcut_for_as(app.keymap(), a, app.key_labels()))
    })
}

#[derive(Clone, Debug)]
pub(super) struct Level {
    pub(super) menu: Rc<Menu>,
    pub(super) place: Place,
    pub(super) rect: Rect,
    pub(super) highlighted: Option<usize>,
    /// The keyboard opened it before it had an item to highlight.
    first: bool,
    /// The item of the parent level that opened it.
    pub(super) parent: Option<usize>,
    pub(super) appearing: bool,
    /// Taller than the window allows: capped, its rows scroll.
    pub(super) scrolls: bool,
}

/// The top of row `i` below the first row.
pub(super) fn row_top(menu: &Menu, i: usize, theme: &Theme) -> f32 {
    menu.entries
        .iter()
        .take(i)
        .map(|e| row_height(e, theme))
        .sum()
}

impl Level {
    /// `menu`, just opened: at its natural size, or, when it is taller than
    /// the window minus its margins, capped to that and scrolling. One opened
    /// by `keyboard` has its first item highlighted and does not fade in.
    pub(super) fn new(
        env: &Env,
        app: &App,
        menu: Rc<Menu>,
        place: Place,
        parent: Option<usize>,
        keyboard: bool,
    ) -> Level {
        let (rect, scrolls) = fit(env, app, &menu, place);
        let mut level = Level {
            menu,
            place,
            rect,
            highlighted: None,
            first: keyboard,
            parent,
            appearing: !keyboard,
            scrolls,
        };
        level.take_first();
        level
    }

    /// The same level with what is in it now, and your place in it.
    pub(super) fn changed(
        &self,
        env: &Env,
        app: &App,
        menu: Rc<Menu>,
        place: Place,
        parent: Option<usize>,
    ) -> Level {
        let (rect, scrolls) = fit(env, app, &menu, place);
        let mut level = Level {
            highlighted: self
                .row_now(self.highlighted, &menu)
                .filter(|i| menu.entries[*i].enabled()),
            menu,
            place,
            rect,
            first: self.first,
            parent,
            appearing: self.appearing,
            scrolls,
        };
        level.take_first();
        level
    }

    /// Where row `i` is in `menu`, a later state of this level's.
    pub(super) fn row_now(&self, i: Option<usize>, menu: &Menu) -> Option<usize> {
        menu.find(self.menu.entries.get(i?)?, i?)
    }

    /// Nothing is in it (yet), and nothing of it is seen.
    pub(super) fn is_empty(&self) -> bool {
        self.menu.entries.is_empty()
    }

    /// Highlight the first item, once there is one.
    fn take_first(&mut self) {
        if self.first && !self.is_empty() {
            self.first = false;
            self.highlighted = style::edge_enabled(&self.menu.enabled(), 1);
        }
    }

    /// Item `i` in window coordinates, with the rows scrolled by `offset`.
    pub(super) fn item_rect(&self, theme: &Theme, i: usize, offset: f32) -> Rect {
        let entry = self.menu.entries.get(i);
        Rect::new(
            self.rect.x + PAD,
            self.rect.y + PAD + row_top(&self.menu, i, theme) - offset,
            self.rect.width - 2.0 * PAD,
            entry.map_or(0.0, |e| row_height(e, theme)),
        )
    }
}

/// Where `menu` is, and whether its rows scroll.
fn fit(env: &Env, app: &App, menu: &Menu, place: Place) -> (Rect, bool) {
    let vp = app.viewport();
    let natural = menu_size(env, app, menu);
    let max_h = (vp.height - 2.0 * MARGIN).max(item_height(app.theme()) + 2.0 * PAD);
    let size = Vec2::new(natural.x, natural.y.min(max_h));
    let rect = place.rect(size, Vec2::new(vp.width, vp.height));
    (rect, natural.y > max_h)
}

pub(super) fn level_semantics(l: &Level) -> Semantics {
    let mut s = Semantics::new(Role::Menu);
    for (i, e) in l.menu.entries.iter().enumerate() {
        let part = match e {
            MenuEntry::Separator => Semantics::new(Role::Separator),
            MenuEntry::Item(it) => {
                let mut p = Semantics::new(if it.checked.is_some() {
                    Role::MenuItemCheckBox
                } else {
                    Role::MenuItem
                })
                .label(&*it.label)
                .interactive(it.disabled, &[SemanticAction::Click])
                .selected(l.highlighted == Some(i));
                p.focusable = false;
                if let Some(c) = it.checked {
                    p = p.toggled(if c {
                        crate::semantics::Toggled::True
                    } else {
                        crate::semantics::Toggled::False
                    });
                }
                p
            }
            MenuEntry::Submenu {
                label, disabled, ..
            } => {
                let mut p = Semantics::new(Role::MenuItem)
                    .label(&**label)
                    .expanded(false)
                    .interactive(*disabled, &[SemanticAction::Expand]);
                p.focusable = false;
                p
            }
        };
        s = s.child(part);
    }
    s
}

/// The rows of level `l` (number `li`). Inert rows (a closing menu
/// fading out) have no names, handlers or semantics.
pub(super) fn level_rows(
    view: View<MenuPopup>,
    app: &App,
    l: &Level,
    li: usize,
    inert: bool,
) -> Vec<Element> {
    let theme = app.theme();
    let m = metrics(theme);
    let c = theme.colors();
    let item_h = item_height(theme);
    let sem = level_semantics(l);
    let mut rows = Vec::with_capacity(l.menu.entries.len());
    for (i, (e, key)) in l.menu.entries.iter().zip(l.menu.keys()).enumerate() {
        let row = match e {
            MenuEntry::Separator => {
                let row = div()
                    .key(key)
                    .h(SEPARATOR)
                    .flex_col()
                    .justify_center()
                    .hit_test(!inert)
                    .child(
                        div()
                            .h(1.0)
                            .bg(style::hairline(theme).with_alpha(0.12))
                            .hit_test(!inert),
                    );
                if inert {
                    row
                } else {
                    row.semantics(|s| s.role(CoreRole::Separator))
                }
            }
            MenuEntry::Item(_) | MenuEntry::Submenu { .. } => {
                let hl = l.highlighted == Some(i);
                let enabled = e.enabled();
                let fg = if enabled {
                    c.text_primary
                } else {
                    c.text_tertiary
                };
                let (check, shortcut, arrow) = match e {
                    MenuEntry::Item(it) => {
                        (it.checked == Some(true), shortcut_text(app, it), false)
                    }
                    _ => (false, None, true),
                };
                let mark = match e {
                    MenuEntry::Item(it) if it.checked.is_none() => it.icon.clone(),
                    _ => None,
                };
                let mark = match mark {
                    Some(name) => icon(name.clone())
                        .name(format!("icon:{name}"))
                        .size(MARK, MARK)
                        .text_color(fg)
                        .hit_test(false),
                    None => text(if check { "✓" } else { "" })
                        .font_size(m.font)
                        .text_color(fg),
                };
                let mut row = div()
                    .key(key)
                    .h(item_h)
                    .px((m.pad_x - PAD).max(4.0))
                    .flex_row()
                    .items_center()
                    .gap(4.0)
                    .rounded(theme.tokens.radii.xs)
                    .bg(if hl {
                        style::row_highlight(theme)
                    } else {
                        style::row_highlight(theme).with_alpha(0.0)
                    })
                    .child(div().key("mark").w(MARK).hit_test(false).child(mark))
                    .child(
                        text(SharedString::from(e.label()))
                            .key("label")
                            .font_size(m.font)
                            .text_color(fg)
                            .hit_test(false)
                            .grow(),
                    );
                if let Some(s) = shortcut {
                    row = row.child(
                        text(s)
                            .key("shortcut")
                            .font_size(m.font)
                            .text_color(if hl && enabled {
                                c.text_secondary
                            } else {
                                c.text_tertiary
                            })
                            .hit_test(false),
                    );
                }
                row = row.child(
                    div().key("arrow").w(MARK).hit_test(false).child(
                        text(if arrow { "›" } else { "" })
                            .font_size(m.font)
                            .text_color(fg),
                    ),
                );
                if inert {
                    row.hit_test(false)
                } else {
                    row = row
                        .name(format!("menuitem:{}", e.label()))
                        .on_pointer_move(move |_, cx| hover(view, cx, li, i));
                    if enabled {
                        row = row.on_click(move |_, cx| choose(view, cx, li, i));
                    }
                    row
                }
            }
        };
        let row = match sem.children.get(i) {
            Some(part) if !inert => part.apply(row),
            _ => row,
        };
        rows.push(row);
    }
    rows
}
