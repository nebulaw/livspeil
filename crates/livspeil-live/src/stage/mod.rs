// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The stage: windows and workspaces on the retained scene (board A58).
//!
//! What happens on the desktop becomes changes to one [`Tree`]
//! ([`changes::Book`]: rules only, no motion and no drawing), and the tree
//! alone knows where everything is seen. A window or a workspace moves in no
//! other way.
//!
//! ```text
//! root
//! └── strip                    slides to the workspace that is shown
//!     ├── group (a workspace)  side by side while the strip slides
//!     │   └── window
//!     └── group
//! ```

mod changes;
mod strip;
#[cfg(test)]
mod tests;

use std::time::Duration;

use livspeil_desk::{Rect, SurfaceId};
use livspeil_ui_compositor::{Change, How, NodeId, Tree, Velocity};
use livspeil_ui_layout::Vec2;
use livspeil_ui_theme::MotionConfig;

use changes::{Book, Desk, Moves};

/// The scene of the desktop and the rules that write it.
#[derive(Debug, Default)]
pub(crate) struct Stage {
    tree: Tree,
    book: Book,
    moves: Moves,
}

impl Stage {
    /// Follow `config` in every change from now on.
    pub(crate) fn set_motion(&mut self, config: &MotionConfig) {
        self.moves = Moves::of(config);
        self.tree.set_motion(config.clone());
    }

    /// Bring the scene up to date with the desktop.
    pub(crate) fn follow(&mut self, desk: &Desk) {
        let changes = self.book.follow(desk, self.moves);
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

    /// The pointer has window `id` at `rect`.
    pub(crate) fn drag(&mut self, id: SurfaceId, rect: Rect) {
        let changes = self.book.drag(id, rect);
        self.apply(changes);
    }

    /// The pointer lets window `id` go at `velocity` (pixels per second):
    /// it moves to `rect`, where the desktop has it.
    pub(crate) fn let_go(&mut self, id: SurfaceId, rect: Rect, velocity: Vec2) {
        let velocity = Velocity([velocity.x, velocity.y, 0.0, 0.0]);
        let changes = self.book.let_go(id, rect, velocity);
        self.apply(changes);
    }

    /// Something the person asked for cannot be done: the workspace that is
    /// shown goes a little `toward` (a unit vector) and comes back.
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

    /// The nodes seen differently since the last call.
    #[cfg_attr(test, expect(dead_code, reason = "S5 shows them"))]
    pub(crate) fn take_moved(&mut self) -> Vec<NodeId> {
        self.tree.take_moved()
    }

    fn apply(&mut self, changes: Vec<Change>) {
        if changes.is_empty() {
            return;
        }
        if self.tree.apply(changes.iter().copied()).is_err() {
            // More windows close at once than may be leaving: they go without
            // motion. The scene ends as the desktop has it either way.
            if let Err(e) = self.tree.apply(changes.into_iter().map(at_once)) {
                debug_assert!(false, "the stage's changes do not fit the scene: {e}");
                eprintln!("livspeil-live: the stage is out of step with the desktop: {e}");
            }
            let changes = self.book.settle_all();
            let _ = self.tree.apply(changes);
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
            let changes = if events.needs_resync() {
                self.book.settle_all()
            } else {
                self.book.settled(&events.events)
            };
            if self.tree.apply(changes).is_err() {
                let changes = self.book.settle_all();
                let _ = self.tree.apply(changes);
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
