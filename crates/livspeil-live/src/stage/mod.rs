// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The stage: windows and workspaces on the retained scene (board A58).
//!
//! What happens on the desktop becomes changes to one [`Tree`]
//! ([`changes::Book`]: rules only, no motion and no drawing), and the tree
//! alone knows where everything is seen. A window or a workspace moves in no
//! other way.
//!
//! The stage also says what size each window is seen at, a little ahead while
//! the desktop takes it to another, and its app draws for that
//! ([`Show::telling`], D117): a picture is never scaled.
//!
//! ```text
//! root
//! └── strip                    slides to the workspace that is shown
//!     ├── group (a workspace)  side by side while the strip slides
//!     │   └── window
//!     └── group
//! ```

mod changes;
mod pace;
mod show;
mod strip;
#[cfg(test)]
mod tests;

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

/// What an app is asked to draw for (D117).
#[derive(Clone, Copy, Debug, PartialEq)]
struct Ask {
    /// The size of its whole window.
    size: Size,
    /// Whether the window is on its way to another size.
    moving: bool,
    /// Whether the desktop takes it there: `size` is one it will have.
    ahead: bool,
}

impl Ask {
    fn by_hand(size: Size) -> Self {
        Ask {
            size,
            moving: true,
            ahead: false,
        }
    }

    fn at_rest(size: Size) -> Self {
        Ask {
            size,
            moving: false,
            ahead: false,
        }
    }

    fn on_the_way(size: Size) -> Self {
        Ask {
            size,
            moving: true,
            ahead: true,
        }
    }
}

/// How a window is seen now, in its workspace.
#[derive(Clone, Copy, Debug)]
struct Seen {
    frame: Rect,
    /// The size it is to have.
    to: Size,
    /// About the centre.
    scale: Vec2,
    opacity: f32,
    /// The pointer goes through it.
    inert: bool,
    /// It is on its way to another size, however little is left of the way.
    resizing: bool,
}

/// The scene of the desktop and the rules that write it.
#[derive(Debug, Default)]
pub(crate) struct Stage {
    tree: Tree,
    book: Book,
    moves: Moves,
    /// The settings `tree` and `moves` follow.
    config: MotionConfig,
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
    }

    /// The pointer takes window `id`: it stops where it is seen. Returns
    /// where that is. With `dim` it lets what is behind it show through.
    pub(crate) fn hold(&mut self, id: SurfaceId, dim: bool) -> Option<Rect> {
        let seen = self
            .book
            .node(id)
            .and_then(|n| changes::seen(&self.tree, n))?;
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
        self.settle();
        self.tree.is_animating()
    }

    /// Whether anything moves.
    pub(crate) fn is_moving(&self) -> bool {
        self.tree.is_animating()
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

    /// How `node` is seen now; `None` once it is gone.
    fn seen(&self, node: NodeId) -> Option<Seen> {
        let frame = changes::seen(&self.tree, node)?;
        let (Prop::Scale(scale), Prop::Opacity(opacity), Prop::Dim(dim), Prop::Frame(to)) = (
            self.tree.shown(node, PropKind::Scale)?,
            self.tree.shown(node, PropKind::Opacity)?,
            self.tree.shown(node, PropKind::Dim)?,
            self.tree.model(node, PropKind::Frame)?,
        ) else {
            return None;
        };
        let far = |now: f32, then: f32| (now - then).abs() > pace::SAME;
        Some(Seen {
            frame,
            scale,
            to: Size::new(to.width, to.height),
            opacity: opacity * (1.0 - dim),
            resizing: far(frame.width, to.width) || far(frame.height, to.height),
            inert: self.tree.flags(node)?.contains(NodeFlags::INERT),
        })
    }

    /// Workspaces still move by themselves (S6 ends that): here they only
    /// change places.
    fn keep_spaces_still(&mut self) {
        self.moves.spaces = false;
    }

    /// What the app of window `id`, seen as `seen`, is asked to draw for now.
    /// `lead` is how long it takes to draw, `said` the size it was asked for
    /// last.
    ///
    /// By hand, and where the window is not on its way to another size, that
    /// is the size it has; one that leaves or closes keeps the size it had
    /// then. While the desktop takes it to another it is one that
    /// covers the window when the app has drawn ([`pace::length`]): a picture
    /// larger than its window is cut off at the frame, and a smaller one would
    /// leave part of the window bare.
    fn ask(&self, id: SurfaceId, seen: &Seen, lead: Duration, said: Option<Size>) -> Ask {
        let now = Size::new(seen.frame.width, seen.frame.height);
        if self.is_sized(id) {
            return Ask::by_hand(now);
        }
        // One that leaves keeps the size it had, while its speed runs out.
        if !seen.resizing || seen.inert {
            return Ask::at_rest(seen.to);
        }
        let (to, ahead) = (seen.to, self.size_in(id, lead).unwrap_or(seen.to));
        Ask::on_the_way(Size::new(
            pace::length(now.width, ahead.width, to.width, said.map(|s| s.width)),
            pace::length(now.height, ahead.height, to.height, said.map(|s| s.height)),
        ))
    }

    /// How large window `id` will be seen `ahead` from now, if nothing changes
    /// until then.
    fn size_in(&self, id: SurfaceId, ahead: Duration) -> Option<Size> {
        match self.tree.shown_in(self.node(id)?, PropKind::Frame, ahead)? {
            Prop::Frame(frame) => Some(Size::new(frame.width, frame.height)),
            _ => None,
        }
    }

    /// The nodes seen differently since the last call.
    pub(crate) fn take_moved(&mut self) -> Vec<NodeId> {
        self.tree.take_moved()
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
