// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: MPL-2.0

//! The change vocabulary: batch operations, how they animate, events and errors.

use std::fmt;
use std::time::Duration;

use livspeil_ui_theme::MotionClass;

use crate::{Content, ContentId, NodeId, Prop, PropKind, Tag, Velocity};

/// How a property update should be applied.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum How {
    /// Set the model and seen values immediately.
    Now,
    /// Set the model immediately and move the seen value toward it.
    Animate {
        /// The semantic reason for choosing a motion profile.
        kind: ChangeKind,
        /// Velocity at the instant the change is accepted. `None` continues
        /// the running velocity of a motion this replaces (none running:
        /// starts at rest); `Some` replaces it, so a release at exactly zero
        /// (`Some(Velocity::ZERO)`) starts from rest.
        velocity: Option<Velocity>,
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
    pub(crate) fn class(self) -> MotionClass {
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
    /// Replace the node's caller-owned flags (inert). The frozen and
    /// departing bits belong to `Freeze` and `Retire` and are rejected here.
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
pub struct NodeFlags(pub(crate) u32);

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
    /// Motion contains invalid delay or velocity.
    InvalidMotion,
    /// Too many nodes are currently leaving (the whole subtree counts).
    TooManyDeparting,
    /// The tree is at [`crate::MAX_NODES`].
    TooManyNodes,
    /// The id is not above every id ever created. Ids only grow, so a removed
    /// id is never reused (see [`crate::Tree::next_id`]).
    ReusedNode(NodeId),
    /// The id is more than [`crate::MAX_ID_JUMP`] above the highest id ever
    /// created; one hostile create must not use up the id space.
    IdTooFar(NodeId),
    /// The node, or the parent it would join, is leaving and cannot change
    /// parent or gain children.
    Departing(NodeId),
    /// The flags request sets a bit the scene owns (frozen, departing).
    ReservedFlags(NodeId),
}

impl fmt::Display for ApplyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooManyChanges => write!(f, "the batch has too many changes"),
            Self::UnknownNode(n) => write!(f, "node {} does not exist", n.0),
            Self::DuplicateNode(n) => write!(f, "node {} already exists", n.0),
            Self::RootRemoval => write!(f, "the root cannot be changed this way"),
            Self::Cycle { node, parent } => {
                write!(
                    f,
                    "node {} cannot move below its own subtree ({})",
                    node.0, parent.0
                )
            }
            Self::MissingParent(n) => write!(f, "parent {} does not exist", n.0),
            Self::InvalidContent(c) => write!(f, "content id {} is invalid", c.0),
            Self::NonFiniteProperty(k) => write!(f, "{k:?} is not a finite number"),
            Self::InvalidMotion => write!(f, "the motion has an invalid delay or velocity"),
            Self::TooManyDeparting => write!(f, "too many nodes are leaving"),
            Self::TooManyNodes => write!(f, "the scene is full"),
            Self::ReusedNode(n) => write!(f, "node id {} was used before", n.0),
            Self::IdTooFar(n) => write!(f, "node id {} is too far above the last id", n.0),
            Self::Departing(n) => write!(f, "node {} is leaving", n.0),
            Self::ReservedFlags(n) => write!(f, "node {} flags set scene-owned bits", n.0),
        }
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

impl fmt::Display for TickError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TimeWentBackwards {
                previous,
                requested,
            } => write!(f, "time went backwards from {previous:?} to {requested:?}"),
        }
    }
}

impl std::error::Error for TickError {}
