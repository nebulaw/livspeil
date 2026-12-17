// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! `floor-tty --try-screen SECS`: the session's screen (desk spec slice
//! T1) end to end, without Live's UI. The Floor takes the seat and the
//! GPU (`SessionOutput`); this side plays Live: it makes a Vulkan device
//! on the same GPU, imports the scanout buffers as render targets, draws
//! a test picture (a dark screen and a light bar that moves one step a
//! frame) into one buffer at a time, presents it once the GPU is done,
//! and draws the next when the last is shown. Then it gives the screen
//! back and reports the frames: how many, the time between flips, and
//! vblanks missed.
//!
//! No input is read, so keys do nothing (not even a VT switch): the way
//! back is the time limit.

use std::sync::mpsc::RecvTimeoutError;
use std::time::{Duration, Instant};

use livspeil_floor::{
    DmabufLayout,
    session::{Frame, FromSession, OutputOptions, PointerIn, SessionOutput, ToSession, frame_time},
};
use livspeil_gpu_interop::{Dmabuf, import_target};

use crate::list::{format_name, live_gpu, modifier_name};

/// The bar's width in pixels, and how far it moves a frame.
const BAR: u32 = 16;
const STEP: u32 = 8;

/// What a run saw.
#[derive(Default)]
struct Report {
    frames: u64,
    first: Option<Duration>,
    last: Option<(u32, Duration)>,
    shortest: Option<Duration>,
    longest: Duration,
    missed: u64,
    no_time: u64,
    pauses: u64,
}

impl Report {
    fn shown(&mut self, sequence: u32, time: Option<Duration>) {
        self.frames += 1;
        let Some(time) = time else {
            self.no_time += 1;
            return;
        };
        self.first.get_or_insert(time);
        if let Some((seq, at)) = self.last {
            let gap = time.saturating_sub(at);
            self.shortest = Some(self.shortest.map_or(gap, |s| s.min(gap)));
            self.longest = self.longest.max(gap);
            self.missed += u64::from(sequence.wrapping_sub(seq).saturating_sub(1));
        }
        self.last = Some((sequence, time));
    }

    fn text(&self, refresh_mhz: u32) -> String {
        let mean = match (self.first, self.last) {
            (Some(first), Some((_, last))) if self.frames > 1 => {
                (last - first) / u32::try_from(self.frames - 1).unwrap_or(u32::MAX)
            }
            _ => Duration::ZERO,
        };
        format!(
            "frames shown: {}\nexpected between flips: {:?}\nbetween flips: mean {:?}, shortest {:?}, longest {:?}\nvblanks missed: {}\nflips without a monotonic time: {}\npauses (VT switches away): {}",
            self.frames,
            frame_time(refresh_mhz),
            mean,
            self.shortest.unwrap_or_default(),
            self.longest,
            self.missed,
            self.no_time,
            self.pauses,
        )
    }
}

/// Wait for the next message, up to `until`.
fn next(
    rx: &std::sync::mpsc::Receiver<FromSession>,
    until: Instant,
) -> Result<Option<FromSession>, String> {
    let left = until.saturating_duration_since(Instant::now());
    match rx.recv_timeout(left) {
        Ok(m) => Ok(Some(m)),
        Err(RecvTimeoutError::Timeout) => Ok(None),
        Err(RecvTimeoutError::Disconnected) => Err("the session thread stopped".into()),
    }
}

/// Draw frame `n` into `target` and wait for the GPU.
fn draw(device: &wgpu::Device, queue: &wgpu::Queue, target: &wgpu::Texture, bar: &[u8], n: u64) {
    let view = target.create_view(&wgpu::TextureViewDescriptor::default());
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    drop(encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("test picture"),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: &view,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Clear(wgpu::Color {
                    r: 0.04,
                    g: 0.04,
                    b: 0.04,
                    a: 1.0,
                }),
                store: wgpu::StoreOp::Store,
            },
        })],
        depth_stencil_attachment: None,
        timestamp_writes: None,
        occlusion_query_set: None,
        multiview_mask: None,
    }));
    queue.submit([encoder.finish()]);
    let (w, h) = (target.width(), target.height());
    let span = u64::from(w.saturating_sub(BAR).max(1));
    let x = u32::try_from(n * u64::from(STEP) % span).unwrap_or(0);
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture: target,
            mip_level: 0,
            origin: wgpu::Origin3d { x, y: 0, z: 0 },
            aspect: wgpu::TextureAspect::All,
        },
        bar,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(BAR * 4),
            rows_per_image: Some(h),
        },
        wgpu::Extent3d {
            width: BAR.min(w),
            height: h,
            depth_or_array_layers: 1,
        },
    );
    queue.submit([]);
    let _ = device.poll(wgpu::PollType::wait_indefinitely());
}

/// Run for `limit`; the report.
pub fn run(limit: Duration, connector: Option<String>) -> Result<String, String> {
    let until = Instant::now() + limit;
    let options = OutputOptions {
        connector,
        ..OutputOptions::default()
    };
    let (output, rx) = SessionOutput::start(options, || {}).map_err(|e| e.to_string())?;
    let render_node = match next(&rx, until)? {
        Some(FromSession::Gpu { render_node }) => render_node,
        Some(FromSession::Stopped(why)) => return Err(why),
        other => return Err(format!("expected the GPU first, got {other:?}")),
    };
    let (adapter, device, queue, support) =
        live_gpu(render_node).ok_or("no Vulkan device with DMA-BUF import on the screen's GPU")?;
    tracing::info!("drawing with {}", adapter.get_info().name);
    output.send(ToSession::Targets {
        render_node,
        layouts: support
            .targets
            .iter()
            .map(|l| DmabufLayout {
                format: l.format,
                modifier: l.modifier,
                plane_count: l.planes,
                max_width: l.max.0,
                max_height: l.max.1,
            })
            .collect(),
    });
    let screen = loop {
        match next(&rx, until)? {
            Some(FromSession::Screen(s)) => break s,
            Some(FromSession::Stopped(why)) => return Err(why),
            Some(_) => {}
            None => return Err("no screen before the time limit".into()),
        }
    };
    let (w, h) = screen.size;
    let mut summary = format!(
        "screen {} on {}: {w}x{h} at {}.{:03} Hz, {} buffers {} {}\n",
        screen.serial,
        screen.connector,
        screen.refresh_mhz / 1000,
        screen.refresh_mhz % 1000,
        screen.buffers.len(),
        format_name(screen.format),
        modifier_name(screen.modifier),
    );
    let mut targets = Vec::with_capacity(screen.buffers.len());
    for plane in screen.buffers {
        let target = import_target(
            &device,
            Dmabuf {
                fd: plane.fd,
                format: plane.format,
                modifier: plane.modifier,
                width: w,
                height: h,
                offset: plane.offset,
                stride: plane.stride,
            },
        )
        .map_err(|e| format!("import a scanout buffer: {e}"))?;
        targets.push(target);
    }
    let bar = vec![235u8; (BAR * 4 * h) as usize];
    let mut held = vec![true; targets.len()];
    let mut paused = false;
    let mut n = 0u64;
    let mut report = Report::default();
    let mut epoch = screen.epoch;
    let present = |held: &mut Vec<bool>, n: &mut u64, epoch: u64| -> Option<usize> {
        let buffer = held.iter().position(|h| *h)?;
        draw(&device, &queue, &targets[buffer], &bar, *n);
        *n += 1;
        held[buffer] = false;
        output.send(ToSession::Present {
            screen: screen.serial,
            epoch,
            buffer,
            // The validation pattern redraws the complete bar every frame.
            // Omitting damage requests the backend's safe full-frame path.
            damage: None,
            // The picture has no pointer.
            pointer: PointerIn::Frame,
        });
        Some(buffer)
    };
    // The buffer presented and not shown or given back yet.
    let mut waiting = present(&mut held, &mut n, epoch);
    while Instant::now() < until {
        let Some(message) = next(&rx, until)? else {
            break;
        };
        match message {
            FromSession::Shown {
                frame: Frame::Buffer(buffer),
                sequence,
                time,
                ..
            } => {
                report.shown(sequence, time);
                if waiting == Some(buffer) {
                    waiting = None;
                }
            }
            FromSession::Free {
                frame: Frame::Buffer(buffer),
                ..
            } => {
                if let Some(h) = held.get_mut(buffer) {
                    *h = true;
                }
                // Given back unshown (a refused flip).
                if waiting == Some(buffer) {
                    waiting = None;
                }
            }
            FromSession::Paused => {
                paused = true;
                report.pauses += 1;
                held.iter_mut().for_each(|h| *h = true);
                waiting = None;
            }
            FromSession::Resumed { epoch: now } => {
                paused = false;
                epoch = now;
            }
            FromSession::Stopped(why) => return Err(why),
            FromSession::CursorDisabled | FromSession::CursorRestored { .. } => {
                // The validation client does not render a pointer; the
                // transition is still part of the session protocol.
            }
            // Input is read (Ctrl+Alt+F1 to F12 switch consoles in the
            // Floor) and nothing here answers it; no client buffers are
            // shown here.
            FromSession::Gpu { .. }
            | FromSession::Shown { .. }
            | FromSession::Free { .. }
            | FromSession::Refused { .. }
            | FromSession::Screen(_)
            | FromSession::Key(_)
            | FromSession::Pointer(_) => {}
        }
        if !paused && waiting.is_none() {
            waiting = present(&mut held, &mut n, epoch);
        }
    }
    drop(output);
    summary.push_str(&report.text(screen.refresh_mhz));
    Ok(summary)
}
