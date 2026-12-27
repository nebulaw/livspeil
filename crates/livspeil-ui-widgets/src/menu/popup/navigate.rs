// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: MPL-2.0

//! Moving about in the open menus, with the pointer and the keys.

use livspeil_ui_core::{App, View};
use livspeil_ui_layout::{Point, Rect};

use super::{Intent, MenuPopup, SUBMENU_DELAY, choose, close_menu, open_submenu, show};
use crate::menu::MenuEntry;
use crate::menu::bar::MenuBar;
use crate::menu::level::{row_height, row_top};
use crate::scroll::ScrollView;

/// The pointer is over item `index` of `level`. Resting there opens its
/// submenu, or closes another's.
pub(in crate::menu) fn hover(view: View<MenuPopup>, app: &mut App, level: usize, index: usize) {
    let rests = view.update(app, |p, cx| {
        // Moving into a submenu keeps its parent item highlighted.
        if level > 0
            && let Some(parent) = p.levels.get(level).and_then(|l| l.parent)
            && let Some(up) = p.levels.get_mut(level - 1)
        {
            up.highlighted = Some(parent);
        }
        let Some(l) = p.levels.get_mut(level) else {
            return false;
        };
        let enabled = l.menu.entries.get(index).is_some_and(MenuEntry::enabled);
        let new = enabled.then_some(index);
        let changed = l.highlighted != new;
        l.highlighted = new;
        let is_sub = matches!(l.menu.entries.get(index), Some(MenuEntry::Submenu { .. }));
        let open_child = p.levels.get(level + 1).and_then(|c| c.parent);
        let intent_here = p
            .intent
            .is_some_and(|i| i.level == level && i.index == index);
        if open_child == Some(index) {
            p.intent = None;
        } else if (is_sub && enabled || open_child.is_some()) && !intent_here {
            // Open (or switch away from) a submenu after the hover delay.
            p.intent = Some(Intent {
                level,
                index,
                elapsed: 0.0,
            });
        } else if !is_sub && open_child.is_none() {
            p.intent = None;
        }
        if changed {
            cx.notify();
        }
        p.intent.is_some()
    });
    if rests {
        app.animate(view.id(), "rest", move |app, dt| {
            let due = view.update(app, |p, _| {
                let intent = p.intent.as_mut()?;
                intent.elapsed += dt.max(0.0);
                let due = intent.elapsed >= SUBMENU_DELAY;
                due.then(|| p.intent.take()).flatten()
            });
            if let Some(intent) = due {
                rested(view, app, intent);
            }
            view.read(app).intent.is_some()
        });
    }
}

/// The pointer rested on an item: its submenu opens, or, if it has none, the
/// one of another item closes.
fn rested(view: View<MenuPopup>, app: &mut App, Intent { level, index, .. }: Intent) {
    let submenu = {
        let p = view.read(app);
        match p.levels.get(level) {
            Some(l) if l.highlighted == Some(index) => p.submenu(app, level, l, index),
            _ => return,
        }
    };
    match submenu {
        Some((menu, item)) => open_submenu(view, app, level, index, item, menu, false),
        None => show(view, app, |p, cx| {
            p.levels.truncate(level + 1);
            cx.notify();
        }),
    }
}

/// The pointer is at `at`, on a menu or off them all.
pub(in crate::menu) fn point(view: View<MenuPopup>, app: &mut App, at: Point) {
    match view.read(app).under(app, at) {
        Some((level, Some(index))) => hover(view, app, level, index),
        Some((_, None)) => {}
        None => point_off(view, app, at),
    }
}

/// The pointer is at `at`, off the menus: over another title of the bar it
/// opens that menu, and elsewhere nothing is highlighted in the deepest one.
pub(super) fn point_off(view: View<MenuPopup>, app: &mut App, at: Point) {
    if let Some((bar, open)) = view.read(app).bar
        && let Some(i) = bar.read(app).title_at(app, at)
        && i != open
    {
        MenuBar::open_index(bar, app, i, false);
        return;
    }
    view.update(app, |p, cx| {
        if let Some(l) = p.levels.last_mut()
            && l.highlighted.take().is_some()
        {
            p.intent = None;
            cx.notify();
        }
    });
}

/// The press that opened a bar's menu ended at `at`. On the item that is lit
/// it chooses that; on another, which has just come there, nothing; on the
/// title the menu stays, for a click; elsewhere it closes and nothing is done.
pub(in crate::menu) fn let_go(view: View<MenuPopup>, app: &mut App, at: Point) {
    let (env, bar, under) = {
        let p = view.read(app);
        let under = p.under(app, at).map(|(level, index)| {
            let lit = p.levels[level].highlighted;
            (level, index.filter(|i| Some(*i) == lit))
        });
        (p.env.clone(), p.bar, under)
    };
    match under {
        Some((level, Some(index))) => choose(view, app, level, index),
        Some((_, None)) => {}
        None if bar.is_some_and(|(bar, _)| bar.read(app).title_at(app, at).is_some()) => {}
        None => close_menu(&env, app),
    }
}

pub(super) fn step(
    view: View<MenuPopup>,
    app: &mut App,
    f: impl FnOnce(&[bool], Option<usize>) -> Option<usize>,
) {
    view.update(app, |p, cx| {
        p.intent = None;
        if let Some(l) = p.levels.last_mut() {
            let enabled = l.menu.enabled();
            if let Some(i) = f(&enabled, l.highlighted) {
                l.highlighted = Some(i);
                cx.notify();
            }
        }
    });
    reveal(view, app);
}

pub(super) fn key_right(view: View<MenuPopup>, app: &mut App) {
    let (level, hl, entry, bar) = {
        let p = view.read(app);
        let Some(l) = p.levels.last() else { return };
        let hl = l.highlighted;
        (
            p.levels.len() - 1,
            hl,
            hl.and_then(|i| l.menu.entries.get(i).cloned()),
            p.bar,
        )
    };
    if let (
        Some(i),
        Some(MenuEntry::Submenu {
            disabled: false, ..
        }),
    ) = (hl, &entry)
    {
        choose(view, app, level, i);
    } else if let Some((bar, at)) = bar {
        MenuBar::open_index(bar, app, at + 1, true);
    }
}

pub(super) fn key_left(view: View<MenuPopup>, app: &mut App) {
    let (depth, bar) = {
        let p = view.read(app);
        (p.levels.len(), p.bar)
    };
    if depth > 1 {
        show(view, app, |p, cx| {
            p.levels.pop();
            p.intent = None;
            cx.notify();
        });
    } else if let Some((bar, at)) = bar {
        let n = bar.read(app).menus.len();
        MenuBar::open_index(bar, app, (at + n - 1) % n.max(1), true);
    }
}

pub(super) fn key_escape(view: View<MenuPopup>, app: &mut App) {
    let (depth, env) = {
        let p = view.read(app);
        (p.levels.len(), p.env.clone())
    };
    if depth > 1 {
        show(view, app, |p, cx| {
            p.levels.pop();
            p.intent = None;
            cx.notify();
        });
    } else {
        close_menu(&env, app);
    }
}

pub(super) fn type_ahead(view: View<MenuPopup>, app: &mut App, t: &str) {
    let Some(c) = t.chars().next() else { return };
    step(view, app, |_, _| None); // clears a pending intent
    view.update(app, |p, cx| {
        let Some(l) = p.levels.last_mut() else { return };
        let n = l.menu.entries.len();
        let start = l.highlighted.map_or(0, |h| h + 1);
        let hit = (0..n).map(|k| (start + k) % n.max(1)).find(|&i| {
            let e = &l.menu.entries[i];
            e.enabled()
                && e.label()
                    .chars()
                    .next()
                    .is_some_and(|f| f.to_lowercase().eq(c.to_lowercase()))
        });
        if let Some(i) = hit {
            l.highlighted = Some(i);
            cx.notify();
        }
    });
    reveal(view, app);
}

/// Scroll the deepest level so its highlighted row is in view.
fn reveal(view: View<MenuPopup>, app: &mut App) {
    let (sv, rect) = {
        let p = view.read(app);
        let Some(li) = p.levels.len().checked_sub(1) else {
            return;
        };
        let l = &p.levels[li];
        let (Some(i), Some(sv), true) = (l.highlighted, p.scrolls.get(li), l.scrolls) else {
            return;
        };
        let theme = app.theme();
        let h = l.menu.entries.get(i).map_or(0.0, |e| row_height(e, theme));
        (
            *sv,
            Rect::new(0.0, row_top(&l.menu, i, theme), l.rect.width, h),
        )
    };
    ScrollView::jump_into_view(sv, app, rect);
}
