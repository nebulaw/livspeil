// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: MPL-2.0

//! Where a menu goes: at the pointer, below a title, beside its item; never
//! off the screen.

use livspeil_ui_layout::{Point, Rect, Vec2};

use super::level::PAD;

/// Margin kept from the window edges.
pub(super) const MARGIN: f32 = 4.0;

/// Where a menu of `size` opens at the pointer `at`: to the right and
/// below, flipped left / up when it would leave the viewport, then clamped
/// into it.
#[must_use]
pub fn place_menu(at: Point, size: Vec2, viewport: Vec2) -> Rect {
    let mut x = at.x;
    if x + size.x > viewport.x - MARGIN && at.x - size.x >= MARGIN {
        x = at.x - size.x;
    }
    let mut y = at.y;
    if y + size.y > viewport.y - MARGIN && at.y - size.y >= MARGIN {
        y = at.y - size.y;
    }
    clamp_rect(Rect::new(x, y, size.x, size.y), viewport)
}

/// Where a menu opens below an anchor (a menu bar title or button): its
/// leading edge on the anchor's, or, when that would run past the right
/// edge of the viewport, its trailing edge on the anchor's (a button near
/// the right edge); above the anchor if there is no room below; clamped.
#[must_use]
pub fn place_below(anchor: Rect, size: Vec2, viewport: Vec2) -> Rect {
    let x = if anchor.x + size.x > viewport.x - MARGIN && anchor.right() - size.x >= MARGIN {
        anchor.right() - size.x
    } else {
        anchor.x
    };
    below_at(anchor, x, size, viewport)
}

/// Where a menu opens below an anchor with its trailing edge on the
/// anchor's ([`MenuAnchor::BelowTrailing`]); above if there is no room
/// below; clamped.
#[must_use]
pub fn place_below_trailing(anchor: Rect, size: Vec2, viewport: Vec2) -> Rect {
    below_at(anchor, anchor.right() - size.x, size, viewport)
}

fn below_at(anchor: Rect, x: f32, size: Vec2, viewport: Vec2) -> Rect {
    let mut y = anchor.bottom();
    if y + size.y > viewport.y - MARGIN && anchor.y - size.y >= MARGIN {
        y = anchor.y - size.y;
    }
    clamp_rect(Rect::new(x, y, size.x, size.y), viewport)
}

/// Where a submenu opens next to its item: to the right (overlapping the
/// parent's padding), else to the left; top item aligned with the parent
/// item; clamped.
#[must_use]
pub fn place_submenu(item: Rect, size: Vec2, viewport: Vec2) -> Rect {
    let mut x = item.right() + PAD;
    if x + size.x > viewport.x - MARGIN && item.x - PAD - size.x >= MARGIN {
        x = item.x - PAD - size.x;
    }
    clamp_rect(Rect::new(x, item.y - PAD, size.x, size.y), viewport)
}

fn clamp_rect(r: Rect, viewport: Vec2) -> Rect {
    let x = r.x.min(viewport.x - MARGIN - r.width).max(MARGIN);
    let y = r.y.min(viewport.y - MARGIN - r.height).max(MARGIN);
    Rect::new(x, y, r.width, r.height)
}

/// Where a menu is opened.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum MenuAnchor {
    /// At a point (context menus).
    Point(Point),
    /// Below a rect (menu bar titles, buttons), leading edges aligned, or
    /// trailing edges when the menu would run past the right edge of the
    /// window ([`place_below`]).
    Below(Rect),
    /// Below a rect with trailing edges aligned (a button at the trailing
    /// end of a toolbar; [`place_below_trailing`]).
    BelowTrailing(Rect),
}

impl MenuAnchor {
    fn place(self, size: Vec2, viewport: Vec2) -> Rect {
        match self {
            MenuAnchor::Point(p) => place_menu(p, size, viewport),
            MenuAnchor::Below(r) => place_below(r, size, viewport),
            MenuAnchor::BelowTrailing(r) => place_below_trailing(r, size, viewport),
        }
    }
}

/// What an open menu is beside, so that it can be placed again.
#[derive(Clone, Copy, Debug)]
pub(super) enum Place {
    /// Where it was opened.
    At(MenuAnchor),
    /// A submenu, beside its item.
    Beside(Rect),
}

impl Place {
    pub(super) fn rect(self, size: Vec2, viewport: Vec2) -> Rect {
        match self {
            Place::At(anchor) => anchor.place(size, viewport),
            Place::Beside(item) => place_submenu(item, size, viewport),
        }
    }
}
