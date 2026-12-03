// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: MPL-2.0

//! Livspeil UI layout: where boxes go. Geometry and layout math only; no
//! drawing, no windowing, no theme.
//!
//! # How the parts fit
//!
//! - [`geometry`]: [`Point`], [`Vec2`], [`Size`], [`Rect`], [`Corners`] and
//!   [`Transform2D`], in logical pixels. Every other UI crate uses these.
//! - [`LayoutTree`] is Taffy (flexbox, grid, block) over a retained tree of
//!   [`LayoutNode`]s. The UI core owns one: each element is a node with a
//!   [`Style`] and, for leaves, a [`Measure`] (text is measured through a
//!   [`TextBlock`] the text crate shapes). [`LayoutTree::compute`] brings
//!   the rects up to date and [`LayoutTree::rect`] reads one, relative to
//!   its parent.
//! - [`Dock`] places panels on four sides of a center, with minimum sizes
//!   and draggable [`Splitter`]s; [`SplitTree`] divides an area into panes
//!   that keep their proportions; [`Canvas`] and [`CanvasIndex`] are an
//!   infinite canvas's pan, zoom and viewport culling (the node editor).
//!
//! # Rules it keeps
//!
//! - Only what changed is laid out again. Setters report whether anything
//!   changed, and a node that is absolutely positioned with a definite
//!   size (and fixed padding) is a layout boundary: its contents are laid
//!   out on their own, so moving or resizing it never lays out its
//!   siblings, and a box that only moved is re-placed, not laid out.
//!   [`LayoutStats`] counts what each compute did.
//! - Edges snap to device pixels ([`LayoutTree::set_pixel_scale`]: 1 by
//!   default, 2 on a 2x screen), the same rule layers use, so layout and
//!   layers agree.
//! - Errors are typed ([`LayoutError`]); a stale node is an error, not a
//!   panic.

pub mod canvas;
pub mod dock;
pub mod geometry;
pub mod split;
mod tree;

pub use canvas::{Canvas, CanvasIndex};
pub use dock::{Dock, DockEdge, DockLayout, DockSide, Splitter, SplitterDrag};
pub use geometry::{Corners, Point, Rect, Size, Transform2D, Vec2};
pub use split::{SplitAxis, SplitBranch, SplitId, SplitNode, SplitTree};
pub use taffy;
pub use tree::{
    LayoutError, LayoutNode, LayoutOutcome, LayoutStats, LayoutTree, Measure, Style, TextBlock,
    style,
};
