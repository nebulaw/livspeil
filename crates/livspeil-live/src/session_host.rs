// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The Linux session host: Live on the seat, with no window (spec slice
//! T2).
//!
//! The Floor owns the seat, the screen and input; this host owns the UI's
//! clock and renderer, and crosses that boundary only through
//! [`FromSession`] and [`ToSession`](livspeil_floor::session::ToSession).
//!
//! Frames: the app is drawn only when it needs a frame, Live holds a free
//! screen buffer, and no frame is on its way to the screen: after a frame
//! is presented, the next waits for the vblank that showed it
//! ([`FromSession::Shown`]), so Live never draws faster than the screen.
//! Time comes from the real clock through the app's [`FrameScheduler`],
//! at the screen's refresh. While nothing needs drawing the host sleeps
//! until the Floor says something; pausing (another console) stops frames
//! until the seat comes back.

use std::sync::mpsc::RecvTimeoutError;
use std::time::{Duration, Instant};

use livspeil_floor::session::{FromSession, SessionOutput};
use livspeil_ui_core::{App, FrameScheduler};
use livspeil_ui_host_winit::{SceneRenderer, wgpu};
use livspeil_ui_layout::Size;

use crate::session::{SessionScreen, targets};
use crate::session_gpu::SessionGpu;
use crate::session_input::SessionInput;

/// How long the host sleeps at most when nothing needs drawing.
const IDLE: Duration = Duration::from_millis(500);

/// Whether a frame may be drawn now: one frame on its way to the screen
/// at most.
#[derive(Debug, Default)]
pub struct Pacing {
    /// A frame was presented and its vblank not seen yet.
    in_flight: bool,
}

impl Pacing {
    /// Whether to draw: the app needs a frame, Live holds a buffer and no
    /// frame is on its way.
    #[must_use]
    pub fn may_draw(&self, needs_frame: bool, buffer_free: bool) -> bool {
        needs_frame && buffer_free && !self.in_flight
    }

    /// A frame was presented.
    pub fn presented(&mut self) {
        self.in_flight = true;
    }

    /// The Floor showed a frame, gave a buffer back, or the seat paused or
    /// came back: the next frame may go.
    pub fn message(&mut self, message: &FromSession) {
        if matches!(
            message,
            FromSession::Shown { .. }
                | FromSession::Free { .. }
                | FromSession::Paused
                | FromSession::Resumed
        ) {
            self.in_flight = false;
        }
    }
}

/// Run Live on the session's screen.
///
/// This function does not create a window or enter winit. It blocks until
/// the Floor reports that the session stopped or the output is lost.
///
/// # Errors
/// When the session or its GPU cannot be set up, or a frame fails.
pub fn run<R: SceneRenderer>(
    mut app: App,
    mut renderer: R,
    size: (f32, f32),
) -> Result<(), String> {
    let (output, messages) = SessionOutput::start(Default::default(), || {})
        .map_err(|e| format!("cannot start the session output: {e}"))?;
    let sender = output.sender();
    let start = Instant::now();
    app.set_viewport(Size::new(size.0, size.1));
    let mut scheduler = FrameScheduler::new(Duration::from_micros(16_667));
    let mut input = SessionInput::new(Size::new(size.0, size.1));
    let mut pacing = Pacing::default();
    let mut gpu: Option<SessionGpu> = None;
    let mut screen: Option<SessionScreen> = None;

    loop {
        let buffer_free = screen.as_ref().is_some_and(|s| s.free_buffer().is_some());
        let draw_now = pacing.may_draw(scheduler.should_draw(&app), buffer_free);
        let wait = if draw_now { Duration::ZERO } else { IDLE };
        match messages.recv_timeout(wait) {
            Ok(message) => {
                pacing.message(&message);
                handle(
                    message,
                    &sender,
                    &mut app,
                    &mut scheduler,
                    &mut input,
                    &mut gpu,
                    &mut screen,
                )?;
                // Take every message waiting before drawing.
                continue;
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => {
                return Err("the session output stopped unexpectedly".into());
            }
        }
        let (Some(gpu), Some(screen)) = (gpu.as_ref(), screen.as_mut()) else {
            continue;
        };
        let buffer_free = screen.free_buffer().is_some();
        if !pacing.may_draw(scheduler.should_draw(&app), buffer_free) {
            continue;
        }
        let dt = scheduler.begin(start.elapsed());
        let frame = app.draw_frame(dt);
        scheduler.end(frame.needs_next_frame);
        let drawn = screen
            .render(&gpu.context.queue, 1.0, |target| {
                renderer
                    .render(&gpu.context, target, &frame.scene)
                    .map_err(|e| e.to_string())
            })
            .map_err(|e| format!("session frame failed: {e}"))?;
        if drawn.is_some() {
            pacing.presented();
            // "Present" goes out from the GPU's completion callback, which
            // runs only when the device is polled: wait for this frame's
            // work (a few milliseconds) so it goes now.
            gpu.context
                .device
                .poll(wgpu::PollType::wait_indefinitely())
                .map_err(|e| format!("GPU polling failed: {e}"))?;
        }
    }
}

fn handle(
    message: FromSession,
    sender: &livspeil_floor::session::SessionSender,
    app: &mut App,
    scheduler: &mut FrameScheduler,
    input: &mut SessionInput,
    gpu: &mut Option<SessionGpu>,
    screen: &mut Option<SessionScreen>,
) -> Result<(), String> {
    match message {
        FromSession::Gpu { render_node } => {
            if gpu.is_some() {
                return Ok(());
            }
            let selected = SessionGpu::for_render_node(render_node)?;
            let message = targets(&selected.adapter, &selected.context.device)
                .ok_or("the selected GPU cannot import session DMA-BUF targets")?;
            sender.send(message);
            *gpu = Some(selected);
        }
        FromSession::Screen(screen_info) => {
            let selected = gpu.as_ref().ok_or("Floor sent a screen before its GPU")?;
            #[allow(clippy::cast_precision_loss)]
            let size = Size::new(screen_info.size.0 as f32, screen_info.size.1 as f32);
            app.set_viewport(size);
            input.set_viewport(size);
            if screen_info.refresh_mhz > 0 {
                let micros = 1_000_000_000 / u64::from(screen_info.refresh_mhz);
                scheduler.set_interval(Duration::from_micros(micros));
            }
            app.request_frame();
            let sender = sender.clone();
            *screen = Some(
                SessionScreen::new(&selected.context.device, screen_info, move |message| {
                    sender.send(message);
                })
                .map_err(|e| format!("cannot import session scanout buffers: {e}"))?,
            );
        }
        FromSession::Key(_) | FromSession::Pointer(_) => {
            if let Some(event) = input.event(&message) {
                app.dispatch(event);
            }
        }
        FromSession::Stopped(reason) => return Err(format!("session stopped: {reason}")),
        message => {
            if let Some(screen) = screen.as_mut() {
                screen.message(&message);
            }
            if matches!(message, FromSession::Resumed) {
                app.request_frame();
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_frame_on_its_way_at_most_and_only_when_needed() {
        let mut p = Pacing::default();
        assert!(!p.may_draw(false, true), "nothing to draw");
        assert!(!p.may_draw(true, false), "no buffer");
        assert!(p.may_draw(true, true));
        p.presented();
        assert!(!p.may_draw(true, true), "waits for the vblank");
        p.message(&FromSession::Shown {
            screen: 1,
            buffer: 0,
            sequence: 1,
            time: None,
        });
        assert!(p.may_draw(true, true), "shown: the next may go");
        p.presented();
        p.message(&FromSession::Paused);
        assert!(p.may_draw(true, true), "a pause frees it");
    }
}
