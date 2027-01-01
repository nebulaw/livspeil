// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: MPL-2.0

//! winit's scroll phases as core [`ScrollGesture`]s.
//!
//! winit reports one [`TouchPhase`] per wheel event. On macOS it folds two
//! AppKit streams into it (`platform_impl/macos/view.rs`, `scrollWheel:`):
//! the fingers (`phase`: Began, Changed.., Ended) and, after a flick, the
//! system's momentum (`momentumPhase`: Began, Changed.., Ended), each as
//! Started, Moved.., Ended. The two differ only in order: the momentum's
//! Started follows the fingers' Ended at once. On Wayland the fingers come
//! as Started, Moved.., Ended (the axis stop) with no momentum; X11 and
//! Windows send Moved only.

use std::time::Duration;

use livspeil_ui_core::ScrollGesture;
use winit::event::TouchPhase;

/// A Started this soon after the fingers lifted is the system's momentum,
/// not a new touch. AppKit posts the momentum's Began with the lift, in the
/// same input frame (a few milliseconds apart, queued together when the
/// loop is busy, so the host's clock sees no more); a person cannot lift
/// and touch again in under 50 ms (a fast double tap takes about twice
/// that).
pub(crate) const MOMENTUM_FOLLOWS: Duration = Duration::from_millis(50);

/// Where the stream is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stream {
    /// No phases seen, or the last gesture ended.
    None,
    /// Fingers down.
    Fingers,
    /// The fingers lifted at this time.
    Lifted(Duration),
    /// The system's momentum.
    Momentum,
}

/// Classifies winit's scroll phases, one window's stream.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ScrollPhases {
    stream: Stream,
    system_momentum: bool,
}

impl ScrollPhases {
    /// A classifier for a platform that sends its own momentum after a
    /// lift (`system_momentum`) or not.
    pub(crate) fn new(system_momentum: bool) -> Self {
        ScrollPhases {
            stream: Stream::None,
            system_momentum,
        }
    }

    /// The classifier for the platform this is built for: macOS sends
    /// momentum.
    pub(crate) fn for_platform() -> Self {
        Self::new(cfg!(target_os = "macos"))
    }

    /// The gesture of a pixel delta with `phase`, at host time `time`.
    pub(crate) fn classify(&mut self, phase: TouchPhase, time: Duration) -> ScrollGesture {
        let (stream, gesture) = match (phase, self.stream) {
            (TouchPhase::Started, Stream::Lifted(at))
                if self.system_momentum && time.saturating_sub(at) <= MOMENTUM_FOLLOWS =>
            {
                (Stream::Momentum, ScrollGesture::Momentum)
            }
            (TouchPhase::Started, _) | (TouchPhase::Moved, Stream::Fingers) => {
                (Stream::Fingers, ScrollGesture::Finger)
            }
            (TouchPhase::Moved, Stream::Momentum) => (Stream::Momentum, ScrollGesture::Momentum),
            (TouchPhase::Ended | TouchPhase::Cancelled, Stream::Fingers) => (
                Stream::Lifted(time),
                ScrollGesture::Lifted {
                    system_momentum: self.system_momentum,
                },
            ),
            (TouchPhase::Ended | TouchPhase::Cancelled, Stream::Momentum) => {
                (Stream::None, ScrollGesture::Momentum)
            }
            (TouchPhase::Moved | TouchPhase::Ended | TouchPhase::Cancelled, _) => {
                (Stream::None, ScrollGesture::Unknown)
            }
        };
        self.stream = stream;
        gesture
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: Duration = Duration::from_millis(1);

    fn run(phases: &mut ScrollPhases, events: &[(TouchPhase, u32)]) -> Vec<ScrollGesture> {
        events
            .iter()
            .map(|&(phase, ms)| phases.classify(phase, MS * ms))
            .collect()
    }

    #[test]
    fn macos_fingers_then_momentum() {
        use ScrollGesture::{Finger, Lifted, Momentum};
        use TouchPhase::{Ended, Moved, Started};
        let mut p = ScrollPhases::new(true);
        let got = run(
            &mut p,
            &[
                (Started, 0),
                (Moved, 16),
                (Moved, 32),
                (Ended, 40),
                (Started, 41),
                (Moved, 56),
                (Moved, 72),
                (Ended, 900),
            ],
        );
        let lifted = Lifted {
            system_momentum: true,
        };
        let want = [
            Finger, Finger, Finger, lifted, Momentum, Momentum, Momentum, Momentum,
        ];
        assert_eq!(got, want);
    }

    #[test]
    fn a_touch_after_the_bound_is_new_fingers() {
        use TouchPhase::{Ended, Moved, Started};
        let mut p = ScrollPhases::new(true);
        let got = run(
            &mut p,
            &[(Started, 0), (Ended, 10), (Started, 70), (Moved, 80)],
        );
        assert_eq!(got[2..], [ScrollGesture::Finger, ScrollGesture::Finger]);
        // The bound itself is still momentum.
        let got = run(&mut p, &[(Ended, 100), (Started, 150)]);
        assert_eq!(got[1], ScrollGesture::Momentum);
    }

    #[test]
    fn wayland_fingers_have_no_momentum() {
        use TouchPhase::{Ended, Moved, Started};
        let mut p = ScrollPhases::new(false);
        let got = run(
            &mut p,
            &[(Started, 0), (Moved, 8), (Ended, 16), (Started, 17)],
        );
        let lifted = ScrollGesture::Lifted {
            system_momentum: false,
        };
        let want = [
            ScrollGesture::Finger,
            ScrollGesture::Finger,
            lifted,
            ScrollGesture::Finger,
        ];
        assert_eq!(got, want);
    }

    #[test]
    fn moves_without_phases_are_unknown() {
        let mut p = ScrollPhases::new(true);
        let got = run(&mut p, &[(TouchPhase::Moved, 0), (TouchPhase::Moved, 16)]);
        assert_eq!(got, [ScrollGesture::Unknown; 2]);
        // A stray end, and a move after a lift with no momentum, too.
        let got = run(
            &mut p,
            &[
                (TouchPhase::Ended, 20),
                (TouchPhase::Started, 30),
                (TouchPhase::Ended, 40),
                (TouchPhase::Moved, 200),
            ],
        );
        assert_eq!(got[0], ScrollGesture::Unknown);
        assert_eq!(got[3], ScrollGesture::Unknown);
    }
}
