// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! What is measured of a session. Nothing here decides anything.

use super::super::stats::{InputLatency, VblankStats};

/// The session's measurements.
#[derive(Default)]
pub(in crate::session_host) struct Diagnostics {
    /// Bounded input-to-present diagnostics.
    pub(in crate::session_host) input_latency: InputLatency,
    /// Output vblank sequence diagnostics.
    pub(in crate::session_host) vblank: VblankStats,
}
