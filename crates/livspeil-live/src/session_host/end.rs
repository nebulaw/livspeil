// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Why a session ended without the person asking: the one list of causes.
//! The presentation books and the output controller have no place in it,
//! because bookkeeping never ends the session (D97).

use livspeil_floor::session::SessionError;

use crate::session::RenderError;

/// Why the session ended by itself. Its text is what the log and the console
/// say.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SessionEnd {
    /// No GPU here can draw on the session's screen: no render node, no
    /// device for it, or one that cannot import the screen's buffers. The
    /// machine lacks something; nothing broke.
    NoGpu(String),
    /// The session could not be set up: the seat, or the Wayland server.
    Start(String),
    /// The GPU failed (D107).
    Gpu(GpuFailure),
    /// The screen stopped, or a screen that was connected cannot be drawn on.
    Screen(String),
    /// The Floor's Wayland server stopped.
    Floor,
    /// The screen's thread is gone and did not say why.
    OutputGone,
}

impl std::fmt::Display for SessionEnd {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoGpu(why) | Self::Start(why) | Self::Screen(why) => f.write_str(why),
            Self::Gpu(failure) => failure.fmt(f),
            Self::Floor => {
                f.write_str("nested Floor server stopped; see the preceding server error")
            }
            Self::OutputGone => f.write_str("the session output stopped unexpectedly"),
        }
    }
}

impl std::error::Error for SessionEnd {}

impl From<SessionError> for SessionEnd {
    fn from(error: SessionError) -> Self {
        let why = format!("cannot start the session output: {error}");
        match error {
            SessionError::NoRenderNode(_) => Self::NoGpu(why),
            SessionError::Failed(_) => Self::Start(why),
        }
    }
}

impl From<GpuFailure> for SessionEnd {
    fn from(failure: GpuFailure) -> Self {
        Self::Gpu(failure)
    }
}

/// What the GPU failed at.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GpuFailure {
    /// The driver took the device away, with its reason.
    Lost(String),
    /// Waiting for finished work failed, so no frame would be presented.
    Poll(String),
    /// A frame could not be drawn.
    Frame(RenderError<String>),
}

impl GpuFailure {
    /// What to end on when drawing failed with `self`: what the poller had
    /// `latched` by then, when it had, because that came first (D107).
    pub(super) fn first_cause(self, latched: Option<GpuFailure>) -> GpuFailure {
        let Some(first) = latched else {
            return self;
        };
        tracing::error!(failure = %self, cause = %first, "a frame failed on a GPU that was gone");
        first
    }
}

impl std::fmt::Display for GpuFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Lost(why) => write!(f, "session GPU stopped: GPU device lost {why}"),
            Self::Poll(why) => {
                write!(
                    f,
                    "session GPU stopped: GPU completion polling failed: {why}"
                )
            }
            Self::Frame(error) => write!(f, "session frame failed: {error}"),
        }
    }
}

impl std::error::Error for GpuFailure {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failed_frame_ends_on_the_device_lost_before_it() {
        let lost = GpuFailure::Lost("(Unknown): hung".into());
        let frame = GpuFailure::Frame(RenderError::Draw("no memory".into()));
        assert_eq!(frame.clone().first_cause(Some(lost.clone())), lost);
        assert_eq!(frame.clone().first_cause(None), frame);
    }

    #[test]
    fn only_a_missing_render_node_is_a_missing_gpu() {
        let none = SessionEnd::from(SessionError::NoRenderNode("none".into()));
        assert!(matches!(none, SessionEnd::NoGpu(_)), "{none:?}");
        let failed = SessionEnd::from(SessionError::Failed("no thread".into()));
        assert!(matches!(failed, SessionEnd::Start(_)), "{failed:?}");
        assert_eq!(
            failed.to_string(),
            "cannot start the session output: no thread"
        );
    }

    #[test]
    fn each_end_says_its_cause() {
        let said = |end: SessionEnd| end.to_string();
        assert_eq!(
            said(SessionEnd::Start("no seat".into())),
            "no seat",
            "what failed to start is said as it is"
        );
        assert_eq!(
            said(GpuFailure::Lost("(Unknown): hung".into()).into()),
            "session GPU stopped: GPU device lost (Unknown): hung"
        );
        assert_eq!(
            said(GpuFailure::Poll("no device".into()).into()),
            "session GPU stopped: GPU completion polling failed: no device"
        );
        assert_eq!(
            said(GpuFailure::Frame(RenderError::Draw("no memory".into())).into()),
            "session frame failed: draw: no memory"
        );
    }
}
