// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The no-winit Linux session host.
//!
//! Floor owns the seat, DRM mode and input thread. This host owns the UI
//! application clock and renderer, and only crosses that boundary through
//! [`FromSession`] and [`ToSession`].

use std::sync::mpsc::RecvTimeoutError;
use std::time::Duration;

use livspeil_floor::session::{FromSession, SessionOutput};
use livspeil_ui_core::{App, TestHost};
use livspeil_ui_host_winit::{SceneRenderer, wgpu};
use livspeil_ui_layout::Size;

use crate::session::{SessionScreen, targets};
use crate::session_gpu::SessionGpu;
use crate::session_input::SessionInput;

/// Run Live directly on the session's DRM output.
///
/// This function does not create a window or enter winit. It blocks until
/// Floor reports that the session stopped or the output is lost.
pub fn run<R: SceneRenderer>(app: App, mut renderer: R, size: (f32, f32)) -> Result<(), String> {
    let (output, messages) = SessionOutput::start(Default::default(), || {})
        .map_err(|e| format!("cannot start the session output: {e}"))?;
    let sender = output.sender();
    let mut host = TestHost::new(app, Size::new(size.0, size.1));
    let mut input = SessionInput::new(Size::new(size.0, size.1));
    let mut gpu = None;
    let mut screen = None;

    loop {
        match messages.recv_timeout(Duration::from_millis(16)) {
            Ok(message) => handle(
                message,
                &sender,
                &mut host,
                &mut input,
                &mut gpu,
                &mut screen,
            )?,
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => {
                return Err("the session output stopped unexpectedly".into());
            }
        }

        let Some(gpu) = gpu.as_ref() else {
            continue;
        };
        let Some(screen) = screen.as_mut() else {
            continue;
        };
        draw(&mut host, &mut renderer, gpu, screen)?;
        gpu.context
            .device
            .poll(wgpu::PollType::Poll)
            .map_err(|e| format!("GPU polling failed: {e}"))?;
    }
}

fn handle(
    message: FromSession,
    sender: &livspeil_floor::session::SessionSender,
    host: &mut TestHost,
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
            let size = Size::new(screen_info.size.0 as f32, screen_info.size.1 as f32);
            host.app.set_viewport(size);
            input.set_viewport(size);
            let sender = sender.clone();
            *screen = Some(
                SessionScreen::new(&selected.context.device, screen_info, move |message| {
                    sender.send(message)
                })
                .map_err(|e| format!("cannot import session scanout buffers: {e}"))?,
            );
        }
        FromSession::Key(_) | FromSession::Pointer(_) => {
            if let Some(event) = input.event(&message) {
                host.app.dispatch(event);
            }
        }
        FromSession::Stopped(reason) => return Err(format!("session stopped: {reason}")),
        message => {
            if let Some(screen) = screen.as_mut() {
                screen.message(&message);
            }
        }
    }
    Ok(())
}

fn draw<R: SceneRenderer>(
    host: &mut TestHost,
    renderer: &mut R,
    gpu: &SessionGpu,
    screen: &mut SessionScreen,
) -> Result<(), String> {
    if screen.free_buffer().is_none() {
        return Ok(());
    }
    let Some(frame) = host.step() else {
        return Ok(());
    };
    let scene = &frame.scene;
    screen
        .render(&gpu.context.queue, 1.0, |target| {
            renderer
                .render(&gpu.context, target, scene)
                .map_err(|e| e.to_string())
        })
        .map_err(|e| format!("session frame failed: {e}"))?;
    Ok(())
}
