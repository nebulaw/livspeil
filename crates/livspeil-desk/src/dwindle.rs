// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Dwindle tiling, as in Hyprland (desk spec, section 6): a binary tree of
//! splits whose leaves are windows. A new window splits the largest tile
//! that has room for two; a split divides the box it is made in across that
//! box's longer side and keeps that direction, so tiles only grow when their
//! box grows. No split makes a tile smaller than [`limits::MIN_WINDOW`], and
//! no resize moves a split past it.

use crate::desktop::limits::MIN_WINDOW;
use crate::geometry::Rect;
use crate::id::SurfaceId;

/// The smallest share a split gives either side.
const MIN_RATIO: f32 = 0.1;
/// How far below the smallest tile a size may be and still count, for
/// rounding.
const SLACK: f32 = 1e-3;

#[derive(Clone, Debug, PartialEq)]
enum Node {
    Leaf(SurfaceId),
    Split {
        /// Whether the two boxes are side by side (else one above the
        /// other).
        across: bool,
        /// The first child's share of the box, gap left out.
        ratio: f32,
        first: Box<Node>,
        second: Box<Node>,
    },
}

/// There is no tile with room for another beside it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Full;

/// A side of a window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Side {
    Left,
    Right,
    Top,
    Bottom,
}

/// The tiles of one workspace.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Dwindle {
    root: Option<Node>,
}

/// Whether a new split of a box of `rect` puts its boxes side by side
/// (else one above the other): across the longer side.
fn side_by_side(rect: Rect) -> bool {
    rect.width >= rect.height
}

/// The two boxes a split of `rect` at `ratio` makes, `gap` apart, side by
/// side when `across`.
fn halves(rect: Rect, across: bool, ratio: f32, gap: f32) -> (Rect, Rect) {
    if across {
        let w = ((rect.width - gap) * ratio).max(1.0);
        let second = (rect.width - gap - w).max(1.0);
        (
            Rect::new(rect.x, rect.y, w, rect.height),
            Rect::new(rect.x + w + gap, rect.y, second, rect.height),
        )
    } else {
        let h = ((rect.height - gap) * ratio).max(1.0);
        let second = (rect.height - gap - h).max(1.0);
        (
            Rect::new(rect.x, rect.y, rect.width, h),
            Rect::new(rect.x, rect.y + h + gap, rect.width, second),
        )
    }
}

/// Whether a box of `size` is at least the smallest tile.
fn roomy(width: f32, height: f32) -> bool {
    width >= MIN_WINDOW.width - SLACK && height >= MIN_WINDOW.height - SLACK
}

/// Whether a box of `rect` can be split in two tiles.
fn splittable(rect: Rect, gap: f32) -> bool {
    let (a, b) = halves(rect, side_by_side(rect), 0.5, gap);
    roomy(a.width, a.height) && roomy(b.width, b.height)
}

/// The box inside `area` that tiles share, `gap` from its edges.
fn inner(area: Rect, gap: f32) -> Rect {
    Rect::new(
        area.x + gap,
        area.y + gap,
        (area.width - 2.0 * gap).max(1.0),
        (area.height - 2.0 * gap).max(1.0),
    )
}

impl Node {
    fn contains(&self, id: SurfaceId) -> bool {
        match self {
            Node::Leaf(l) => *l == id,
            Node::Split { first, second, .. } => first.contains(id) || second.contains(id),
        }
    }

    /// The smallest box (width, height) that keeps every tile of this node
    /// at least [`MIN_WINDOW`] with its splits as they are.
    fn needs(&self, gap: f32) -> (f32, f32) {
        match self {
            Node::Leaf(_) => (MIN_WINDOW.width, MIN_WINDOW.height),
            Node::Split {
                across,
                ratio,
                first,
                second,
            } => {
                let (a, b) = (first.needs(gap), second.needs(gap));
                let along = |x: f32, y: f32| gap + (x / ratio).max(y / (1.0 - ratio));
                if *across {
                    (along(a.0, b.0), a.1.max(b.1))
                } else {
                    (a.0.max(b.0), along(a.1, b.1))
                }
            }
        }
    }

    /// Replace the leaf `at`, whose box is `rect`, with a split of it and
    /// `new`. Returns whether `at` was found.
    fn split(&mut self, at: SurfaceId, rect: Rect, new: SurfaceId) -> bool {
        match self {
            Node::Leaf(l) if *l == at => {
                *self = Node::Split {
                    across: side_by_side(rect),
                    ratio: 0.5,
                    first: Box::new(Node::Leaf(at)),
                    second: Box::new(Node::Leaf(new)),
                };
                true
            }
            Node::Leaf(_) => false,
            Node::Split { first, second, .. } => {
                first.split(at, rect, new) || second.split(at, rect, new)
            }
        }
    }

    /// This node without the leaf `id`; `None` if nothing is left.
    fn without(self, id: SurfaceId) -> Option<Node> {
        match self {
            Node::Leaf(l) if l == id => None,
            Node::Leaf(_) => Some(self),
            Node::Split {
                across,
                ratio,
                first,
                second,
            } => match (first.without(id), second.without(id)) {
                (Some(a), Some(b)) => Some(Node::Split {
                    across,
                    ratio,
                    first: Box::new(a),
                    second: Box::new(b),
                }),
                (Some(only), None) | (None, Some(only)) => Some(only),
                (None, None) => None,
            },
        }
    }

    fn swap(&mut self, a: SurfaceId, b: SurfaceId) {
        match self {
            Node::Leaf(l) if *l == a => *l = b,
            Node::Leaf(l) if *l == b => *l = a,
            Node::Leaf(_) => {}
            Node::Split { first, second, .. } => {
                first.swap(a, b);
                second.swap(a, b);
            }
        }
    }

    fn layout(&self, rect: Rect, gap: f32, out: &mut Vec<(SurfaceId, Rect)>) {
        match self {
            Node::Leaf(l) => out.push((*l, rect)),
            Node::Split {
                across,
                ratio,
                first,
                second,
            } => {
                let (a, b) = halves(rect, *across, *ratio, gap);
                first.layout(a, gap, out);
                second.layout(b, gap, out);
            }
        }
    }

    /// Move the boundary on `side` of the leaf `id` to `coord`, on the
    /// nearest split that has it, no further than keeps every tile on
    /// both sides at least [`MIN_WINDOW`] (and each side a tenth). Returns
    /// whether `id` is in this node; `done` is set once a split took the
    /// change.
    fn move_side(
        &mut self,
        rect: Rect,
        gap: f32,
        id: SurfaceId,
        side: Side,
        coord: f32,
        done: &mut bool,
    ) -> bool {
        match self {
            Node::Leaf(l) => *l == id,
            Node::Split {
                across,
                ratio,
                first,
                second,
            } => {
                let across = *across;
                let (a, b) = halves(rect, across, *ratio, gap);
                let in_first = first.move_side(a, gap, id, side, coord, done);
                let in_second = !in_first && second.move_side(b, gap, id, side, coord, done);
                if !in_first && !in_second {
                    return false;
                }
                if *done {
                    return true;
                }
                let span = if across { rect.width } else { rect.height } - gap;
                let start = if across { rect.x } else { rect.y };
                let wanted = match (side, across, in_first) {
                    // The first child's far side, or the second's near
                    // side, is this split's boundary.
                    (Side::Right, true, true) | (Side::Bottom, false, true) => {
                        Some((coord - start) / span)
                    }
                    (Side::Left, true, false) | (Side::Top, false, false) => {
                        Some((coord - gap - start) / span)
                    }
                    _ => None,
                };
                if let Some(r) = wanted.filter(|r| r.is_finite()) {
                    let pick = |n: (f32, f32)| if across { n.0 } else { n.1 };
                    let lo = MIN_RATIO.max(pick(first.needs(gap)) / span);
                    let hi = (1.0 - MIN_RATIO).min(1.0 - pick(second.needs(gap)) / span);
                    // With no ratio that keeps both sides large enough (the
                    // area shrank), the split stays.
                    if lo <= hi {
                        *ratio = r.clamp(lo, hi);
                    }
                    *done = true;
                }
                true
            }
        }
    }
}

impl Dwindle {
    /// Whether `id` is tiled here.
    pub(crate) fn contains(&self, id: SurfaceId) -> bool {
        self.root.as_ref().is_some_and(|r| r.contains(id))
    }

    /// Tile `new` on `area`: the first tile takes it all; later ones split
    /// the largest tile that has room for two, and of those of one size the
    /// one `rank` puts highest. Refused when no tile has room (and, for the
    /// first, when the area is smaller than a tile).
    pub(crate) fn insert<R: Ord>(
        &mut self,
        area: Rect,
        gap: f32,
        new: SurfaceId,
        rank: impl Fn(SurfaceId) -> R,
    ) -> Result<(), Full> {
        if self.contains(new) {
            return Ok(());
        }
        if self.root.is_none() {
            let all = inner(area, gap);
            if !roomy(all.width, all.height) {
                return Err(Full);
            }
            self.root = Some(Node::Leaf(new));
            return Ok(());
        }
        // Sizes within a square pixel of each other count as the same.
        let size = |r: Rect| (r.width * r.height).round() as i64;
        let (at, rect) = self
            .layout(area, gap)
            .into_iter()
            .filter(|&(_, r)| splittable(r, gap))
            .max_by_key(|&(id, r)| (size(r), rank(id)))
            .ok_or(Full)?;
        if let Some(root) = &mut self.root {
            root.split(at, rect, new);
        }
        Ok(())
    }

    /// Whether the tiles `new` all fit, inserted in order.
    pub(crate) fn has_room<R: Ord>(
        &self,
        area: Rect,
        gap: f32,
        new: &[SurfaceId],
        rank: impl Fn(SurfaceId) -> R,
    ) -> bool {
        let mut tiles = self.clone();
        new.iter()
            .all(|&id| tiles.insert(area, gap, id, &rank).is_ok())
    }

    /// Untile `id`; its sibling takes the space.
    pub(crate) fn remove(&mut self, id: SurfaceId) {
        if let Some(root) = self.root.take() {
            self.root = root.without(id);
        }
    }

    /// Exchange the tiles of `a` and `b`.
    pub(crate) fn swap(&mut self, a: SurfaceId, b: SurfaceId) {
        if let Some(root) = &mut self.root {
            root.swap(a, b);
        }
    }

    /// Untile everything.
    pub(crate) fn clear(&mut self) {
        self.root = None;
    }

    /// Where each tile goes on `area`, with `gap` around and between them.
    pub(crate) fn layout(&self, area: Rect, gap: f32) -> Vec<(SurfaceId, Rect)> {
        let mut out = Vec::new();
        if let Some(root) = &self.root {
            root.layout(inner(area, gap), gap, &mut out);
        }
        out
    }

    /// Move the `side` of tile `id` to `coord` by moving the split that
    /// makes that side. A side on the workspace's edge has no split and
    /// stays.
    pub(crate) fn move_side(
        &mut self,
        area: Rect,
        gap: f32,
        id: SurfaceId,
        side: Side,
        coord: f32,
    ) {
        if let Some(root) = &mut self.root {
            let mut done = false;
            root.move_side(inner(area, gap), gap, id, side, coord, &mut done);
        }
    }
}
