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
//! Batches run under an undo journal, so a commit costs the batch and the
//! nodes it touches, and a failed batch restores the scene exactly. Ids only
//! grow: a removed id is never reused, and one create may not jump more than
//! [`MAX_ID_JUMP`] above the highest id so far. Producer-chosen ids are a
//! stage 4 convenience; stage 5 replaces them with compositor-allocated ids
//! (a producer cookie mapped to an internal monotonic id) so a restarted
//! shell can recover its scene.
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
// A bookkeeping slip must end one batch with an error, never the session (D97).
#![cfg_attr(not(test), deny(clippy::expect_used, clippy::unwrap_used))]

use std::time::Duration;

use livspeil_ui_theme::Rest;

mod apply;
mod change;
mod events;
mod ids;
mod ledger;
mod node;
mod output;
mod presentation;
mod props;
mod trace;
mod tree;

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
/// The maximum number of nodes kept after they start leaving, the whole
/// subtree of each leaving node included.
pub const MAX_DEPARTING: usize = 64;
/// The maximum number of queued scene events.
pub const MAX_EVENTS: usize = 1024;
/// A tick gap larger than this settles all motion instead of extrapolating it.
pub const MAX_TICK_GAP: Duration = Duration::from_secs(60);
/// The maximum number of nodes in a tree, the root included.
pub const MAX_NODES: usize = 65_536;
/// How far above the highest id ever created a new node's id may be.
pub const MAX_ID_JUMP: u64 = MAX_CHANGES as u64;
pub(crate) const MAX_CHANGES: usize = 4096;
const MAX_DELAY: Duration = Duration::from_secs(60);
const MAX_COORD: f32 = 10_000_000.0;
const MAX_SCALE: f32 = 1000.0;
const MAX_RADIUS: f32 = 10_000_000.0;
const REST: Rest = Rest {
    distance: 0.001,
    speed: 0.02,
};

pub use change::{ApplyError, Change, ChangeKind, Event, How, NodeFlags, TickError};
pub use events::Events;
pub use ids::{Content, ContentId, NodeId, Tag};
pub use node::FlatNode;
pub use props::{Prop, PropKind, Properties, Velocity};
pub use tree::Tree;

#[cfg(test)]
mod tests;

#[cfg(test)]
mod motion_tests;

#[cfg(test)]
mod hostile_tests;
