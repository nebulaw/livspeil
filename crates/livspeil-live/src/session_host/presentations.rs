// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The words of the output controller and of the Floor about frames, one for the
//! other, and the sampled log of what became of each window's content. What a
//! frame is and whether it ended is the controller's to know
//! ([`livspeil_ui_compositor::Flights`]); nothing here remembers a frame.

use std::collections::HashMap;

use livspeil_floor::server::{PresentedWindow, WindowId};
use livspeil_floor::session::Frame;
use livspeil_ui_compositor::{ContentId, Draft, NodeId, OutputTarget, PresentedContent};

/// The windows whose events are counted for the log. A client must not make
/// diagnostics grow by opening windows for ever.
const MAX_LOGGED_WINDOWS: usize = 4096;

/// Whether the `count`th event of a kind is logged: the first few, then each
/// power of two, so a storm costs a logarithmic number of lines.
pub(super) fn sampled(count: u64) -> bool {
    count <= 4 || count.is_power_of_two()
}

/// What of the output carries `frame`.
pub(super) fn target(frame: Frame) -> OutputTarget {
    match frame {
        // A screen has a handful of buffers; the fallback is never reached.
        Frame::Buffer(id) => OutputTarget::Buffer(u64::try_from(id).unwrap_or(u64::MAX)),
        Frame::Client(id) => OutputTarget::Client(ContentId(id)),
    }
}

/// A frame that shows `windows`, in whatever order (the visible ones come in
/// stacking order).
pub(super) fn draft(windows: &[PresentedWindow]) -> Draft {
    Draft::new(windows.iter().map(|window| PresentedContent {
        surface: NodeId(window.window.0),
        generation: window.generation,
        zero_copy: window.zero_copy,
    }))
}

/// `content` as the Floor names it.
pub(super) fn windows(content: &[PresentedContent]) -> Vec<PresentedWindow> {
    let window = |content: &PresentedContent| PresentedWindow {
        window: WindowId(content.surface.0),
        generation: content.generation,
        zero_copy: content.zero_copy,
    };
    content.iter().map(window).collect()
}

/// The sampled log of the windows in frames.
#[derive(Debug, Default)]
pub(super) struct IdentityLog {
    counts: HashMap<WindowId, u64>,
    /// Events of windows past [`MAX_LOGGED_WINDOWS`].
    suppressed: u64,
}

impl IdentityLog {
    /// `event` happened to `content`, which `frame` carried.
    pub(super) fn note(
        &mut self,
        session_id: u64,
        frame: Frame,
        content: &[PresentedContent],
        event: &'static str,
    ) {
        for window in windows(content) {
            let known =
                self.counts.len() < MAX_LOGGED_WINDOWS || self.counts.contains_key(&window.window);
            if !known {
                self.suppressed = self.suppressed.saturating_add(1);
                continue;
            }
            let count = self.counts.entry(window.window).or_default();
            *count = count.saturating_add(1);
            if sampled(*count) {
                tracing::debug!(
                    session_id,
                    ?frame,
                    window = window.window.0,
                    generation = window.generation,
                    zero_copy = window.zero_copy,
                    event,
                    sample = *count,
                    "presentation identity"
                );
            }
        }
    }

    /// How many windows were counted, and how many events were not.
    pub(super) fn totals(&self) -> (usize, u64) {
        (self.counts.len(), self.suppressed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn window(id: u64) -> PresentedWindow {
        PresentedWindow {
            window: WindowId(id),
            generation: 1,
            zero_copy: id == 2,
        }
    }

    #[test]
    fn a_frame_is_the_same_whatever_the_stacking_order() {
        let (a, b) = (window(1), window(2));
        assert_eq!(draft(&[a, b]), draft(&[b, a]));
        assert_eq!(windows(draft(&[b, a]).content()), [a, b]);
        assert_ne!(target(Frame::Buffer(1)), target(Frame::Client(1)));
    }

    #[test]
    fn an_error_storm_logs_a_bounded_number_of_lines() {
        let lines = (1..=1_000_000u64).filter(|count| sampled(*count)).count();
        assert!(lines <= 30, "{lines} lines for a million errors");
        assert!(sampled(1) && sampled(4) && !sampled(5) && sampled(8));
    }

    #[test]
    fn the_identity_log_is_bounded_by_windows() {
        let mut log = IdentityLog::default();
        let most = MAX_LOGGED_WINDOWS as u64;
        for id in 1..=most + 64 {
            log.note(1, Frame::Buffer(0), draft(&[window(id)]).content(), "shown");
        }
        // One it knows goes on being counted.
        log.note(1, Frame::Buffer(0), draft(&[window(1)]).content(), "shown");
        assert_eq!(log.totals(), (MAX_LOGGED_WINDOWS, 64));
        assert_eq!(log.counts[&WindowId(1)], 2);
    }
}
