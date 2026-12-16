// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: MPL-2.0

//! A headless retained scene for the compositor core (D104, Stage 1/S2).
//!
//! [`Tree`] is the sole owner of scene topology, model values and the values
//! currently seen on screen. A caller submits a batch of [`Change`] values;
//! the batch is validated and applied atomically, so a rejected shell or Desk
//! request cannot leave a half-reparented scene. The tree never reads a
//! clock, draws, calls user code or touches a platform API. The caller passes
//! monotonic [`Duration`] values to [`Tree::tick`].
//!
//! Every property has one model value and, while it is moving, one seen value
//! and velocity. A new animation starts from the seen value, not the previous
//! target. Motion is evaluated by the shared [`livspeil_ui_theme::Motion`]
//! evaluator. Departing nodes are bounded and events are a bounded queue, so
//! a client repeatedly opening and closing windows cannot grow compositor
//! state without limit.
//!
//! This crate intentionally does not know about Desk surfaces, Wayland
//! buffers, GPU objects or the Shell process. Those adapters belong in later
//! stages. In particular, Floor's `FloorSender` is not reused as a wire
//! protocol: this scene contains only owned, serializable data and is
//! `Send + Sync`.

#![forbid(unsafe_code)]

use std::collections::{BTreeMap, VecDeque};
use std::fmt;
use std::time::Duration;

use livspeil_ui_layout::{Rect, Vec2};
use livspeil_ui_theme::{Motion, MotionClass, MotionConfig, MotionSpec, PropertyKind, Rest, Style};

mod ledger;
mod output;
mod presentation;
mod trace;

pub use ledger::{
    ContentLedger, LedgerError, LedgerStats, MAX_CONTENT_PER_SUBMISSION, MAX_PENDING_SUBMISSIONS,
    OutputTarget, PresentedContent, ReleaseReason, ReleasedSubmission, SharedContent,
    ShownSubmission, Submission, SubmissionId, SubmitResult, shared_content,
};
pub use output::{
    OutputController, OutputEpoch, OutputError, OutputPlan, OutputStats, Settled, Terminal,
};
pub use presentation::{
    ContentKind, Covering, PresentDecision, Presenter, PresenterConfig, PresenterError,
    PresenterInput, RefreshMode, Route, WaitReason,
};
pub use trace::{
    Begun, DropReason, FrameRecord, FrameState, FrameTrace, MAX_COMPLETED_ENTRIES,
    MAX_COMPLETED_FRAMES, MAX_OPEN_FRAMES, TraceError, TraceFrameId, TraceOutcome, TraceStats,
};

/// The root node is reserved and cannot be created or removed by a caller.
pub const ROOT: NodeId = NodeId(0);
/// The maximum number of nodes kept after they start leaving.
pub const MAX_DEPARTING: usize = 64;
/// The maximum number of queued scene events.
pub const MAX_EVENTS: usize = 1024;
/// A tick gap larger than this settles all motion instead of extrapolating it.
pub const MAX_TICK_GAP: Duration = Duration::from_secs(60);
const MAX_CHANGES: usize = 4096;
const MAX_DELAY: Duration = Duration::from_secs(60);
const MAX_COORD: f32 = 10_000_000.0;
const MAX_SCALE: f32 = 1000.0;
const MAX_RADIUS: f32 = 10_000_000.0;
const REST: Rest = Rest {
    distance: 0.001,
    speed: 0.02,
};

/// A stable scene node identity. Zero is the reserved root.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct NodeId(pub u64);

/// An application-owned content identity. Zero is invalid for content-bearing
/// nodes; the compositor does not interpret the identity.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ContentId(pub u64);

/// A caller-chosen tag returned with motion events.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Tag(pub u64);

/// Content classification for a node. The compositor moves the node but does
/// not own or inspect the referenced content.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Content {
    /// A grouping node with no pixels of its own.
    Group,
    /// A client surface or a shell surface.
    Surface(ContentId),
    /// A compositor-owned finished picture, such as a frame or shadow.
    Picture(ContentId),
}

/// The closed set of properties the retained scene can animate.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PropKind {
    /// Position and size in the parent's logical coordinate space.
    Frame,
    /// Translation applied after the frame.
    Translate,
    /// X/Y scale.
    Scale,
    /// Opacity in `0..=1`.
    Opacity,
    /// Additional dim amount in `0..=1`.
    Dim,
    /// Uniform corner radius in logical pixels.
    Radius,
    /// Clip rectangle in the parent's logical coordinate space.
    Clip,
}

impl PropKind {
    const COUNT: usize = 7;

    const ALL: [Self; Self::COUNT] = [
        Self::Frame,
        Self::Translate,
        Self::Scale,
        Self::Opacity,
        Self::Dim,
        Self::Radius,
        Self::Clip,
    ];

    fn index(self) -> usize {
        match self {
            Self::Frame => 0,
            Self::Translate => 1,
            Self::Scale => 2,
            Self::Opacity => 3,
            Self::Dim => 4,
            Self::Radius => 5,
            Self::Clip => 6,
        }
    }

    /// Every property in stable order.
    #[must_use]
    pub const fn all() -> [Self; Self::COUNT] {
        Self::ALL
    }

    fn property_kind(self) -> PropertyKind {
        match self {
            Self::Opacity | Self::Dim | Self::Radius => PropertyKind::Appearance,
            Self::Frame | Self::Translate | Self::Scale | Self::Clip => PropertyKind::Movement,
        }
    }
}

/// A property value. Its variant is also its property key, which prevents a
/// caller from accidentally setting a frame with a scale value.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Prop {
    /// Position and size.
    Frame(Rect),
    /// Translation.
    Translate(Vec2),
    /// X/Y scale.
    Scale(Vec2),
    /// Opacity, clamped to `0..=1`.
    Opacity(f32),
    /// Dim amount, clamped to `0..=1`.
    Dim(f32),
    /// Corner radius, clamped to a finite non-negative value.
    Radius(f32),
    /// Clip rectangle.
    Clip(Rect),
}

impl Prop {
    /// The property key represented by this value.
    #[must_use]
    pub const fn kind(self) -> PropKind {
        match self {
            Self::Frame(_) => PropKind::Frame,
            Self::Translate(_) => PropKind::Translate,
            Self::Scale(_) => PropKind::Scale,
            Self::Opacity(_) => PropKind::Opacity,
            Self::Dim(_) => PropKind::Dim,
            Self::Radius(_) => PropKind::Radius,
            Self::Clip(_) => PropKind::Clip,
        }
    }

    fn values(self) -> [f32; 4] {
        match self {
            Self::Frame(r) | Self::Clip(r) => [r.x, r.y, r.width, r.height],
            Self::Translate(v) | Self::Scale(v) => [v.x, v.y, 0.0, 0.0],
            Self::Opacity(v) | Self::Dim(v) | Self::Radius(v) => [v, 0.0, 0.0, 0.0],
        }
    }

    fn from_values(kind: PropKind, v: [f32; 4]) -> Self {
        match kind {
            PropKind::Frame => Self::Frame(Rect::new(v[0], v[1], v[2], v[3])),
            PropKind::Translate => Self::Translate(Vec2::new(v[0], v[1])),
            PropKind::Scale => Self::Scale(Vec2::new(v[0], v[1])),
            PropKind::Opacity => Self::Opacity(v[0]),
            PropKind::Dim => Self::Dim(v[0]),
            PropKind::Radius => Self::Radius(v[0]),
            PropKind::Clip => Self::Clip(Rect::new(v[0], v[1], v[2], v[3])),
        }
    }

    fn sanitize(self) -> Result<Self, ApplyError> {
        let values = self.values();
        if values.iter().any(|v| !v.is_finite()) {
            return Err(ApplyError::NonFiniteProperty(self.kind()));
        }
        let clamp_coord = |v: f32| v.clamp(-MAX_COORD, MAX_COORD);
        let out = match self {
            Self::Frame(r) => Self::Frame(Rect::new(
                clamp_coord(r.x),
                clamp_coord(r.y),
                r.width.clamp(0.0, MAX_COORD),
                r.height.clamp(0.0, MAX_COORD),
            )),
            Self::Translate(v) => Self::Translate(Vec2::new(clamp_coord(v.x), clamp_coord(v.y))),
            Self::Scale(v) => Self::Scale(Vec2::new(
                v.x.clamp(0.0, MAX_SCALE),
                v.y.clamp(0.0, MAX_SCALE),
            )),
            Self::Opacity(v) => Self::Opacity(v.clamp(0.0, 1.0)),
            Self::Dim(v) => Self::Dim(v.clamp(0.0, 1.0)),
            Self::Radius(v) => Self::Radius(v.clamp(0.0, MAX_RADIUS)),
            Self::Clip(r) => Self::Clip(Rect::new(
                clamp_coord(r.x),
                clamp_coord(r.y),
                r.width.clamp(0.0, MAX_COORD),
                r.height.clamp(0.0, MAX_COORD),
            )),
        };
        Ok(out)
    }
}

/// Four-component velocity. Only the components used by the property matter.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Velocity(pub [f32; 4]);

impl Velocity {
    /// Zero velocity.
    pub const ZERO: Self = Self([0.0; 4]);
}

/// How a property update should be applied.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum How {
    /// Set the model and seen values immediately.
    Now,
    /// Set the model immediately and move the seen value toward it.
    Animate {
        /// The semantic reason for choosing a motion profile.
        kind: ChangeKind,
        /// Velocity at the instant the change is accepted.
        velocity: Velocity,
        /// Delay before the property begins moving.
        delay: Duration,
        /// Correlates the resulting event with a caller operation.
        tag: Tag,
    },
}

/// Semantic motion categories used to select a configured style.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChangeKind {
    /// A node appeared.
    Open,
    /// A node is leaving.
    Close,
    /// A node moved between groups or workspaces.
    Send,
    /// A node moved.
    Move,
    /// A node changed size.
    Resize,
    /// The shown workspace changed.
    Workspace,
    /// Appearance changed.
    Fade,
}

impl ChangeKind {
    fn class(self) -> MotionClass {
        match self {
            Self::Open | Self::Close | Self::Fade => MotionClass::Micro,
            Self::Send | Self::Move | Self::Resize => MotionClass::Standard,
            Self::Workspace => MotionClass::Large,
        }
    }
}

/// A batch operation on the scene.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Change {
    /// Create a node below `parent` with default properties.
    Create {
        /// New identity; must not be the root or an existing node.
        node: NodeId,
        /// Existing parent.
        parent: NodeId,
        /// Node content classification.
        content: Content,
    },
    /// Move a node to another parent.
    Reparent {
        /// Node to move.
        node: NodeId,
        /// New parent.
        parent: NodeId,
    },
    /// Change one property.
    Set {
        /// Node to change.
        node: NodeId,
        /// New target value.
        prop: Prop,
        /// Immediate or animated application.
        how: How,
    },
    /// Pause or resume all motion under a node.
    Freeze {
        /// Subtree root.
        node: NodeId,
        /// Whether the subtree is frozen.
        frozen: bool,
    },
    /// Replace the node's compositor flags.
    Flags {
        /// Node to update.
        node: NodeId,
        /// New flags.
        flags: NodeFlags,
    },
    /// Mark a node as leaving. It becomes inert and is removed after motion.
    Retire {
        /// Node to retire.
        node: NodeId,
    },
    /// Remove a node and its subtree immediately.
    Remove {
        /// Node to remove.
        node: NodeId,
    },
}

/// Flags owned by the compositor core.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct NodeFlags(u32);

impl NodeFlags {
    /// The node does not receive hit testing while it leaves.
    pub const INERT: Self = Self(1 << 0);
    /// The node's animation is paused.
    pub const FROZEN: Self = Self(1 << 1);
    /// The node is departing.
    pub const DEPARTING: Self = Self(1 << 2);

    /// No flags.
    pub const NONE: Self = Self(0);

    /// Whether all bits in `other` are present.
    #[must_use]
    pub const fn contains(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }
}

/// A fact emitted by motion or lifecycle changes. Events never invoke code;
/// the owner drains them with [`Tree::take_events`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    /// A property reached its target.
    Finished {
        /// Node whose property settled.
        node: NodeId,
        /// Property that settled.
        prop: PropKind,
        /// Caller tag.
        tag: Tag,
    },
    /// A running property was replaced before reaching its target.
    Cancelled {
        /// Node whose property was replaced.
        node: NodeId,
        /// Property that was running.
        prop: PropKind,
        /// Caller tag of the replaced motion.
        tag: Tag,
    },
    /// A node and its subtree were removed.
    Removed {
        /// Removed node.
        node: NodeId,
    },
}

/// Why an atomic change batch was rejected.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ApplyError {
    /// The batch exceeds the bounded validation budget.
    TooManyChanges,
    /// The node does not exist.
    UnknownNode(NodeId),
    /// A create operation reuses an id.
    DuplicateNode(NodeId),
    /// The root is immutable.
    RootRemoval,
    /// A reparent would create a cycle.
    Cycle { node: NodeId, parent: NodeId },
    /// The requested parent does not exist.
    MissingParent(NodeId),
    /// A content identity is invalid.
    InvalidContent(ContentId),
    /// A property value has NaN or infinity.
    NonFiniteProperty(PropKind),
    /// The property and its value variant do not agree.
    PropertyMismatch {
        expected: PropKind,
        actual: PropKind,
    },
    /// Motion contains invalid delay or velocity.
    InvalidMotion,
    /// Too many nodes are currently leaving.
    TooManyDeparting,
}

impl fmt::Display for ApplyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{self:?}")
    }
}

impl std::error::Error for ApplyError {}

/// Why a time step was rejected.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TickError {
    /// Time must be monotonic.
    TimeWentBackwards {
        previous: Duration,
        requested: Duration,
    },
}

/// The complete model and seen values for one node.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Properties {
    values: [Prop; PropKind::COUNT],
}

impl Properties {
    /// Read a property.
    #[must_use]
    pub fn get(&self, kind: PropKind) -> Prop {
        self.values[kind.index()]
    }

    /// Read every property in the stable [`PropKind::all`] order.
    #[must_use]
    pub const fn all(&self) -> [Prop; PropKind::COUNT] {
        self.values
    }

    fn set(&mut self, prop: Prop) {
        self.values[prop.kind().index()] = prop;
    }
}

impl Default for Properties {
    fn default() -> Self {
        Self {
            values: [
                Prop::Frame(Rect::ZERO),
                Prop::Translate(Vec2::ZERO),
                Prop::Scale(Vec2::new(1.0, 1.0)),
                Prop::Opacity(1.0),
                Prop::Dim(0.0),
                Prop::Radius(0.0),
                Prop::Clip(Rect::ZERO),
            ],
        }
    }
}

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
    from: [f32; 4],
    velocity: [f32; 4],
    style: Style,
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
                self.set_flag_subtree(node, NodeFlags::FROZEN, frozen);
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
            node_ref.motions[slot] = Some(MotionState {
                from,
                velocity,
                style,
                started: self.now,
                delay,
                tag,
            });
        }
        Ok(())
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
                    Motion {
                        from: motion.from,
                        velocity: motion.velocity,
                        style: motion.style,
                    }
                    .sample(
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

fn clamp_values(kind: PropKind, mut values: [f32; 4]) -> [f32; 4] {
    let sanitize = |v: f32, max: f32| {
        if v.is_finite() {
            v.clamp(-max, max)
        } else {
            0.0
        }
    };
    match kind {
        PropKind::Frame | PropKind::Clip => {
            values[0] = sanitize(values[0], MAX_COORD);
            values[1] = sanitize(values[1], MAX_COORD);
            values[2] = if values[2].is_finite() {
                values[2].clamp(0.0, MAX_COORD)
            } else {
                0.0
            };
            values[3] = if values[3].is_finite() {
                values[3].clamp(0.0, MAX_COORD)
            } else {
                0.0
            };
        }
        PropKind::Translate => {
            values[0] = sanitize(values[0], MAX_COORD);
            values[1] = sanitize(values[1], MAX_COORD);
        }
        PropKind::Scale => {
            values[0] = values[0].clamp(0.0, MAX_SCALE);
            values[1] = values[1].clamp(0.0, MAX_SCALE);
        }
        PropKind::Opacity | PropKind::Dim => values[0] = values[0].clamp(0.0, 1.0),
        PropKind::Radius => values[0] = values[0].clamp(0.0, MAX_RADIUS),
    }
    values
}

#[cfg(test)]
mod tests {
    use super::*;

    fn create(node: u64) -> Change {
        Change::Create {
            node: NodeId(node),
            parent: ROOT,
            content: Content::Surface(ContentId(node)),
        }
    }

    fn frame(node: u64, x: f32, how: How) -> Change {
        Change::Set {
            node: NodeId(node),
            prop: Prop::Frame(Rect::new(x, 0.0, 100.0, 100.0)),
            how,
        }
    }

    #[test]
    fn a_batch_is_atomic_including_events() {
        let mut tree = Tree::new();
        tree.apply([create(1)]).unwrap();
        tree.apply([frame(1, 10.0, How::Now)]).unwrap();
        let before = tree.flatten();
        let events = tree.take_events();
        let error = tree.apply([frame(1, 20.0, How::Now), Change::Remove { node: ROOT }]);
        assert_eq!(error, Err(ApplyError::RootRemoval));
        assert_eq!(tree.flatten(), before);
        assert!(tree.take_events().is_empty());
        assert!(events.is_empty());
    }

    #[test]
    fn invalid_ids_cycles_and_content_are_rejected() {
        let mut tree = Tree::new();
        assert_eq!(
            tree.apply([create(1), create(1)]),
            Err(ApplyError::DuplicateNode(NodeId(1)))
        );
        assert_eq!(
            tree.apply([Change::Create {
                node: NodeId(1),
                parent: NodeId(99),
                content: Content::Group
            }]),
            Err(ApplyError::MissingParent(NodeId(99)))
        );
        tree.apply([
            create(1),
            Change::Create {
                node: NodeId(2),
                parent: NodeId(1),
                content: Content::Group,
            },
        ])
        .unwrap();
        assert_eq!(
            tree.apply([Change::Reparent {
                node: NodeId(1),
                parent: NodeId(2)
            }]),
            Err(ApplyError::Cycle {
                node: NodeId(1),
                parent: NodeId(2)
            })
        );
        assert_eq!(
            tree.apply([Change::Create {
                node: NodeId(3),
                parent: ROOT,
                content: Content::Picture(ContentId(0))
            }]),
            Err(ApplyError::InvalidContent(ContentId(0)))
        );
    }

    #[test]
    fn non_finite_input_is_rejected_and_out_of_range_input_is_clamped() {
        let mut tree = Tree::new();
        tree.apply([create(1)]).unwrap();
        assert!(matches!(
            tree.apply([frame(1, f32::NAN, How::Now)]),
            Err(ApplyError::NonFiniteProperty(PropKind::Frame))
        ));
        tree.apply([frame(1, f32::MAX, How::Now)]).unwrap();
        assert_eq!(
            tree.model(NodeId(1), PropKind::Frame).unwrap(),
            Prop::Frame(Rect::new(MAX_COORD, 0.0, 100.0, 100.0))
        );
    }

    #[test]
    fn a_retarget_starts_from_the_seen_value_and_velocity() {
        let mut tree = Tree::new();
        tree.apply([create(1), frame(1, 0.0, How::Now)]).unwrap();
        tree.apply([frame(
            1,
            100.0,
            How::Animate {
                kind: ChangeKind::Move,
                velocity: Velocity::ZERO,
                delay: Duration::ZERO,
                tag: Tag(1),
            },
        )])
        .unwrap();
        tree.tick(Duration::from_millis(80)).unwrap();
        let seen = tree.shown(NodeId(1), PropKind::Frame).unwrap();
        tree.apply([frame(
            1,
            200.0,
            How::Animate {
                kind: ChangeKind::Move,
                velocity: Velocity::ZERO,
                delay: Duration::ZERO,
                tag: Tag(2),
            },
        )])
        .unwrap();
        assert_eq!(tree.shown(NodeId(1), PropKind::Frame).unwrap(), seen);
    }

    #[test]
    fn backwards_time_is_rejected_and_a_huge_gap_settles() {
        let mut tree = Tree::new();
        tree.apply([
            create(1),
            frame(
                1,
                100.0,
                How::Animate {
                    kind: ChangeKind::Move,
                    velocity: Velocity::ZERO,
                    delay: Duration::ZERO,
                    tag: Tag(1),
                },
            ),
        ])
        .unwrap();
        assert_eq!(tree.tick(Duration::from_secs(1)), Ok(()));
        let before = tree.flatten();
        assert!(matches!(
            tree.tick(Duration::from_millis(500)),
            Err(TickError::TimeWentBackwards { .. })
        ));
        assert_eq!(tree.flatten(), before);
        tree.tick(Duration::from_secs(100)).unwrap();
        assert_eq!(
            tree.model(NodeId(1), PropKind::Frame),
            tree.shown(NodeId(1), PropKind::Frame)
        );
    }

    #[test]
    fn departing_nodes_are_bounded_and_removed_after_motion() {
        let mut tree = Tree::new();
        for id in 1..=MAX_DEPARTING as u64 {
            tree.apply([create(id)]).unwrap();
            tree.apply([frame(
                id,
                100.0,
                How::Animate {
                    kind: ChangeKind::Close,
                    velocity: Velocity::ZERO,
                    delay: Duration::ZERO,
                    tag: Tag(id),
                },
            )])
            .unwrap();
            tree.apply([Change::Retire { node: NodeId(id) }]).unwrap();
        }
        assert_eq!(
            tree.apply([
                Change::Create {
                    node: NodeId(1000),
                    parent: ROOT,
                    content: Content::Group
                },
                Change::Retire { node: NodeId(1000) },
            ]),
            Err(ApplyError::TooManyDeparting)
        );
        assert_eq!(tree.flatten().len(), MAX_DEPARTING + 1);
        tree.tick(Duration::from_secs(1)).unwrap();
        assert_eq!(tree.flatten().len(), 1);
    }

    #[test]
    fn send_sync_and_reduce_motion_are_safe() {
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<Tree>();
        let config = MotionConfig {
            reduce_motion: true,
            ..MotionConfig::default()
        };
        let mut tree = Tree::with_motion(config);
        tree.apply([
            create(1),
            frame(
                1,
                10.0,
                How::Animate {
                    kind: ChangeKind::Move,
                    velocity: Velocity::ZERO,
                    delay: Duration::ZERO,
                    tag: Tag(7),
                },
            ),
        ])
        .unwrap();
        assert_eq!(
            tree.model(NodeId(1), PropKind::Frame),
            tree.shown(NodeId(1), PropKind::Frame)
        );
    }
}
