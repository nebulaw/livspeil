// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! How the Floor's messages change the state: the screen and the GPU that
//! arrive, what a screen says about a frame, pause and resume, input.

use std::time::Duration;

use livspeil_floor::session::{FromSession, PointerInput, ToSession};
use livspeil_ui_core::{App, EntityId, Model};

use super::super::end::SessionEnd;
use super::super::settings;
use super::{SeatInput, State};
use crate::Live;
use crate::pointer;
use crate::session::{SessionScreen, targets};
use crate::session_gpu::SessionGpu;

/// Whether a screen with `serial` replaces the one with serial `current`.
fn newer_screen(current: Option<u64>, serial: u64) -> bool {
    current.is_none_or(|current| serial > current)
}

fn input_time(message: &FromSession) -> Option<Duration> {
    match message {
        FromSession::Key(input) => Some(input.time),
        FromSession::Pointer(input) => Some(match input {
            PointerInput::Motion { time, .. }
            | PointerInput::Absolute { time, .. }
            | PointerInput::Button { time, .. }
            | PointerInput::Axis { time, .. } => *time,
        }),
        _ => None,
    }
}

fn shown_time(message: &FromSession) -> Option<Duration> {
    match message {
        FromSession::Shown { time, .. } => *time,
        _ => None,
    }
}

impl State {
    /// Take in one of the session's messages at host time `now`. What the
    /// screen says about a frame goes to the output first
    /// ([`super::OutputState::apply_screen_event`]), then the message's own effect.
    pub(in crate::session_host) fn handle(
        &mut self,
        message: FromSession,
        sender: &livspeil_floor::session::SessionSender,
        app: &mut App,
        now: Duration,
        (live, pointer_view): (Model<Live>, Option<EntityId>),
    ) -> Result<(), SessionEnd> {
        if let FromSession::Shown {
            screen, sequence, ..
        } = &message
        {
            self.diagnostics.vblank.record(*screen, *sequence);
        }
        if let Some(event) = self.output.screen_event(&message)
            && self.output.apply_screen_event(event, now)
        {
            app.request_frame();
        }
        match message {
            FromSession::Gpu { render_node } => self.gpu_offered(render_node, sender)?,
            FromSession::Screen(info) => {
                self.screen_connected(info, sender, app, (live, pointer_view))?;
            }
            FromSession::CursorDisabled => {
                self.cursor_plane_is(None, sender, app, (live, pointer_view));
                tracing::warn!(session_id = self.session_id, "Live draws the pointer");
            }
            FromSession::CursorRestored { size } => {
                self.cursor_plane_is(Some(size), sender, app, (live, pointer_view));
                tracing::info!(session_id = self.session_id, "the cursor plane is back");
            }
            FromSession::Key(_) | FromSession::Pointer(_) => self.input(&message, app, now),
            FromSession::Stopped(reason) => {
                return Err(SessionEnd::Screen(format!("session stopped: {reason}")));
            }
            FromSession::Paused => self.paused(app, now, &live),
            message => self.screen_message(&message, app, now, &live),
        }
        Ok(())
    }

    /// The session offered its render node: the host draws with it, once,
    /// and tells the session what it can import.
    fn gpu_offered(
        &mut self,
        render_node: u64,
        sender: &livspeil_floor::session::SessionSender,
    ) -> Result<(), SessionEnd> {
        if self.output.gpu.is_some() {
            return Ok(());
        }
        let selected = SessionGpu::for_render_node(render_node).map_err(SessionEnd::NoGpu)?;
        let message = targets(&selected.adapter, &selected.context.device).ok_or_else(|| {
            SessionEnd::NoGpu("the selected GPU cannot import session DMA-BUF targets".into())
        })?;
        sender.send(message);
        self.output.gpu = Some(selected);
        Ok(())
    }

    /// Whether a screen with `serial` is newer than the one shown: the one
    /// rule for taking a screen in, shared by the buffers it lets go of and
    /// its connection.
    pub(in crate::session_host) fn accepts_screen(&self, serial: u64) -> bool {
        newer_screen(
            self.output.screen.as_ref().map(SessionScreen::serial),
            serial,
        )
    }

    /// A screen (newer than the one shown) was connected: its buffers are
    /// imported, the desktop is laid out at its scale, and it is drawn
    /// whole.
    fn screen_connected(
        &mut self,
        screen_info: livspeil_floor::session::Screen,
        sender: &livspeil_floor::session::SessionSender,
        app: &mut App,
        (live, pointer_view): (Model<Live>, Option<EntityId>),
    ) -> Result<(), SessionEnd> {
        let session_id = self.session_id;
        if !self.accepts_screen(screen_info.serial) {
            tracing::debug!(
                session_id,
                screen = screen_info.serial,
                current = self.output.screen.as_ref().map(SessionScreen::serial),
                "ignoring stale session screen"
            );
            return Ok(());
        }
        let selected = self
            .output
            .gpu
            .as_ref()
            .ok_or_else(|| SessionEnd::Screen("Floor sent a screen before its GPU".into()))?;
        let size_px = screen_info.size;
        let size_mm = screen_info.size_mm;
        let connector = screen_info.connector.clone();
        let cursor_plane = screen_info.cursor;
        let callback_sender = sender.clone();
        let imported = SessionScreen::new(&selected.context.device, screen_info, move |message| {
            callback_sender.send(message);
        })
        // Not `NoGpu`: the Floor made these buffers in a layout this device
        // said it imports, so a refusal is a fault of ours or the driver's.
        .map_err(|e| SessionEnd::Screen(format!("cannot import session scanout buffers: {e}")))?;
        // The desktop is laid out in logical pixels: the screen's over its
        // scale (`seat.toml`, or the monitor's density). New buffers: each
        // is drawn whole first.
        self.monitor = Some(settings::Monitor {
            size: size_px,
            size_mm,
            cursor_plane,
        });
        self.take_screen(imported);
        self.apply_scale(sender, app, (live, pointer_view));
        tracing::info!(
            session_id,
            connector = %connector,
            width = size_px.0,
            height = size_px.1,
            size_mm = ?size_mm,
            scale = self.scale,
            "session screen connected",
        );
        app.request_frame();
        Ok(())
    }

    /// `screen` takes the place of the one before: nothing of the old one is
    /// awaited, no buffer of the new one holds a frame, and the pace is the
    /// new one's.
    pub(super) fn take_screen(&mut self, screen: SessionScreen) {
        self.output.restart();
        self.output.drawn_at = vec![None; screen.buffer_count()];
        // Input timestamps belong to the output that was active when they
        // were received: a hotplug or modeset must not attribute them to the
        // first vblank of a new screen.
        self.input.waiting.clear();
        if screen.refresh_mhz() > 0 {
            let micros = 1_000_000_000 / u64::from(screen.refresh_mhz());
            let interval = Duration::from_micros(micros);
            self.scheduler.set_interval(interval);
            self.output.presenter.set_refresh_interval(interval);
        }
        self.output.screen = Some(screen);
    }

    /// The screen's cursor plane went or came back. The pointer changes place
    /// with the next frame, so one is drawn whole, also when nothing in it
    /// changed (an app may have hidden the pointer).
    fn cursor_plane_is(
        &mut self,
        plane: Option<(u32, u32)>,
        sender: &livspeil_floor::session::SessionSender,
        app: &mut App,
        view: (Model<Live>, Option<EntityId>),
    ) {
        if let Some(monitor) = &mut self.monitor {
            monitor.cursor_plane = plane;
        }
        self.arm_cursor_plane(plane, sender, app, view);
        self.output.forget_drawn();
        app.request_frame();
    }

    /// Put the pointer on the screen's cursor plane, when there is one
    /// and the arrow fits it (moves then draw nothing); otherwise Live
    /// draws it.
    pub(in crate::session_host) fn arm_cursor_plane(
        &mut self,
        cursor_plane: Option<(u32, u32)>,
        sender: &livspeil_floor::session::SessionSender,
        app: &mut App,
        (live, pointer_view): (Model<Live>, Option<EntityId>),
    ) {
        let scale = self.scale;
        let colors = *app.theme().colors();
        let image = cursor_plane.and_then(|plane| {
            pointer::cursor_image(scale, colors.surface[0], colors.text_primary, plane)
                .map(|(pixels, hotspot)| (pixels, plane, hotspot))
        });
        let hardware = image.is_some();
        if let Some((pixels, size, hotspot)) = image {
            sender.send(ToSession::CursorImage {
                pixels,
                size,
                hotspot,
            });
        }
        self.input.cursor = hardware.then_some(None);
        live.update(app, |l, _| l.set_hardware_pointer(hardware));
        if let Some(view) = pointer_view {
            app.notify(view);
        }
    }

    /// A key or pointer event: dispatched to the desktop, its time kept
    /// for the input-to-photon latency, and relative motion sent on to the
    /// app under the pointer.
    fn input(&mut self, message: &FromSession, app: &mut App, now: Duration) {
        if let Some(at) = input_time(message) {
            self.input.heard_at(at);
        }
        // A game may have taken or let go of the pointer since.
        self.input.devices.set_grab(app.pointer_grab());
        let relative = self.input.devices.relative(message);
        let events = self.input.devices.event(message, now);
        self.mouse.dispatch(&self.floor, relative, || {
            for event in events {
                app.dispatch(event);
            }
        });
    }

    /// The seat went to another console. A VT switch is a focus loss, not
    /// merely a rendering pause: pointer grabs end and hover state clears
    /// before the seat is handed back to the kernel; otherwise a resumed
    /// session can retain a stale lock or drag.
    fn paused(&mut self, app: &mut App, now: Duration, live: &Model<Live>) {
        // Refresh the adapter from App first: a grab request can be made
        // by a frame without a following input event.
        self.input.devices.set_grab(app.pointer_grab());
        live.update(app, |l, _| l.pointer_left());
        for event in self.input.devices.focus_lost(now) {
            app.dispatch(event);
        }
        self.output.restart();
        tracing::info!(session_id = self.session_id, "session host paused");
        self.input.waiting.clear();
        self.input.cursor = None;
    }

    /// The other messages of the session's screen: the seat back from another
    /// console, and the input latency of a shown frame.
    fn screen_message(
        &mut self,
        message: &FromSession,
        app: &mut App,
        now: Duration,
        live: &Model<Live>,
    ) {
        self.input.devices.event(message, now);
        if matches!(message, FromSession::Resumed { .. }) {
            tracing::info!(session_id = self.session_id, "session host resumed");
            self.output.restart();
            // Floor reset the kernel cursor plane while the seat was
            // inactive. Re-arm the host-side state so the pointer is
            // sent again before the first resumed frame.
            self.input.cursor = SeatInput::cursor_after_resume(live.read(app).hardware_pointer());
            // Back from another console: draw every buffer whole.
            self.output.history.clear();
            self.output.forget_drawn();
            app.request_frame();
        }
        if let Some(presented_at) = shown_time(message) {
            self.diagnostics
                .input_latency
                .record_until(&mut self.input.waiting, presented_at);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stale_or_repeated_screen_is_not_newer() {
        assert!(newer_screen(None, 1));
        assert!(newer_screen(Some(2), 3));
        assert!(!newer_screen(Some(2), 2), "a repeat changes nothing");
        assert!(!newer_screen(Some(2), 1), "a stale screen changes nothing");
    }
}
