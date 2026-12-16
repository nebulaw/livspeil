// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: MPL-2.0

//! Scene identities and content classification.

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
