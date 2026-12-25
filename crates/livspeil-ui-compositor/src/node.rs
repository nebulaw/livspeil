// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: MPL-2.0

//! One scene node and the motion state of its properties. Everything here
//! works on a single `&mut Node`; topology and indexes live in the tree.

use std::time::Duration;

use livspeil_ui_theme::{Motion, Sample, Style};

use crate::events::EventQueue;
use crate::props::clamp_values;
use crate::{Content, Event, NodeFlags, NodeId, Prop, PropKind, Properties, REST, Tag};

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
pub(crate) struct MotionState {
    /// Where the motion began and how it moves; immutable once started, so
    /// every sample is a pure function of the elapsed time.
    pub(crate) origin: Motion<[f32; 4]>,
    /// The velocity at the last tick (the origin's until the first one).
    pub(crate) velocity: [f32; 4],
    pub(crate) started: Duration,
    pub(crate) delay: Duration,
    pub(crate) tag: Tag,
}

/// A validated animated change, ready to start on a node.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Plan {
    pub(crate) style: Style,
    /// `None` continues the running velocity; `Some` replaces it.
    pub(crate) velocity: Option<[f32; 4]>,
    pub(crate) delay: Duration,
    pub(crate) tag: Tag,
    /// The resolved `interrupt` (D106): land the property's old motion first.
    pub(crate) finish_old: bool,
}

#[derive(Clone, Debug)]
pub(crate) struct Node {
    pub(crate) parent: Option<NodeId>,
    pub(crate) children: Vec<NodeId>,
    pub(crate) content: Content,
    pub(crate) model: Properties,
    pub(crate) shown: Properties,
    pub(crate) motions: [Option<MotionState>; PropKind::COUNT],
    pub(crate) flags: NodeFlags,
    /// When this node's clock stopped, while it is frozen.
    pub(crate) frozen_at: Option<Duration>,
}

impl Node {
    pub(crate) fn new(parent: Option<NodeId>, content: Content) -> Self {
        Self {
            parent,
            children: Vec::new(),
            content,
            model: Properties::default(),
            shown: Properties::default(),
            motions: [None; PropKind::COUNT],
            flags: NodeFlags::NONE,
            frozen_at: None,
        }
    }

    pub(crate) fn is_animating(&self) -> bool {
        self.motions.iter().any(Option::is_some)
    }

    /// Set model and seen values at once, cancelling any running motion.
    pub(crate) fn set_now(&mut self, id: NodeId, prop: Prop, events: &mut Vec<Event>) {
        let kind = prop.kind();
        if let Some(old) = self.motions[kind.index()].take() {
            events.push(Event::Cancelled {
                node: id,
                prop: kind,
                tag: old.tag,
            });
        }
        self.model.set(prop);
        self.shown.set(prop);
    }

    /// Start moving the seen value toward `prop`. The new motion begins at the
    /// seen value; its velocity is the running one unless the caller supplied
    /// one (a gesture release, possibly exactly zero), which replaces it. With
    /// `interrupt = finish` the new motion lands the old one at its target first, which is an
    /// arrival (`Finished`), and starts from the caller's velocity only.
    pub(crate) fn retarget(
        &mut self,
        id: NodeId,
        prop: Prop,
        plan: Plan,
        now: Duration,
        events: &mut Vec<Event>,
    ) {
        let kind = prop.kind();
        let slot = kind.index();
        let old = self.motions[slot];
        let finish_old = plan.finish_old && old.is_some() && !self.flags.contains(NodeFlags::INERT);
        if let Some(old) = old {
            let (node, prop, tag) = (id, kind, old.tag);
            events.push(if finish_old {
                Event::Finished { node, prop, tag }
            } else {
                Event::Cancelled { node, prop, tag }
            });
        }
        if finish_old {
            self.shown.set(self.model.get(kind));
        }
        let from = self.shown.get(kind).values();
        let velocity = match (plan.velocity, old) {
            (Some(v), _) => v,
            (None, Some(old)) if !finish_old => old.velocity,
            (None, _) => [0.0; 4],
        };
        self.model.set(prop);
        if plan.style.is_instant() {
            self.shown.set(prop);
            self.motions[slot] = None;
            events.push(Event::Finished {
                node: id,
                prop: kind,
                tag: plan.tag,
            });
        } else {
            // A frozen node's clock is stopped at `frozen_at`; a motion
            // started meanwhile begins there, and thawing shifts it.
            self.motions[slot] = Some(MotionState {
                origin: Motion {
                    from,
                    velocity,
                    style: plan.style,
                },
                // Nothing moves during a delay, so it has no velocity yet.
                velocity: if plan.delay.is_zero() {
                    velocity
                } else {
                    [0.0; 4]
                },
                started: self.frozen_at.unwrap_or(now),
                delay: plan.delay,
                tag: plan.tag,
            });
        }
    }

    /// The seen value of `kind` at `at`, a time that is not before now.
    pub(crate) fn shown_at(&self, kind: PropKind, at: Duration) -> Prop {
        let running = self.motions[kind.index()].filter(|_| self.frozen_at.is_none());
        let Some(motion) = running else {
            return self.shown.get(kind);
        };
        let target = self.model.get(kind).values();
        let elapsed = at.saturating_sub(motion.started);
        let t = elapsed.saturating_sub(motion.delay).as_secs_f32();
        let sample = motion.origin.sample(target, t, REST);
        if sample.done {
            self.model.get(kind)
        } else {
            Prop::from_values(kind, clamp_values(kind, sample.value))
        }
    }

    /// Stop or restart this node's clock. Thawing moves every motion's start
    /// forward by the time spent frozen, so it continues where it stopped.
    pub(crate) fn freeze(&mut self, now: Duration, frozen: bool) {
        if frozen {
            self.frozen_at.get_or_insert(now);
            self.flags.0 |= NodeFlags::FROZEN.0;
        } else {
            if let Some(at) = self.frozen_at.take() {
                let paused = now.saturating_sub(at);
                for motion in self.motions.iter_mut().flatten() {
                    motion.started += paused;
                }
            }
            self.flags.0 &= !NodeFlags::FROZEN.0;
        }
    }

    /// Move every running property to `now`; a settled one emits `Finished`.
    /// A frozen node does not move. With `settle`, every motion jumps to its
    /// target (a stalled clock). Allocates nothing. Returns whether the clock
    /// ran, that is, whether the node may be seen differently now.
    pub(crate) fn advance(
        &mut self,
        id: NodeId,
        now: Duration,
        settle: bool,
        out: &mut EventQueue,
    ) -> bool {
        if self.flags.contains(NodeFlags::FROZEN) {
            return false;
        }
        for kind in PropKind::all() {
            let slot = kind.index();
            let Some(mut motion) = self.motions[slot] else {
                continue;
            };
            let target = self.model.get(kind).values();
            let sample = if settle {
                Sample {
                    value: target,
                    velocity: [0.0; 4],
                    done: true,
                }
            } else {
                let elapsed = now.saturating_sub(motion.started);
                let t = elapsed.saturating_sub(motion.delay).as_secs_f32();
                let mut sample = motion.origin.sample(target, t, REST);
                if elapsed < motion.delay {
                    sample.velocity = [0.0; 4];
                }
                sample
            };
            if sample.done {
                self.shown.set(Prop::from_values(kind, target));
                self.motions[slot] = None;
                out.push(Event::Finished {
                    node: id,
                    prop: kind,
                    tag: motion.tag,
                });
            } else {
                self.shown
                    .set(Prop::from_values(kind, clamp_values(kind, sample.value)));
                motion.velocity = sample.velocity;
                self.motions[slot] = Some(motion);
            }
        }
        true
    }
}
