// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The stage: windows and workspaces on the retained scene (board A58).
//!
//! What happens on the desktop becomes changes to one [`Tree`]
//! ([`changes::Book`]: rules only, no motion and no drawing), and the tree
//! alone knows where everything is seen. A window or a workspace moves in no
//! other way.
//!
//! The stage also says what size each window's app is to draw for
//! ([`Stage::ask`], [`Show::telling`], D119): once for a change of size, a size
//! that covers the window all the way, so a picture is never scaled and no
//! part of a window is bare.
//!
//! ```text
//! root
//! ├── strip                    slides to the workspace that is shown
//! │   ├── group (a workspace)  side by side while the strip slides
//! │   │   └── window
//! │   └── group
//! └── window                   one that stands still while the strip slides
//! ```

mod changes;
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

/// What an app is asked to draw for (D119).
#[derive(Clone, Copy, Debug, PartialEq)]
struct Ask {
    /// The size of its whole window.
    size: Size,
    /// Whether the pointer has the window at this size, and more sizes follow.
    by_hand: bool,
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
    /// It is on its way to another size, more than a pixel from it.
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
        let changes = self.book.follow(desk, self.moves, &self.tree);
        self.apply(changes);
    }

    /// The pointer takes window `id` to move it: it stops where it is seen on
    /// the screen, also while its workspace slides. Returns where that is. With `dim` it lets what is behind it
    /// show through.
    pub(crate) fn hold(&mut self, id: SurfaceId, dim: bool) -> Option<Rect> {
        self.take(id, dim, true)
    }

    /// The pointer takes an edge of window `id`: it stops in its workspace,
    /// where its frame is, and stays beside its neighbours if that slides.
    /// Returns where that is, as the desktop counts: what still takes it there
    /// from elsewhere (a workspace that was removed) is not part of it.
    pub(crate) fn hold_edge(&mut self, id: SurfaceId) -> Option<Rect> {
        self.take(id, false, false)
    }

    fn take(&mut self, id: SurfaceId, dim: bool, aside: bool) -> Option<Rect> {
        let node = self.book.node(id)?;
        let seen = if aside {
            self.seen(node)?.frame
        } else {
            changes::frame_seen(&self.tree, node)?.0
        };
        let (seen, changes) = self.book.hold(id, seen, dim, aside, &self.tree)?;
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
        let Some(seen) = self.book.node(id).and_then(|n| self.seen(n)) else {
            return;
        };
        let seen = seen.frame;
        let velocity = velocity.map(|v| Velocity([v.x, v.y, 0.0, 0.0]));
        let changes = self.book.let_go(id, seen, rect, velocity);
        self.apply(changes);
    }

    /// Something the person asked for cannot be done: the workspace that is
    /// shown goes a little `toward` (a unit vector) and comes back, and
    /// further if nothing else would show it (`far`).
    pub(crate) fn nudge(&mut self, toward: Vec2, far: bool) {
        let changes = self.book.nudge(toward, far, self.moves);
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

    /// How the window of `node` is seen now.
    fn seen(&self, node: NodeId) -> Option<Seen> {
        let (frame, there) = changes::frame_seen(&self.tree, node)?;
        let (
            Prop::Frame(to),
            Prop::Translate(by),
            Prop::Scale(scale),
            Prop::Opacity(opacity),
            Prop::Dim(dim),
        ) = (
            self.tree.model(node, PropKind::Frame)?,
            self.tree.shown(node, PropKind::Translate)?,
            self.tree.shown(node, PropKind::Scale)?,
            self.tree.shown(node, PropKind::Opacity)?,
            self.tree.shown(node, PropKind::Dim)?,
        )
        else {
            return None;
        };
        Some(Seen {
            frame: Rect::new(frame.x + by.x, frame.y + by.y, frame.width, frame.height),
            scale,
            to: Size::new(to.width, to.height),
            opacity: opacity * (1.0 - dim),
            resizing: !there,
            inert: self.tree.flags(node)?.contains(NodeFlags::INERT),
        })
    }

    /// How far from its place the group of workspace `id` is seen, and how
    /// opaque; `None` when there is none.
    fn seen_space(&self, id: WorkspaceId) -> Option<(Vec2, f32)> {
        self.book.group_seen(id, &self.tree)
    }

    /// Whether workspaces are still on their way.
    fn is_sliding(&self) -> bool {
        self.book.is_sliding()
    }

    /// Whether window `id` is seen moving, by itself or with a workspace that
    /// slides.
    fn is_window_moving(&self, id: SurfaceId) -> bool {
        let node = self.node(id);
        node.is_some_and(|node| self.book.is_moving(node, &self.tree))
    }

    /// Whether the window of `node` stands still whatever workspaces do: it is
    /// seen where it is on the screen, not in its workspace.
    fn is_still(&self, node: NodeId) -> bool {
        changes::is_still(&self.tree, node)
    }

    /// What the app of window `id`, seen as `seen`, is asked to draw for now.
    /// `said` is the size it was asked for last.
    ///
    /// By hand it is the size the pointer has the window at. Where the window
    /// is, it is the size it has there; one that is held keeps the size it had
    /// then, and one that leaves or closes what it was asked last. While the
    /// desktop takes it to another size
    /// the app is asked once, for the larger each way of what it was asked
    /// last and where the window goes: its picture then covers the window all
    /// the way and is cut off at the frame. So a window that grows has its
    /// app draw for its place at once, and one that shrinks keeps its picture
    /// until it is there.
    fn ask(&self, id: SurfaceId, seen: &Seen, said: Option<Size>) -> Ask {
        let now = Size::new(seen.frame.width, seen.frame.height);
        let by_hand = self.is_sized(id);
        let size = if by_hand {
            now
        } else if seen.inert {
            // Its speed runs out past where it stops: the picture it has
            // covers that.
            said.unwrap_or(seen.to)
        } else if !seen.resizing {
            seen.to
        } else {
            let has = said.unwrap_or(now);
            Size::new(has.width.max(seen.to.width), has.height.max(seen.to.height))
        };
        Ask { size, by_hand }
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
            let changes = self.book.settled(&events.events, &self.tree);
            for part in changes.chunks(MAX_CHANGES) {
                if self.tree.apply(part.iter().copied()).is_err() {
                    debug_assert!(false, "what follows a motion does not fit the scene");
                }
            }
        }
    }

    /// Nothing waits for a motion any more.
    fn settle_all(&mut self) {
        let changes = self.book.settle_all(&self.tree);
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
