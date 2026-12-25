// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: MPL-2.0

//! Atomic batch application. A batch edits the live tree under a journal: the
//! first time a node is touched its original is saved, and an error puts every
//! saved original back. A commit therefore costs the size of the batch and the
//! nodes it touches, never the size of the scene.

use livspeil_ui_theme::{Easing, Interrupt, MotionSpec, Style};
use std::collections::BTreeMap;

use crate::node::{Node, Plan};
use crate::{
    ApplyError, Change, Content, Event, How, MAX_CHANGES, MAX_COORD, MAX_DELAY, MAX_DEPARTING,
    MAX_ID_JUMP, MAX_NODES, NodeFlags, NodeId, Prop, ROOT, Tree,
};

/// The undo log and pending events of one batch.
#[derive(Debug)]
pub(crate) struct Txn {
    /// Each touched node as it was before the batch; `None` if it did not exist.
    originals: BTreeMap<NodeId, Option<Node>>,
    events: Vec<Event>,
    high_water: u64,
}

impl Txn {
    pub(crate) fn new(high_water: u64) -> Self {
        Self {
            originals: BTreeMap::new(),
            events: Vec::new(),
            high_water,
        }
    }

    /// Make the batch permanent: queue its events and say what it touched.
    pub(crate) fn commit(self, tree: &mut Tree) {
        tree.moved.extend(self.originals.into_keys());
        for event in self.events {
            tree.events.push(event);
        }
    }
}

/// A batch in progress. Unless it is committed, dropping it (an error return
/// or an unwinding panic alike) puts every journaled original back.
struct Batch<'a> {
    tree: &'a mut Tree,
    txn: Option<Txn>,
}

impl Drop for Batch<'_> {
    fn drop(&mut self) {
        if let Some(txn) = self.txn.take() {
            self.tree.rollback(txn);
        }
    }
}

impl Tree {
    /// Apply a bounded batch atomically. Any error, and any panic in the
    /// caller's iterator or in a change, leaves nodes, motion, indexes and
    /// pending events exactly as they were before this call.
    ///
    /// # Errors
    /// The first failing change, see [`ApplyError`].
    pub fn apply<I>(&mut self, changes: I) -> Result<(), ApplyError>
    where
        I: IntoIterator<Item = Change>,
    {
        let mut batch = Batch {
            txn: Some(Txn::new(self.high_water)),
            tree: self,
        };
        for (index, change) in changes.into_iter().enumerate() {
            if index >= MAX_CHANGES {
                return Err(ApplyError::TooManyChanges);
            }
            if let Some(txn) = batch.txn.as_mut() {
                batch.tree.apply_one(txn, change)?;
            }
        }
        if let Some(txn) = batch.txn.take() {
            txn.commit(batch.tree);
        }
        Ok(())
    }

    fn rollback(&mut self, txn: Txn) {
        for (id, original) in txn.originals {
            match original {
                Some(node) => {
                    self.nodes.insert(id, node);
                }
                None => {
                    self.nodes.remove(&id);
                }
            }
            self.reindex(id);
        }
        self.high_water = txn.high_water;
    }

    /// Edit one node under the journal, then refresh its indexes.
    fn edit<R>(
        &mut self,
        txn: &mut Txn,
        id: NodeId,
        f: impl FnOnce(&mut Node) -> R,
    ) -> Result<R, ApplyError> {
        let node = self.nodes.get_mut(&id).ok_or(ApplyError::UnknownNode(id))?;
        txn.originals
            .entry(id)
            .or_insert_with(|| Some(node.clone()));
        let out = f(node);
        self.reindex(id);
        Ok(out)
    }

    fn apply_one(&mut self, txn: &mut Txn, change: Change) -> Result<(), ApplyError> {
        match change {
            Change::Create {
                node,
                parent,
                content,
            } => self.create(txn, node, parent, content),
            Change::Reparent { node, parent } => self.reparent(txn, node, parent),
            Change::Set { node, prop, how } => self.set(txn, node, prop, how),
            Change::Freeze { node, frozen } => self.freeze(txn, node, frozen),
            Change::Flags { node, flags } => self.set_flags(txn, node, flags),
            Change::Retire { node } => self.retire(txn, node),
            Change::Remove { node } => {
                self.require(node)?;
                if node == ROOT {
                    return Err(ApplyError::RootRemoval);
                }
                self.remove_subtree(txn, node);
                Ok(())
            }
        }
    }

    fn require(&self, node: NodeId) -> Result<&Node, ApplyError> {
        self.nodes.get(&node).ok_or(ApplyError::UnknownNode(node))
    }

    fn create(
        &mut self,
        txn: &mut Txn,
        node: NodeId,
        parent: NodeId,
        content: Content,
    ) -> Result<(), ApplyError> {
        if node == ROOT || self.nodes.contains_key(&node) {
            return Err(ApplyError::DuplicateNode(node));
        }
        if node.0 <= self.high_water {
            return Err(ApplyError::ReusedNode(node));
        }
        if node.0 - self.high_water > MAX_ID_JUMP {
            return Err(ApplyError::IdTooFar(node));
        }
        if self.nodes.len() >= MAX_NODES {
            return Err(ApplyError::TooManyNodes);
        }
        let parent_node = self
            .nodes
            .get(&parent)
            .ok_or(ApplyError::MissingParent(parent))?;
        if parent_node.flags.contains(NodeFlags::DEPARTING) {
            return Err(ApplyError::Departing(parent));
        }
        validate_content(content)?;
        self.edit(txn, parent, |p| p.children.push(node))?;
        txn.originals.entry(node).or_insert(None);
        self.nodes.insert(node, Node::new(Some(parent), content));
        self.high_water = node.0;
        Ok(())
    }

    fn reparent(&mut self, txn: &mut Txn, node: NodeId, parent: NodeId) -> Result<(), ApplyError> {
        if node == ROOT {
            return Err(ApplyError::RootRemoval);
        }
        let current = self.require(node)?;
        let old = current.parent.ok_or(ApplyError::RootRemoval)?;
        let departing = current.flags.contains(NodeFlags::DEPARTING);
        let target = self
            .nodes
            .get(&parent)
            .ok_or(ApplyError::MissingParent(parent))?;
        if departing {
            return Err(ApplyError::Departing(node));
        }
        if target.flags.contains(NodeFlags::DEPARTING) {
            return Err(ApplyError::Departing(parent));
        }
        if node == parent || self.is_descendant(parent, node) {
            return Err(ApplyError::Cycle { node, parent });
        }
        self.edit(txn, old, |p| p.children.retain(|id| *id != node))?;
        self.edit(txn, parent, |p| p.children.push(node))?;
        self.edit(txn, node, |n| n.parent = Some(parent))
    }

    /// Whether `candidate` is `ancestor` or below it. Bounded by the node
    /// count, so even a corrupted parent chain cannot loop.
    fn is_descendant(&self, candidate: NodeId, ancestor: NodeId) -> bool {
        let mut current = Some(candidate);
        for _ in 0..=self.nodes.len() {
            let Some(id) = current else {
                return false;
            };
            if id == ancestor {
                return true;
            }
            current = self.nodes.get(&id).and_then(|node| node.parent);
        }
        true
    }

    fn set(&mut self, txn: &mut Txn, node: NodeId, prop: Prop, how: How) -> Result<(), ApplyError> {
        self.require(node)?;
        let prop = prop.sanitize()?;
        let now = self.now;
        let mut events = Vec::new();
        match how {
            How::Now => self.edit(txn, node, |n| n.set_now(node, prop, &mut events))?,
            How::Animate {
                kind,
                velocity,
                delay,
                tag,
            }
            | How::Grab {
                kind,
                velocity,
                delay,
                tag,
            } => {
                // D106: the kind of the new change decides, a grab always
                // continues. Only what a pointer let go may pass its target.
                let grabbed = matches!(how, How::Grab { .. });
                let finish_old =
                    !grabbed && self.motion.resolve_interrupt(kind) == Interrupt::Finish;
                if delay > MAX_DELAY || velocity.is_some_and(|v| v.0.iter().any(|c| !c.is_finite()))
                {
                    return Err(ApplyError::InvalidMotion);
                }
                let spec = self
                    .motion
                    .resolve_change(kind, prop.kind().property_kind());
                let style = match if grabbed {
                    spec
                } else {
                    spec.without_overshoot()
                } {
                    MotionSpec::Instant => Style::Curve {
                        duration: 0.0,
                        easing: Easing::Linear,
                    },
                    MotionSpec::Run(style) => style,
                };
                let plan = Plan {
                    style,
                    velocity: velocity.map(|v| v.0.map(|c| c.clamp(-MAX_COORD, MAX_COORD))),
                    delay,
                    tag,
                    finish_old,
                };
                self.edit(txn, node, |n| {
                    n.retarget(node, prop, plan, now, &mut events);
                })?;
            }
        }
        txn.events.append(&mut events);
        Ok(())
    }

    fn freeze(&mut self, txn: &mut Txn, node: NodeId, frozen: bool) -> Result<(), ApplyError> {
        self.require(node)?;
        let now = self.now;
        for id in self.subtree(node) {
            // A leaving node's clock always runs, or it would never leave.
            let departing = self
                .nodes
                .get(&id)
                .is_some_and(|n| n.flags.contains(NodeFlags::DEPARTING));
            if frozen && departing {
                continue;
            }
            self.edit(txn, id, |n| n.freeze(now, frozen))?;
        }
        Ok(())
    }

    fn set_flags(
        &mut self,
        txn: &mut Txn,
        node: NodeId,
        flags: NodeFlags,
    ) -> Result<(), ApplyError> {
        let reserved = NodeFlags(NodeFlags::FROZEN.0 | NodeFlags::DEPARTING.0);
        if flags.0 & reserved.0 != 0 {
            return Err(ApplyError::ReservedFlags(node));
        }
        self.edit(txn, node, |n| {
            n.flags.0 = (n.flags.0 & reserved.0) | flags.0;
        })
    }

    fn retire(&mut self, txn: &mut Txn, node: NodeId) -> Result<(), ApplyError> {
        self.require(node)?;
        if node == ROOT {
            return Err(ApplyError::RootRemoval);
        }
        if self.subtree_idle(node) {
            self.remove_subtree(txn, node);
            return Ok(());
        }
        // The cap counts every node that will be leaving, subtree included.
        let room = MAX_DEPARTING.saturating_sub(self.departing.len());
        let ids = self.subtree(node);
        let new = ids.iter().filter(|id| !self.departing.contains(id)).count();
        if new > room {
            return Err(ApplyError::TooManyDeparting);
        }
        let now = self.now;
        for id in ids {
            self.edit(txn, id, |n| {
                n.freeze(now, false);
                n.flags.0 |= NodeFlags::DEPARTING.0 | NodeFlags::INERT.0;
            })?;
        }
        Ok(())
    }

    /// Remove `node` and everything below it, children before parents. The
    /// removed nodes move into the journal, so nothing is cloned.
    pub(crate) fn remove_subtree(&mut self, txn: &mut Txn, node: NodeId) {
        let parent = self.nodes.get(&node).and_then(|n| n.parent);
        let ids = self.subtree(node);
        if let Some(parent) = parent {
            // The parent exists whenever `node` does; if not there is
            // nothing to detach from.
            let _ = self.edit(txn, parent, |p| p.children.retain(|id| *id != node));
        }
        for id in ids.into_iter().rev() {
            if let Some(removed) = self.nodes.remove(&id) {
                txn.originals.entry(id).or_insert(Some(removed));
                txn.events.push(Event::Removed { node: id });
            }
            self.reindex(id);
        }
    }
}

fn validate_content(content: Content) -> Result<(), ApplyError> {
    match content {
        Content::Group => Ok(()),
        Content::Surface(id) | Content::Picture(id) if id.0 != 0 => Ok(()),
        Content::Surface(id) | Content::Picture(id) => Err(ApplyError::InvalidContent(id)),
    }
}
