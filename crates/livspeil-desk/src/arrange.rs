// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Where arrangements put a window, and which window lies in a direction:
//! pure geometry over the workspace.

use crate::geometry::{Point, Rect};
use serde::{Deserialize, Serialize};

/// Space between arranged windows, and between them and the workspace's
/// edges.
pub const GAP: f32 = 8.0;

/// A place on the workspace the arrange menu and its keys offer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Arrangement {
    /// The left half.
    LeftHalf,
    /// The right half.
    RightHalf,
    /// The top-left quarter.
    TopLeft,
    /// The top-right quarter.
    TopRight,
    /// The bottom-left quarter.
    BottomLeft,
    /// The bottom-right quarter.
    BottomRight,
    /// The middle, at the window's own size.
    Centre,
}

/// A direction on the workspace.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Direction {
    /// Towards smaller x.
    Left,
    /// Towards larger x.
    Right,
    /// Towards smaller y.
    Up,
    /// Towards larger y.
    Down,
}

impl Direction {
    /// One step of `length` in this direction.
    #[must_use]
    pub fn step(self, length: f32) -> Point {
        match self {
            Direction::Left => Point::new(-length, 0.0),
            Direction::Right => Point::new(length, 0.0),
            Direction::Up => Point::new(0.0, -length),
            Direction::Down => Point::new(0.0, length),
        }
    }
}

/// The rectangle `to` gives a window now at `current` on `area`.
#[must_use]
pub fn place(to: Arrangement, current: Rect, area: Rect) -> Rect {
    let inner = Rect::new(
        area.x + GAP,
        area.y + GAP,
        (area.width - 2.0 * GAP).max(1.0),
        (area.height - 2.0 * GAP).max(1.0),
    );
    let half_w = ((inner.width - GAP) / 2.0).max(1.0);
    let half_h = ((inner.height - GAP) / 2.0).max(1.0);
    let right = inner.x + half_w + GAP;
    let lower = inner.y + half_h + GAP;
    match to {
        Arrangement::LeftHalf => Rect::new(inner.x, inner.y, half_w, inner.height),
        Arrangement::RightHalf => Rect::new(right, inner.y, half_w, inner.height),
        Arrangement::TopLeft => Rect::new(inner.x, inner.y, half_w, half_h),
        Arrangement::TopRight => Rect::new(right, inner.y, half_w, half_h),
        Arrangement::BottomLeft => Rect::new(inner.x, lower, half_w, half_h),
        Arrangement::BottomRight => Rect::new(right, lower, half_w, half_h),
        Arrangement::Centre => area.centre(current.size()),
    }
}

/// Of `candidates`, the one nearest `from` in `direction`: its centre must
/// lie that way, and distance across the direction counts double, so the
/// window straight ahead wins over one at a slant.
#[must_use]
pub fn toward<T: Copy>(
    from: Rect,
    direction: Direction,
    candidates: impl IntoIterator<Item = (T, Rect)>,
) -> Option<T> {
    let centre = |r: Rect| Point::new(r.x + r.width / 2.0, r.y + r.height / 2.0);
    let a = centre(from);
    candidates
        .into_iter()
        .filter_map(|(item, rect)| {
            let b = centre(rect);
            let (along, across) = match direction {
                Direction::Left => (a.x - b.x, (a.y - b.y).abs()),
                Direction::Right => (b.x - a.x, (a.y - b.y).abs()),
                Direction::Up => (a.y - b.y, (a.x - b.x).abs()),
                Direction::Down => (b.y - a.y, (a.x - b.x).abs()),
            };
            (along > 0.0).then_some((item, along + 2.0 * across))
        })
        .min_by(|x, y| x.1.total_cmp(&y.1))
        .map(|(item, _)| item)
}
