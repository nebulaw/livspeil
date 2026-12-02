// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Dwindle tiling, as in Hyprland (desk spec, section 6): a binary tree of
//! splits whose leaves are windows. A new window splits the space of the
//! one it opens next to; each split divides its box across its longer side,
//! so the direction follows the box's shape.

use crate::geometry::Rect;
use crate::id::SurfaceId;

/// The smallest share a split gives either side.
const MIN_RATIO: f32 = 0.1;

#[derive(Clone, Debug, PartialEq)]
enum Node {
    Leaf(SurfaceId),
    Split {
        /// The first child's share of the box, gap left out.
        ratio: f32,
        first: Box<Node>,
        second: Box<Node>,
    },
}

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

/// Whether a box of `rect` is split side by side (else one above the
/// other).
fn side_by_side(rect: Rect) -> bool {
    rect.width >= rect.height
}

/// The two boxes a split of `rect` at `ratio` makes, `gap` apart.
fn halves(rect: Rect, ratio: f32, gap: f32) -> (Rect, Rect) {
    if side_by_side(rect) {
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

impl Node {
    fn contains(&self, id: SurfaceId) -> bool {
        match self {
            Node::Leaf(l) => *l == id,
            Node::Split { first, second, .. } => first.contains(id) || second.contains(id),
        }
    }

    fn last_leaf(&self) -> SurfaceId {
        match self {
            Node::Leaf(l) => *l,
            Node::Split { second, .. } => second.last_leaf(),
        }
    }

    /// Replace the leaf `at` with a split of it and `new`. Returns whether
    /// `at` was found.
    fn split(&mut self, at: SurfaceId, new: SurfaceId) -> bool {
        match self {
            Node::Leaf(l) if *l == at => {
                *self = Node::Split {
                    ratio: 0.5,
                    first: Box::new(Node::Leaf(at)),
                    second: Box::new(Node::Leaf(new)),
                };
                true
            }
            Node::Leaf(_) => false,
            Node::Split { first, second, .. } => first.split(at, new) || second.split(at, new),
        }
    }

    /// This node without the leaf `id`; `None` if nothing is left.
    fn without(self, id: SurfaceId) -> Option<Node> {
        match self {
            Node::Leaf(l) if l == id => None,
            Node::Leaf(_) => Some(self),
            Node::Split {
                ratio,
                first,
                second,
            } => match (first.without(id), second.without(id)) {
                (Some(a), Some(b)) => Some(Node::Split {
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
                ratio,
                first,
                second,
            } => {
                let (a, b) = halves(rect, *ratio, gap);
                first.layout(a, gap, out);
                second.layout(b, gap, out);
            }
        }
    }

    /// Move the boundary on `side` of the leaf `id` to `coord`, on the
    /// nearest split that has it. Returns whether `id` is in this node;
    /// `done` is set once a split took the change.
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
                ratio,
                first,
                second,
            } => {
                let (a, b) = halves(rect, *ratio, gap);
                let in_first = first.move_side(a, gap, id, side, coord, done);
                let in_second = !in_first && second.move_side(b, gap, id, side, coord, done);
                if !in_first && !in_second {
                    return false;
                }
                if *done {
                    return true;
                }
                let across = side_by_side(rect);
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
                    *ratio = r.clamp(MIN_RATIO, 1.0 - MIN_RATIO);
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

    /// Tile `new`, splitting `next_to` (or the last tile when `next_to` is
    /// not tiled here).
    pub(crate) fn insert(&mut self, next_to: Option<SurfaceId>, new: SurfaceId) {
        if self.contains(new) {
            return;
        }
        match &mut self.root {
            None => self.root = Some(Node::Leaf(new)),
            Some(root) => {
                let at = next_to
                    .filter(|&t| root.contains(t))
                    .unwrap_or_else(|| root.last_leaf());
                root.split(at, new);
            }
        }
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
            let inner = Rect::new(
                area.x + gap,
                area.y + gap,
                (area.width - 2.0 * gap).max(1.0),
                (area.height - 2.0 * gap).max(1.0),
            );
            root.layout(inner, gap, &mut out);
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
            let inner = Rect::new(
                area.x + gap,
                area.y + gap,
                (area.width - 2.0 * gap).max(1.0),
                (area.height - 2.0 * gap).max(1.0),
            );
            let mut done = false;
            root.move_side(inner, gap, id, side, coord, &mut done);
        }
    }
}
