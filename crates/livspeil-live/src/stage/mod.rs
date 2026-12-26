// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The stage: windows and workspaces on the retained scene (board A58).
//!
//! What happens on the desktop becomes changes to one [`Tree`]
//! ([`changes::Book`]: rules only, no motion and no drawing), and the tree
//! alone knows where everything is seen. A window or a workspace moves in no
//! other way.
//!
//! A window and what its app shows in it are one thing. While the desktop
//! takes a window to another size, the stage asks its app for the sizes on the
//! way ([`Stage::ask`], [`Show::telling`]) and shows the window where the app
//! has drawn for ([`trail::Trail`], D118): a picture is never scaled, and it
//! fills its window.
//!
//! ```text
//! root
//! └── strip                    slides to the workspace that is shown
//!     ├── group (a workspace)  side by side while the strip slides
//!     │   └── window
//!     └── group
//! ```

mod changes;
mod show;
mod strip;
#[cfg(test)]
mod tests;
mod trail;

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use livspeil_desk::{Rect, Size, SurfaceId, WorkspaceId};
use livspeil_ui_compositor::{
    Change, How, MAX_CHANGES, NodeFlags, NodeId, Prop, PropKind, Tree, Velocity,
};
use livspeil_ui_layout::Vec2;
use livspeil_ui_theme::MotionConfig;

pub(crate) use changes::Desk;
use changes::{Book, Moves};
pub(crate) use show::{SharedShow, Show, drive};
use trail::Trail;

/// Lengths less than this apart are the same: nobody sees it, and a length
/// that does not change comes out of a motion that far off.
const SAME: f32 = 0.01;

/// What the app of a window is asked to draw for (D118).
#[derive(Clone, Copy, Debug, PartialEq)]
enum Ask {
    /// The pointer has the window at this size, and more sizes follow.
    ByHand(Size),
    /// The window is where it goes, held, or leaving: this size and no other.
    There(Size),
    /// The desktop takes it to another size: the size of this rect, where the
    /// window is shown when its app has drawn for it.
    OnTheWay(Rect),
    /// The clock has it at rest here, and it is still shown on its way: the
    /// last step.
    Arriving(Rect),
}

/// One way of a window on its way, `length` long from `start`, in whole
/// pixels as a picture is, where it goes to `to_length` from `to_start`: the
/// last pixel is the length it goes to. An edge that is where it goes already
/// stays there, and the other takes what rounding moves.
fn whole_span(start: f32, length: f32, to_start: f32, to_length: f32) -> (f32, f32) {
    let whole = if (length - to_length).abs() < 0.5 {
        to_length
    } else {
        length.round().max(1.0)
    };
    let (end, to_end) = (start + length, to_start + to_length);
    let far_rests = (end - to_end).abs() <= SAME && (start - to_start).abs() > SAME;
    (if far_rests { to_end - whole } else { start }, whole)
}

/// How a window is seen now, in its workspace.
#[derive(Clone, Copy, Debug)]
struct Seen {
    frame: Rect,
    /// About the centre.
    scale: Vec2,
    opacity: f32,
    /// The pointer goes through it.
    inert: bool,
}

/// The scene of the desktop and the rules that write it.
#[derive(Debug, Default)]
pub(crate) struct Stage {
    tree: Tree,
    book: Book,
    moves: Moves,
    /// The settings `tree` and `moves` follow.
    config: MotionConfig,
    /// The time of the last tick.
    now: Duration,
    /// What each window's app was asked on its way to another size, and how
    /// long it takes to draw.
    trails: BTreeMap<NodeId, Trail>,
    /// The windows a trail shows elsewhere since [`Self::take_moved`].
    trailed: BTreeSet<NodeId>,
}

impl Stage {
    /// Follow `config` in every change from now on.
    pub(crate) fn set_motion(&mut self, config: &MotionConfig) {
        if self.config == *config {
            return;
        }
        self.config = config.clone();
        self.moves = Moves::of(config);
        self.tree.set_motion(config.clone());
    }

    /// Bring the scene up to date with the desktop.
    pub(crate) fn follow(&mut self, desk: &Desk) {
        let tree = &self.tree;
        let shown_at = |node| match tree.shown(node, PropKind::Frame) {
            Some(Prop::Frame(r)) => Some(Rect::new(r.x, r.y, r.width, r.height)),
            _ => None,
        };
        let changes = self.book.follow(desk, self.moves, &shown_at);
        self.apply(changes);
        self.leave_trails();
    }

    /// Windows that left or closed while they were shown after their apps
    /// stay where they are seen, at the size their picture is for; those that
    /// are gone are forgotten.
    fn leave_trails(&mut self) {
        let tree = &self.tree;
        self.trails.retain(|node, _| tree.flags(*node).is_some());
        let left = self.trails.iter().filter_map(|(node, trail)| {
            let inert = tree.flags(*node)?.contains(NodeFlags::INERT);
            trail.shown().filter(|_| inert).map(|rect| (*node, rect))
        });
        for (node, rect) in left.collect::<Vec<_>>() {
            self.apply(vec![changes::stay(node, rect)]);
            self.end_trail(node);
        }
    }

    /// The pointer takes window `id`: it stops where it is seen. Returns
    /// where that is. With `dim` it lets what is behind it show through.
    pub(crate) fn hold(&mut self, id: SurfaceId, dim: bool) -> Option<Rect> {
        let node = self.book.node(id)?;
        let seen = self.seen(node)?.frame;
        self.end_trail(node);
        let changes = self.book.hold(id, seen, dim);
        self.apply(changes);
        Some(seen)
    }

    /// The pointer resizes window `id` to `rect`, or makes room for the one it
    /// resizes.
    pub(crate) fn size(&mut self, id: SurfaceId, rect: Rect) {
        let changes = self.book.size(id, rect);
        self.apply(changes);
    }

    /// The pointer has window `id` at `rect`.
    pub(crate) fn drag(&mut self, id: SurfaceId, rect: Rect) {
        let changes = self.book.drag(id, rect);
        self.apply(changes);
    }

    /// The pointer lets window `id` go: it moves to `rect`, where the
    /// desktop has it, or without one to where the desktop had it before.
    /// Thrown at `velocity` (pixels per second) it goes on from that, and a
    /// spring the person set keeps its bounce; put down (`None`) it settles.
    pub(crate) fn let_go(&mut self, id: SurfaceId, rect: Option<Rect>, velocity: Option<Vec2>) {
        let Some(seen) = self
            .book
            .node(id)
            .and_then(|n| changes::seen(&self.tree, n))
        else {
            return;
        };
        let velocity = velocity.map(|v| Velocity([v.x, v.y, 0.0, 0.0]));
        let changes = self.book.let_go(id, seen, rect, velocity);
        self.apply(changes);
    }

    /// Something the person asked for cannot be done: the workspace that is
    /// shown goes a little `toward` (a unit vector) and comes back.
    #[cfg_attr(not(test), expect(dead_code, reason = "the keys use it in S6"))]
    pub(crate) fn nudge(&mut self, toward: Vec2) {
        let changes = self.book.nudge(toward, self.moves);
        self.apply(changes);
    }

    /// Move everything on to `now`. Returns whether anything still moves.
    pub(crate) fn tick(&mut self, now: Duration) -> bool {
        // A clock that went back moves nothing; the next tick is right again.
        let _ = self.tree.tick(now);
        self.now = now;
        self.settle();
        self.walk_trails();
        self.is_moving()
    }

    /// Whether anything moves, by the clock or after its app.
    pub(crate) fn is_moving(&self) -> bool {
        self.tree.is_animating() || self.trails.values().any(|t| t.shown().is_some())
    }

    fn node(&self, id: SurfaceId) -> Option<NodeId> {
        self.book.node(id)
    }

    /// The workspace window `id` is seen in.
    fn space(&self, id: SurfaceId) -> Option<WorkspaceId> {
        self.book.space(id)
    }

    /// Whether window `id` is on its way to another workspace.
    fn is_leaving(&self, id: SurfaceId) -> bool {
        self.book.is_leaving(id)
    }

    /// Whether the pointer sets the size of window `id`.
    fn is_sized(&self, id: SurfaceId) -> bool {
        self.book.is_sized(id)
    }

    /// Whether the pointer has window `id`.
    fn is_held(&self, id: SurfaceId) -> bool {
        self.book.is_held(id)
    }

    fn held(&self) -> Vec<SurfaceId> {
        self.book.held().collect()
    }

    /// Whether a window arrived in another workspace since the last call.
    fn take_arrived(&mut self) -> bool {
        self.book.take_arrived()
    }

    /// How the window of `node` is seen now: where the clock has it, or while
    /// it is on its way to another size where its app has drawn for.
    fn seen(&self, node: NodeId) -> Option<Seen> {
        let clock = changes::seen(&self.tree, node)?;
        let (Prop::Scale(scale), Prop::Opacity(opacity), Prop::Dim(dim), Prop::Translate(by)) = (
            self.tree.shown(node, PropKind::Scale)?,
            self.tree.shown(node, PropKind::Opacity)?,
            self.tree.shown(node, PropKind::Dim)?,
            self.tree.shown(node, PropKind::Translate)?,
        ) else {
            return None;
        };
        let trailed = self.trails.get(&node).and_then(Trail::shown);
        let frame = trailed.map_or(clock, |r| {
            Rect::new(r.x + by.x, r.y + by.y, r.width, r.height)
        });
        Some(Seen {
            frame,
            scale,
            opacity: opacity * (1.0 - dim),
            inert: self.tree.flags(node)?.contains(NodeFlags::INERT),
        })
    }

    /// Workspaces still move by themselves (S6 ends that): here they only
    /// change places.
    fn keep_spaces_still(&mut self) {
        self.moves.spaces = false;
    }

    /// What the app of window `id` is asked to draw for now.
    ///
    /// By hand, and where the window is not on its way to another size, that
    /// is the size it has; one that is held, leaves or closes keeps the size
    /// it had then. While the desktop takes it to another, it is the size of
    /// the step the clock will have reached when the app has drawn
    /// ([`Trail::lead`]), in whole pixels as a picture is, and the window is
    /// shown at that step when the picture is there ([`Self::asked`]).
    fn ask(&mut self, id: SurfaceId) -> Option<Ask> {
        let node = self.node(id)?;
        let frame = self.frame_in(node, Duration::ZERO)?;
        let Prop::Frame(to) = self.tree.model(node, PropKind::Frame)? else {
            return None;
        };
        let inert = self.tree.flags(node)?.contains(NodeFlags::INERT);
        if self.is_sized(id) || self.is_held(id) || inert {
            self.end_trail(node);
            let by_hand = self.is_sized(id);
            let size = Size::new(frame.width, frame.height);
            let kept = Size::new(to.width, to.height);
            return Some(if by_hand {
                Ask::ByHand(size)
            } else {
                Ask::There(kept)
            });
        }
        if let Some(rest) = self.rest(node) {
            let size = Size::new(rest.width, rest.height);
            let behind = self.is_behind(id);
            return Some(if behind {
                Ask::Arriving(rest)
            } else {
                Ask::There(size)
            });
        }
        let lead = self.trails.entry(node).or_default().lead();
        let ahead = self.frame_in(node, lead)?;
        let (x, width) = whole_span(ahead.x, ahead.width, to.x, to.width);
        let (y, height) = whole_span(ahead.y, ahead.height, to.y, to.height);
        Some(Ask::OnTheWay(Rect::new(x, y, width, height)))
    }

    /// Where the clock has the window of `node` at rest, if it has: at the
    /// size it goes to.
    fn rest(&self, node: NodeId) -> Option<Rect> {
        let frame = self.frame_in(node, Duration::ZERO)?;
        let Prop::Frame(to) = self.tree.model(node, PropKind::Frame)? else {
            return None;
        };
        let near = |a: f32, b: f32| (a - b).abs() <= SAME;
        let there = near(frame.width, to.width) && near(frame.height, to.height);
        there.then(|| Rect::new(frame.x, frame.y, to.width, to.height))
    }

    /// The app of window `id` was asked for `content`, which is what a window
    /// at `rect` holds ([`Ask::OnTheWay`], [`Ask::Arriving`]): the window is
    /// shown there when the app has drawn for it.
    fn asked(&mut self, id: SurfaceId, rect: Rect, content: Size) {
        let Some(node) = self.node(id) else {
            return;
        };
        let Some(from) = self.frame_in(node, Duration::ZERO) else {
            return;
        };
        let trail = self.trails.entry(node).or_default();
        trail.asked(from, rect, content, self.now);
        self.trailed.insert(node);
        self.arrive(node);
    }

    /// The picture of window `id` that is there now was drawn for `content`.
    fn drew(&mut self, id: SurfaceId, content: Size) {
        let Some(node) = self.node(id) else {
            return;
        };
        if self.trails.entry(node).or_default().drew(content, self.now) {
            self.trailed.insert(node);
        }
        self.arrive(node);
    }

    /// Whether window `id` is still shown on its way, after its app.
    fn is_behind(&self, id: SurfaceId) -> bool {
        let trail = self.node(id).and_then(|node| self.trails.get(&node));
        trail.is_some_and(|trail| trail.shown().is_some())
    }

    /// Steps that waited long enough are taken, and windows that are where
    /// the clock has them at rest have arrived. Every window still on its way
    /// is looked at again.
    fn walk_trails(&mut self) {
        let tree = &self.tree;
        self.trails.retain(|node, _| tree.flags(*node).is_some());
        let behind = self.trails.iter().filter(|(_, t)| t.shown().is_some());
        let nodes: Vec<NodeId> = behind.map(|(node, _)| *node).collect();
        for node in nodes {
            if let Some(trail) = self.trails.get_mut(&node) {
                trail.wait(self.now);
            }
            self.trailed.insert(node);
            self.arrive(node);
        }
    }

    /// The window of `node` has arrived, if it is shown where the clock has
    /// it at rest.
    fn arrive(&mut self, node: NodeId) {
        let Some(rest) = self.rest(node) else {
            return;
        };
        if self.trails.get_mut(&node).is_some_and(|t| t.arrive(rest)) {
            self.trailed.insert(node);
        }
    }

    /// The window of `node` goes by the clock from now on.
    fn end_trail(&mut self, node: NodeId) {
        let behind = self.trails.get_mut(&node).filter(|t| t.shown().is_some());
        if let Some(trail) = behind {
            trail.end();
            self.trailed.insert(node);
        }
    }

    /// Where the clock has the frame of `node` in `ahead` from now, if nothing
    /// changes until then.
    fn frame_in(&self, node: NodeId, ahead: Duration) -> Option<Rect> {
        match self.tree.shown_in(node, PropKind::Frame, ahead)? {
            Prop::Frame(r) => Some(Rect::new(r.x, r.y, r.width, r.height)),
            _ => None,
        }
    }

    /// The nodes seen differently since the last call.
    pub(crate) fn take_moved(&mut self) -> Vec<NodeId> {
        let mut moved = std::mem::take(&mut self.trailed);
        moved.extend(self.tree.take_moved());
        moved.into_iter().collect()
    }

    fn apply(&mut self, changes: Vec<Change>) {
        if changes.is_empty() {
            return;
        }
        // In parts the scene takes; all are applied before anything is seen.
        let mut still = false;
        for part in changes.chunks(MAX_CHANGES) {
            if self.tree.apply(part.iter().copied()).is_ok() {
                continue;
            }
            // More windows close at once than may be leaving: they go without
            // motion. The scene ends as the desktop has it either way.
            still = true;
            if let Err(e) = self.tree.apply(part.iter().copied().map(at_once)) {
                debug_assert!(false, "the stage's changes do not fit the scene: {e}");
                eprintln!("livspeil-live: the stage is out of step with the desktop: {e}");
            }
        }
        if still {
            self.settle_all();
        }
        self.settle();
    }

    /// Do what waited for a motion that has ended.
    fn settle(&mut self) {
        // What follows an end may end at once too (motion is off); each step
        // waits for less, so this is over after a few.
        for _ in 0..4 {
            let events = self.tree.take_events();
            if events.is_empty() {
                return;
            }
            if events.needs_resync() {
                self.settle_all();
                continue;
            }
            let changes = self.book.settled(&events.events);
            for part in changes.chunks(MAX_CHANGES) {
                if self.tree.apply(part.iter().copied()).is_err() {
                    debug_assert!(false, "what follows a motion does not fit the scene");
                }
            }
        }
    }

    /// Nothing waits for a motion any more.
    fn settle_all(&mut self) {
        let changes = self.book.settle_all();
        for part in changes.chunks(MAX_CHANGES) {
            if self.tree.apply(part.iter().copied()).is_err() {
                debug_assert!(false, "what waited does not fit the scene");
            }
        }
    }
}

/// `change` without motion.
fn at_once(change: Change) -> Change {
    match change {
        Change::Set {
            node,
            prop,
            how: How::Animate { .. } | How::Grab { .. },
        } => Change::Set {
            node,
            prop,
            how: How::Now,
        },
        Change::Retire { node } => Change::Remove { node },
        other => other,
    }
}
