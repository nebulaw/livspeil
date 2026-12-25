// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: MPL-2.0

//! The retained tree: ownership of nodes and the indexes derived from them,
//! read access, the clock and events. Batch mutation is in `apply.rs`.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use livspeil_ui_theme::MotionConfig;

use crate::apply::Txn;
use crate::events::EventQueue;
use crate::node::Node;
use crate::{
    Content, Events, FlatNode, MAX_TICK_GAP, NodeFlags, NodeId, Prop, PropKind, ROOT, TickError,
    Velocity,
};

/// The retained scene and its deterministic animation state.
///
/// Two indexes are derived from the nodes and kept in step by
/// `Tree::reindex`, the only writer: `active` (nodes with a running motion,
/// so an idle scene costs nothing per tick) and `departing` (nodes flagged as
/// leaving, so the cap is a length, not a scan).
#[derive(Clone, Debug)]
pub struct Tree {
    pub(crate) nodes: BTreeMap<NodeId, Node>,
    pub(crate) active: BTreeSet<NodeId>,
    pub(crate) departing: BTreeSet<NodeId>,
    /// The nodes seen differently since [`Tree::take_moved`] last took them.
    /// Written where a batch commits and where a tick advances a node, and
    /// never larger than the nodes there are plus those removed in between.
    pub(crate) moved: BTreeSet<NodeId>,
    /// The highest id ever created. A new id must exceed it, so a removed id
    /// is never reused and a late event cannot be misattributed.
    pub(crate) high_water: u64,
    pub(crate) motion: MotionConfig,
    pub(crate) now: Duration,
    pub(crate) events: EventQueue,
}

impl Default for Tree {
    fn default() -> Self {
        Self::new()
    }
}

impl Tree {
    /// Make a tree with one immutable root group at time zero.
    #[must_use]
    pub fn new() -> Self {
        Self {
            nodes: BTreeMap::from([(ROOT, Node::new(None, Content::Group))]),
            active: BTreeSet::new(),
            departing: BTreeSet::new(),
            moved: BTreeSet::new(),
            high_water: ROOT.0,
            motion: MotionConfig::default(),
            now: Duration::ZERO,
            events: EventQueue::default(),
        }
    }

    /// Make a tree with the supplied motion configuration. Existing motions
    /// keep their captured styles when the configuration is later replaced.
    #[must_use]
    pub fn with_motion(motion: MotionConfig) -> Self {
        Self {
            motion,
            ..Self::new()
        }
    }

    /// Replace the configuration used by future animated changes. Active
    /// motions are deliberately not rewritten mid-flight, preserving their
    /// visible value and velocity.
    pub fn set_motion(&mut self, motion: MotionConfig) {
        self.motion = motion;
    }

    /// The current monotonic scene time.
    #[must_use]
    pub const fn now(&self) -> Duration {
        self.now
    }

    /// The number of nodes, the root included.
    #[must_use]
    pub fn len(&self) -> usize {
        self.nodes.len()
    }

    /// Always false: the root exists for the tree's whole life.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }

    /// Whether anything is moving or leaving; an idle tree's tick does nothing.
    #[must_use]
    pub fn is_animating(&self) -> bool {
        !self.active.is_empty() || !self.departing.is_empty()
    }

    /// The smallest id a new node may take. Ids must increase, so a caller
    /// that wants no thought about it asks here.
    #[must_use]
    pub const fn next_id(&self) -> NodeId {
        NodeId(self.high_water.saturating_add(1))
    }

    /// Read a target property.
    #[must_use]
    pub fn model(&self, node: NodeId, prop: PropKind) -> Option<Prop> {
        self.nodes.get(&node).map(|n| n.model.get(prop))
    }

    /// Read the property currently seen by the presenter and hit tester.
    #[must_use]
    pub fn shown(&self, node: NodeId, prop: PropKind) -> Option<Prop> {
        self.nodes.get(&node).map(|n| n.shown.get(prop))
    }

    /// Where the property will be seen `ahead` from now, if nothing changes
    /// until then: its motion, sampled there. What is seen now for a node whose
    /// clock is stopped.
    #[must_use]
    pub fn shown_in(&self, node: NodeId, prop: PropKind, ahead: Duration) -> Option<Prop> {
        let node = self.nodes.get(&node)?;
        Some(node.shown_at(prop, self.now.saturating_add(ahead)))
    }

    /// The node's flags.
    #[must_use]
    pub fn flags(&self, node: NodeId) -> Option<NodeFlags> {
        self.nodes.get(&node).map(|n| n.flags)
    }

    /// The velocity a property is moving at now, zero when it is at rest.
    #[must_use]
    pub fn velocity(&self, node: NodeId, prop: PropKind) -> Option<Velocity> {
        let node = self.nodes.get(&node)?;
        Some(Velocity(
            node.motions[prop.index()].map_or([0.0; 4], |m| m.velocity),
        ))
    }

    /// Flatten the scene depth-first, with parents before children.
    #[must_use]
    pub fn flatten(&self) -> Vec<FlatNode> {
        let mut out = Vec::with_capacity(self.nodes.len());
        // Iterative: a hostile chain of thousands of nodes must not recurse.
        let mut stack = vec![(ROOT, 0usize)];
        while let Some((id, depth)) = stack.pop() {
            let Some(node) = self.nodes.get(&id) else {
                continue;
            };
            out.push(FlatNode {
                node: id,
                parent: node.parent,
                depth,
                content: node.content,
                flags: node.flags,
                model: node.model,
                shown: node.shown,
            });
            stack.extend(node.children.iter().rev().map(|c| (*c, depth + 1)));
        }
        out
    }

    /// The ids of `root` and everything below it, parents first.
    pub(crate) fn subtree(&self, root: NodeId) -> Vec<NodeId> {
        let mut ids = Vec::new();
        let mut stack = vec![root];
        while let Some(id) = stack.pop() {
            ids.push(id);
            if let Some(node) = self.nodes.get(&id) {
                stack.extend(node.children.iter().rev().copied());
            }
        }
        ids
    }

    /// Bring both derived indexes in step with `id`'s node. The only writer.
    pub(crate) fn reindex(&mut self, id: NodeId) {
        let (animating, departing) = self.nodes.get(&id).map_or((false, false), |n| {
            (n.is_animating(), n.flags.contains(NodeFlags::DEPARTING))
        });
        if animating {
            self.active.insert(id);
        } else {
            self.active.remove(&id);
        }
        if departing {
            self.departing.insert(id);
        } else {
            self.departing.remove(&id);
        }
    }

    /// Advance all unfrozen motion to `now`. A backwards timestamp is an
    /// error and leaves the tree untouched. A gap over [`MAX_TICK_GAP`]
    /// settles every motion at its model target before continuing; this is a
    /// deterministic fail-closed response to a stalled output thread. Leaving
    /// subtrees are removed once nothing in them moves. An idle tree does
    /// no work and allocates nothing.
    pub fn tick(&mut self, now: Duration) -> Result<(), TickError> {
        if now < self.now {
            return Err(TickError::TimeWentBackwards {
                previous: self.now,
                requested: now,
            });
        }
        let settle = now.saturating_sub(self.now) > MAX_TICK_GAP;
        self.now = now;
        let nodes = &mut self.nodes;
        let events = &mut self.events;
        let moved = &mut self.moved;
        self.active.retain(|id| {
            let Some(node) = nodes.get_mut(id) else {
                return false;
            };
            if node.advance(*id, now, settle, events) {
                moved.insert(*id);
            }
            node.is_animating()
        });
        self.remove_departed();
        Ok(())
    }

    /// Remove every leaving subtree in which nothing animates any more.
    fn remove_departed(&mut self) {
        if self.departing.is_empty() {
            return;
        }
        let roots: Vec<NodeId> = self
            .departing
            .iter()
            .copied()
            .filter(|id| {
                let parent = self.nodes.get(id).and_then(|n| n.parent);
                !parent.is_some_and(|p| self.departing.contains(&p))
            })
            .filter(|id| self.subtree_idle(*id))
            .collect();
        if roots.is_empty() {
            return;
        }
        let mut txn = Txn::new(self.high_water);
        for root in roots {
            self.remove_subtree(&mut txn, root);
        }
        txn.commit(self);
    }

    /// Whether no node at or below `root` has a running motion.
    pub(crate) fn subtree_idle(&self, root: NodeId) -> bool {
        self.subtree(root)
            .iter()
            .all(|id| !self.active.contains(id))
    }

    /// The nodes changed or moved since the last call, by id: created, set,
    /// moved by a tick, given another parent or flags, or removed (it is no
    /// longer in the tree then). At rest it is empty and allocates nothing.
    pub fn take_moved(&mut self) -> Vec<NodeId> {
        std::mem::take(&mut self.moved).into_iter().collect()
    }

    /// Drain all currently queued events in FIFO order, with the count of
    /// events lost to overflow since the last drain.
    pub fn take_events(&mut self) -> Events {
        self.events.take()
    }
}
