// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: MPL-2.0

//! A tree of panes: an area split in two, each half a pane or split again.
//!
//! A split holds the first half's share of the space left after the gap,
//! so panes keep their proportions when the area is resized. Minimum sizes
//! come from the panes and bound every split above them. The tree holds no
//! rectangles: flexbox lays it out (`grow` = share, `basis` = 0, minimum =
//! [`SplitNode::min_size`]) with the same result as
//! [`SplitTree::effective_share`].

use crate::geometry::Size;

/// Which way a split divides its area.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SplitAxis {
    /// Side by side: the first on the left.
    Row,
    /// Stacked: the first on top.
    Column,
}

impl SplitAxis {
    /// The part of `size` the axis divides.
    #[must_use]
    pub fn of(self, size: Size) -> f32 {
        match self {
            SplitAxis::Row => size.width,
            SplitAxis::Column => size.height,
        }
    }
}

/// Names one split of a [`SplitTree`], in reading order from 0.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SplitId(pub usize);

/// A pane, or two parts of an area.
#[derive(Clone, Debug, PartialEq)]
pub enum SplitNode<L> {
    /// A pane.
    Leaf {
        /// What the pane is.
        value: L,
        /// The smallest it may be.
        min: Size,
    },
    /// Two parts.
    Split(Box<SplitBranch<L>>),
}

/// The two parts of a split.
#[derive(Clone, Debug, PartialEq)]
pub struct SplitBranch<L> {
    /// Its name in the tree.
    pub id: SplitId,
    /// Which way it divides.
    pub axis: SplitAxis,
    /// The first part's share, 0 to 1.
    pub share: f32,
    /// The share it was made with.
    pub initial: f32,
    /// Left or top.
    pub first: SplitNode<L>,
    /// Right or bottom.
    pub second: SplitNode<L>,
}

fn clean(share: f32) -> f32 {
    if share.is_finite() {
        share.clamp(0.0, 1.0)
    } else {
        0.5
    }
}

impl<L> SplitNode<L> {
    /// A pane no smaller than `min`.
    #[must_use]
    pub fn leaf(value: L, min: Size) -> Self {
        SplitNode::Leaf { value, min }
    }

    /// Two parts side by side; `share` is the left one's.
    #[must_use]
    pub fn row(share: f32, left: Self, right: Self) -> Self {
        Self::split(SplitAxis::Row, share, left, right)
    }

    /// Two parts stacked; `share` is the top one's.
    #[must_use]
    pub fn column(share: f32, top: Self, bottom: Self) -> Self {
        Self::split(SplitAxis::Column, share, top, bottom)
    }

    fn split(axis: SplitAxis, share: f32, first: Self, second: Self) -> Self {
        let share = clean(share);
        SplitNode::Split(Box::new(SplitBranch {
            id: SplitId(0),
            axis,
            share,
            initial: share,
            first,
            second,
        }))
    }

    /// The smallest size at which every pane has its minimum, with `gap`
    /// between the parts of each split.
    #[must_use]
    pub fn min_size(&self, gap: f32) -> Size {
        match self {
            SplitNode::Leaf { min, .. } => *min,
            SplitNode::Split(s) => {
                let (a, b) = (s.first.min_size(gap), s.second.min_size(gap));
                match s.axis {
                    SplitAxis::Row => Size::new(a.width + gap + b.width, a.height.max(b.height)),
                    SplitAxis::Column => Size::new(a.width.max(b.width), a.height + gap + b.height),
                }
            }
        }
    }

    /// Whether a pane here satisfies `wanted`.
    #[must_use]
    pub fn contains(&self, wanted: &impl Fn(&L) -> bool) -> bool {
        match self {
            SplitNode::Leaf { value, .. } => wanted(value),
            SplitNode::Split(s) => s.first.contains(wanted) || s.second.contains(wanted),
        }
    }

    fn number(&mut self, next: &mut usize) {
        if let SplitNode::Split(s) = self {
            s.id = SplitId(*next);
            *next += 1;
            s.first.number(next);
            s.second.number(next);
        }
    }

    fn find(&self, id: SplitId) -> Option<&SplitBranch<L>> {
        match self {
            SplitNode::Leaf { .. } => None,
            SplitNode::Split(s) if s.id == id => Some(s),
            SplitNode::Split(s) => s.first.find(id).or_else(|| s.second.find(id)),
        }
    }

    fn find_mut(&mut self, id: SplitId) -> Option<&mut SplitBranch<L>> {
        match self {
            SplitNode::Leaf { .. } => None,
            SplitNode::Split(s) => {
                if s.id == id {
                    return Some(s);
                }
                let SplitBranch { first, second, .. } = &mut **s;
                first.find_mut(id).or_else(|| second.find_mut(id))
            }
        }
    }

    fn panes<'a>(&'a self, out: &mut Vec<&'a L>) {
        match self {
            SplitNode::Leaf { value, .. } => out.push(value),
            SplitNode::Split(s) => {
                s.first.panes(out);
                s.second.panes(out);
            }
        }
    }
}

/// Panes in a tree of splits.
#[derive(Clone, Debug, PartialEq)]
pub struct SplitTree<L> {
    root: SplitNode<L>,
}

impl<L> SplitTree<L> {
    /// The tree of `root`, its splits numbered.
    #[must_use]
    pub fn new(mut root: SplitNode<L>) -> Self {
        root.number(&mut 0);
        SplitTree { root }
    }

    /// The top of the tree.
    #[must_use]
    pub fn root(&self) -> &SplitNode<L> {
        &self.root
    }

    /// The panes, in reading order.
    #[must_use]
    pub fn panes(&self) -> Vec<&L> {
        let mut out = Vec::new();
        self.root.panes(&mut out);
        out
    }

    /// A split's stored share.
    #[must_use]
    pub fn share(&self, id: SplitId) -> Option<f32> {
        self.root.find(id).map(|s| s.share)
    }

    /// The share a split shows when its area is `extent` long: the stored
    /// one, held back by the minimums.
    #[must_use]
    pub fn effective_share(&self, id: SplitId, extent: f32, gap: f32) -> Option<f32> {
        let s = self.root.find(id)?;
        Some(held(s, s.share, extent, gap))
    }

    /// Give the first part of `id` the share asked for, as far as the
    /// minimums allow in an area `extent` long. Returns what it got.
    pub fn set_share(&mut self, id: SplitId, share: f32, extent: f32, gap: f32) -> Option<f32> {
        let s = self.root.find_mut(id)?;
        if share.is_finite() {
            s.share = held(s, share, extent, gap);
        }
        Some(s.share)
    }

    /// Back to the share the split was made with.
    pub fn reset(&mut self, id: SplitId) {
        if let Some(s) = self.root.find_mut(id) {
            s.share = s.initial;
        }
    }
}

/// `share` held to the minimums of `s`. Where both cannot have theirs, the
/// first keeps its own.
fn held<L>(s: &SplitBranch<L>, share: f32, extent: f32, gap: f32) -> f32 {
    let free = extent - gap;
    if free <= 0.0 {
        return clean(share);
    }
    let low = s.axis.of(s.first.min_size(gap)) / free;
    let high = 1.0 - s.axis.of(s.second.min_size(gap)) / free;
    clean(share).min(high).max(low).clamp(0.0, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pane(name: &str, w: f32, h: f32) -> SplitNode<&str> {
        SplitNode::leaf(name, Size::new(w, h))
    }

    fn tree() -> SplitTree<&'static str> {
        SplitTree::new(SplitNode::row(
            0.6,
            pane("view", 200.0, 100.0),
            SplitNode::column(0.5, pane("top", 300.0, 80.0), pane("bottom", 250.0, 120.0)),
        ))
    }

    #[test]
    fn minimums_add_along_the_axis_and_take_the_largest_across() {
        assert_eq!(tree().root().min_size(1.0), Size::new(501.0, 201.0));
    }

    #[test]
    fn splits_are_numbered_in_reading_order() {
        let t = tree();
        assert_eq!(t.share(SplitId(0)), Some(0.6));
        assert_eq!(t.share(SplitId(1)), Some(0.5));
        assert_eq!(t.share(SplitId(2)), None);
        assert_eq!(t.panes(), [&"view", &"top", &"bottom"]);
    }

    #[test]
    fn a_share_is_held_to_both_minimums_and_resets() {
        let mut t = tree();
        // 1000 free: the view needs 0.2, the right column 0.3.
        assert_eq!(t.set_share(SplitId(0), 0.05, 1001.0, 1.0), Some(0.2));
        assert_eq!(t.set_share(SplitId(0), 0.95, 1001.0, 1.0), Some(0.7));
        assert_eq!(t.set_share(SplitId(0), f32::NAN, 1001.0, 1.0), Some(0.7));
        t.reset(SplitId(0));
        assert_eq!(t.share(SplitId(0)), Some(0.6));
    }

    #[test]
    fn a_small_area_shows_the_minimums_and_keeps_the_stored_share() {
        let t = tree();
        // 600 free: the right column needs 300, so the view shows a half.
        assert_eq!(t.effective_share(SplitId(0), 601.0, 1.0), Some(0.5));
        assert_eq!(t.share(SplitId(0)), Some(0.6));
        // 400 free, too small for both: the first keeps its minimum.
        assert_eq!(t.effective_share(SplitId(0), 401.0, 1.0), Some(0.5));
        assert_eq!(
            t.effective_share(SplitId(0), 301.0, 1.0),
            Some(200.0 / 300.0)
        );
        assert_eq!(t.effective_share(SplitId(0), 0.0, 1.0), Some(0.6));
    }
}
