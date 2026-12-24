// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! What is measured and shown of a session. Nothing here decides anything.

use super::super::stats::{InputLatency, VblankStats};

/// The session's measurements, and what the Debug mode shows of them.
#[derive(Default)]
pub(in crate::session_host) struct Diagnostics {
    /// Bounded input-to-present diagnostics.
    pub(in crate::session_host) input_latency: InputLatency,
    /// Output vblank sequence diagnostics.
    pub(in crate::session_host) vblank: VblankStats,
    /// The Debug mode's Timing tab, answered at the next frame drawn.
    pub(in crate::session_host) timing: crate::mode::HostReport,
    /// The damage tint drawn last frame (Show damage), drawn over next.
    pub(in crate::session_host) tint: Vec<livspeil_ui_layout::Rect>,
    /// The Debug mode's timeline, and the missed vblanks counted by the
    /// last mark.
    pub(in crate::session_host) timeline: crate::mode::Timeline,
    pub(in crate::session_host) missed_marked: u64,
}
