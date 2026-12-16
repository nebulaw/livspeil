// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: MPL-2.0

//! The retained tree: topology, model and seen values, motion and events.

use std::collections::{BTreeMap, VecDeque};
use std::time::Duration;

use livspeil_ui_theme::{Motion, MotionConfig, MotionSpec, Style};

use crate::props::clamp_values;
use crate::*;

/// One node in the flattened scene, with both model and currently seen state.
#[derive(Clone, Debug, PartialEq)]
pub struct FlatNode {
    /// Stable identity.
    pub node: NodeId,
    /// Parent identity, or `None` for the root.
    pub parent: Option<NodeId>,
    /// Depth-first depth.
    pub depth: usize,
    /// Content classification.
    pub content: Content,
    /// Compositor flags.
    pub flags: NodeFlags,
    /// Target properties.
    pub model: Properties,
    /// Properties currently visible.
    pub shown: Properties,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct MotionState {
    /// Where the motion began and how it moves; immutable once started, so
    /// every sample is a pure function of the elapsed time.
    origin: Motion<[f32; 4]>,
    /// The velocity at the last tick (the origin's until the first one).
    velocity: [f32; 4],
    started: Duration,
    delay: Duration,
    tag: Tag,
}

#[derive(Clone, Debug)]
struct Node {
    parent: Option<NodeId>,
    children: Vec<NodeId>,
    content: Content,
    model: Properties,
    shown: Properties,
    motions: [Option<MotionState>; PropKind::COUNT],
    flags: NodeFlags,
    /// When this node's clock stopped, while it is frozen.
    frozen_at: Option<Duration>,
}

/// The retained scene and its deterministic animation state.
#[derive(Clone, Debug)]
pub struct Tree {
    nodes: BTreeMap<NodeId, Node>,
    motion: MotionConfig,
    now: Duration,
    events: VecDeque<Event>,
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
        let root = Node {
            parent: None,
            children: Vec::new(),
            content: Content::Group,
            model: Properties::default(),
            shown: Properties::default(),
            motions: [None; PropKind::COUNT],
            flags: NodeFlags::NONE,
            frozen_at: None,
        };
        Self {
            nodes: BTreeMap::from([(ROOT, root)]),
            motion: MotionConfig::default(),
            now: Duration::ZERO,
            events: VecDeque::new(),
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
        self.flatten_from(ROOT, 0, &mut out);
        out
    }

    fn flatten_from(&self, id: NodeId, depth: usize, out: &mut Vec<FlatNode>) {
        let Some(node) = self.nodes.get(&id) else {
            return;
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
        for child in &node.children {
            self.flatten_from(*child, depth + 1, out);
        }
    }

    /// Apply a bounded batch atomically. Any error leaves model, motion and
    /// pending events exactly as they were before this call.
    pub fn apply<I>(&mut self, changes: I) -> Result<(), ApplyError>
    where
        I: IntoIterator<Item = Change>,
    {
        let changes: Vec<_> = changes.into_iter().collect();
        if changes.len() > MAX_CHANGES {
            return Err(ApplyError::TooManyChanges);
        }
        let mut next = self.clone();
        for change in changes {
            next.apply_one(change)?;
        }
        *self = next;
        Ok(())
    }

    fn apply_one(&mut self, change: Change) -> Result<(), ApplyError> {
        match change {
            Change::Create {
                node,
                parent,
                content,
            } => self.create(node, parent, content),
            Change::Reparent { node, parent } => self.reparent(node, parent),
            Change::Set { node, prop, how } => self.set(node, prop, how),
            Change::Freeze { node, frozen } => {
                self.require(node)?;
                self.freeze_subtree(node, frozen);
                Ok(())
            }
            Change::Flags { node, flags } => {
                self.require(node)?;
                self.nodes.get_mut(&node).expect("required node").flags = flags;
                Ok(())
            }
            Change::Retire { node } => self.retire(node),
            Change::Remove { node } => self.remove(node),
        }
    }

    fn require(&self, node: NodeId) -> Result<(), ApplyError> {
        self.nodes
            .contains_key(&node)
            .then_some(())
            .ok_or(ApplyError::UnknownNode(node))
    }

    fn create(&mut self, node: NodeId, parent: NodeId, content: Content) -> Result<(), ApplyError> {
        if node == ROOT || self.nodes.contains_key(&node) {
            return Err(ApplyError::DuplicateNode(node));
        }
        self.require(parent)
            .map_err(|_| ApplyError::MissingParent(parent))?;
        Self::validate_content(content)?;
        self.nodes.insert(
            node,
            Node {
                parent: Some(parent),
                children: Vec::new(),
                content,
                model: Properties::default(),
                shown: Properties::default(),
                motions: [None; PropKind::COUNT],
                flags: NodeFlags::NONE,
                frozen_at: None,
            },
        );
        self.nodes
            .get_mut(&parent)
            .expect("required parent")
            .children
            .push(node);
        Ok(())
    }

    fn validate_content(content: Content) -> Result<(), ApplyError> {
        match content {
            Content::Group => Ok(()),
            Content::Surface(id) | Content::Picture(id) if id.0 != 0 => Ok(()),
            Content::Surface(id) | Content::Picture(id) => Err(ApplyError::InvalidContent(id)),
        }
    }

    fn reparent(&mut self, node: NodeId, parent: NodeId) -> Result<(), ApplyError> {
        self.require(node)?;
        self.require(parent)
            .map_err(|_| ApplyError::MissingParent(parent))?;
        if node == ROOT {
            return Err(ApplyError::RootRemoval);
        }
        if node == parent || self.is_descendant(parent, node) {
            return Err(ApplyError::Cycle { node, parent });
        }
        let old = self
            .nodes
            .get(&node)
            .expect("required node")
            .parent
            .expect("non-root");
        self.nodes
            .get_mut(&old)
            .expect("old parent")
            .children
            .retain(|id| *id != node);
        self.nodes
            .get_mut(&parent)
            .expect("required parent")
            .children
            .push(node);
        self.nodes.get_mut(&node).expect("required node").parent = Some(parent);
        Ok(())
    }

    fn is_descendant(&self, candidate: NodeId, ancestor: NodeId) -> bool {
        let mut current = Some(candidate);
        while let Some(id) = current {
            if id == ancestor {
                return true;
            }
            current = self.nodes.get(&id).and_then(|node| node.parent);
        }
        false
    }

    fn set(&mut self, node: NodeId, prop: Prop, how: How) -> Result<(), ApplyError> {
        self.require(node)?;
        let prop = prop.sanitize()?;
        let kind = prop.kind();
        let (style, velocity, delay, tag, motion_kind) = match how {
            How::Now => {
                let old = {
                    let node_ref = self.nodes.get_mut(&node).expect("required node");
                    let old = node_ref.motions[kind.index()].take();
                    node_ref.model.set(prop);
                    node_ref.shown.set(prop);
                    old
                };
                if let Some(old) = old {
                    self.push_event(Event::Cancelled {
                        node,
                        prop: kind,
                        tag: old.tag,
                    });
                }
                return Ok(());
            }
            How::Animate {
                kind,
                velocity,
                delay,
                tag,
            } => {
                if delay > MAX_DELAY || velocity.0.iter().any(|v| !v.is_finite()) {
                    return Err(ApplyError::InvalidMotion);
                }
                let spec =
                    self.motion
                        .resolve_settled(None, kind.class(), prop.kind().property_kind());
                let style = match spec {
                    MotionSpec::Instant => Style::Curve {
                        duration: 0.0,
                        easing: livspeil_ui_theme::Easing::Linear,
                    },
                    MotionSpec::Run(style) => style,
                };
                (style, velocity.0, delay, tag, kind)
            }
        };
        let slot = kind.index();
        let old = self.nodes.get(&node).expect("required node").motions[slot];
        let finish_old = (motion_kind == ChangeKind::Workspace)
            .then(|| {
                self.nodes
                    .get(&node)
                    .expect("required node")
                    .model
                    .get(kind)
            })
            .filter(|_| old.is_some())
            .filter(|_| {
                !self
                    .nodes
                    .get(&node)
                    .expect("required node")
                    .flags
                    .contains(NodeFlags::INERT)
            });
        if let Some(old) = old {
            self.push_event(Event::Cancelled {
                node,
                prop: kind,
                tag: old.tag,
            });
        }
        let from = finish_old.map(Prop::values).unwrap_or_else(|| {
            self.nodes
                .get(&node)
                .expect("required node")
                .shown
                .get(kind)
                .values()
        });
        // A retarget keeps the running velocity. A caller velocity that is
        // not zero (a gesture release) replaces it; zero means "continue".
        // A finished-then-restarted workspace motion has no running velocity.
        let velocity = if velocity.iter().any(|v| *v != 0.0) || finish_old.is_some() {
            velocity
        } else {
            old.map_or(velocity, |old| old.velocity)
        };
        let node_ref = self.nodes.get_mut(&node).expect("required node");
        if let Some(finished) = finish_old {
            node_ref.shown.set(finished);
        }
        node_ref.model.set(prop);
        if style.is_instant() {
            node_ref.shown.set(prop);
            node_ref.motions[slot] = None;
            self.push_event(Event::Finished {
                node,
                prop: kind,
                tag,
            });
        } else {
            // A frozen node's clock is stopped at `frozen_at`; a motion
            // started meanwhile begins there, and thawing shifts it.
            node_ref.motions[slot] = Some(MotionState {
                origin: Motion {
                    from,
                    velocity,
                    style,
                },
                velocity,
                started: node_ref.frozen_at.unwrap_or(self.now),
                delay,
                tag,
            });
        }
        Ok(())
    }

    /// Stop or restart the clocks under `node`. Thawing moves every motion's
    /// start forward by the time spent frozen, so it continues where it stopped.
    fn freeze_subtree(&mut self, node: NodeId, frozen: bool) {
        let now = self.now;
        for id in self.subtree(node) {
            let Some(entry) = self.nodes.get_mut(&id) else {
                continue;
            };
            if frozen {
                entry.frozen_at.get_or_insert(now);
                entry.flags.0 |= NodeFlags::FROZEN.0;
            } else {
                if let Some(at) = entry.frozen_at.take() {
                    let paused = now.saturating_sub(at);
                    for motion in entry.motions.iter_mut().flatten() {
                        motion.started += paused;
                    }
                }
                entry.flags.0 &= !NodeFlags::FROZEN.0;
            }
        }
    }

    fn set_flag_subtree(&mut self, node: NodeId, flag: NodeFlags, enabled: bool) {
        let ids = self.subtree(node);
        for id in ids {
            let entry = self.nodes.get_mut(&id).expect("subtree node");
            if enabled {
                entry.flags.0 |= flag.0;
            } else {
                entry.flags.0 &= !flag.0;
            }
        }
    }

    fn retire(&mut self, node: NodeId) -> Result<(), ApplyError> {
        self.require(node)?;
        if !self
            .nodes
            .get(&node)
            .expect("required node")
            .flags
            .contains(NodeFlags::DEPARTING)
        {
            let count = self
                .nodes
                .values()
                .filter(|n| n.flags.contains(NodeFlags::DEPARTING))
                .count();
            if count >= MAX_DEPARTING {
                return Err(ApplyError::TooManyDeparting);
            }
        }
        self.set_flag_subtree(node, NodeFlags::DEPARTING, true);
        self.set_flag_subtree(node, NodeFlags::INERT, true);
        if self
            .nodes
            .get(&node)
            .expect("required node")
            .motions
            .iter()
            .all(Option::is_none)
        {
            self.remove(node)?;
        }
        Ok(())
    }

    fn remove(&mut self, node: NodeId) -> Result<(), ApplyError> {
        self.require(node)?;
        if node == ROOT {
            return Err(ApplyError::RootRemoval);
        }
        let ids = self.subtree(node);
        let parent = self
            .nodes
            .get(&node)
            .expect("required node")
            .parent
            .expect("non-root");
        self.nodes
            .get_mut(&parent)
            .expect("parent")
            .children
            .retain(|id| *id != node);
        for id in ids.into_iter().rev() {
            self.nodes.remove(&id);
            self.push_event(Event::Removed { node: id });
        }
        Ok(())
    }

    fn subtree(&self, root: NodeId) -> Vec<NodeId> {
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

    /// Advance all unfrozen motion to `now`. A backwards timestamp is an
    /// error and leaves the tree untouched. A gap over [`MAX_TICK_GAP`]
    /// settles every motion at its model target before continuing; this is a
    /// deterministic fail-closed response to a stalled output thread.
    pub fn tick(&mut self, now: Duration) -> Result<(), TickError> {
        if now < self.now {
            return Err(TickError::TimeWentBackwards {
                previous: self.now,
                requested: now,
            });
        }
        let huge_gap = now.saturating_sub(self.now) > MAX_TICK_GAP;
        self.now = now;
        let ids: Vec<_> = self.nodes.keys().copied().collect();
        let mut retire = Vec::new();
        let mut finished = Vec::new();
        for id in ids {
            let Some(node) = self.nodes.get_mut(&id) else {
                continue;
            };
            if node.flags.contains(NodeFlags::FROZEN) {
                continue;
            }
            for kind in PropKind::all() {
                let slot = kind.index();
                let Some(mut motion) = node.motions[slot] else {
                    continue;
                };
                let target = node.model.get(kind).values();
                let elapsed = now.saturating_sub(motion.started).as_secs_f32();
                let sample = if huge_gap {
                    livspeil_ui_theme::Sample {
                        value: target,
                        velocity: [0.0; 4],
                        done: true,
                    }
                } else {
                    motion.origin.sample(
                        target,
                        (elapsed - motion.delay.as_secs_f32()).max(0.0),
                        REST,
                    )
                };
                node.shown
                    .set(Prop::from_values(kind, clamp_values(kind, sample.value)));
                motion.velocity = sample.velocity;
                if sample.done {
                    node.shown.set(Prop::from_values(kind, target));
                    node.motions[slot] = None;
                    finished.push(Event::Finished {
                        node: id,
                        prop: kind,
                        tag: motion.tag,
                    });
                } else {
                    node.motions[slot] = Some(motion);
                }
            }
            if node.flags.contains(NodeFlags::DEPARTING) && node.motions.iter().all(Option::is_none)
            {
                retire.push(id);
            }
        }
        for event in finished {
            self.push_event(event);
        }
        for id in retire {
            if self.nodes.contains_key(&id) {
                self.remove(id).expect("retiring node exists");
            }
        }
        Ok(())
    }

    fn push_event(&mut self, event: Event) {
        if self.events.len() == MAX_EVENTS {
            self.events.pop_front();
        }
        self.events.push_back(event);
    }

    /// Drain all currently queued events in FIFO order.
    pub fn take_events(&mut self) -> Vec<Event> {
        self.events.drain(..).collect()
    }
}
