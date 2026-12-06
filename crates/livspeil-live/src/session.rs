// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Live's side of the session's screen (desk spec slice T1, Linux): the
//! scanout buffers the Floor lends ([`Screen`]) imported as render
//! targets, a frame drawn into one Live holds, and presented once the
//! GPU is done with it.
//!
//! This is the piece the session host (Wave 2 of the hub's desktop plan)
//! drives: it asks for [`targets`] when the Floor names the GPU, makes a
//! [`SessionScreen`] from the Floor's [`FromSession::Screen`], hands it
//! every later message ([`SessionScreen::message`], which says when a
//! frame was shown, to pace the next by), and draws with
//! [`SessionScreen::render`], whose closure gets the same
//! [`RenderTarget`] a window's surface texture gives, so the UI's
//! `SceneRenderer` draws into it unchanged.
//!
//! "Present" goes to the Floor from wgpu's `on_submitted_work_done`, so
//! the display never reads a buffer the GPU is still drawing; the host
//! keeps polling the device (it does each frame) for that callback to
//! run.

use std::sync::Arc;
use std::time::Duration;

use livspeil_floor::session::{
    DamageRect, DmabufPlane, Frame, FromSession, MAX_SCANOUT_BUFFERS, Screen, ToSession,
};
use livspeil_gpu_interop::{Dmabuf, ImportError, dmabuf_support, import_target};
use livspeil_ui_host_winit::{RenderTarget, wgpu};

/// What Live's device can draw into, as the Floor wants it
/// ([`ToSession::Targets`]), or `None` when it cannot import DMA-BUFs.
#[must_use]
pub fn targets(adapter: &wgpu::Adapter, device: &wgpu::Device) -> Option<ToSession> {
    let support = dmabuf_support(adapter, device)?;
    Some(ToSession::Targets {
        render_node: support.render_node,
        layouts: support
            .targets
            .iter()
            .map(|l| (l.format, l.modifier))
            .collect(),
    })
}

/// A frame on the screen: when to draw the next from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Shown {
    /// What is shown: a buffer of the screen's, or a client's.
    pub frame: Frame,
    /// The vblank's number.
    pub sequence: u32,
    /// Its time on the monotonic clock, when the driver gives it.
    pub time: Option<Duration>,
}

/// One scanout buffer as Live sees it.
#[derive(Debug)]
struct Target {
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    /// Live holds it: it may draw into it.
    held: bool,
}

/// The screen's buffers, imported, and which Live holds.
pub struct SessionScreen {
    serial: u64,
    size: (u32, u32),
    refresh_mhz: u32,
    targets: Vec<Target>,
    paused: bool,
    send: Arc<dyn Fn(ToSession) + Send + Sync>,
}

impl std::fmt::Debug for SessionScreen {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SessionScreen")
            .field("serial", &self.serial)
            .field("size", &self.size)
            .field("refresh_mhz", &self.refresh_mhz)
            .field("targets", &self.targets)
            .field("paused", &self.paused)
            .finish_non_exhaustive()
    }
}

impl SessionScreen {
    /// Import `screen`'s buffers into `device` as render targets, all of
    /// them Live's. `send` carries messages to the Floor (from any
    /// thread: "present" is sent from a GPU callback).
    ///
    /// # Errors
    /// When a buffer does not import ([`import_target`]).
    pub fn new(
        device: &wgpu::Device,
        screen: Screen,
        send: impl Fn(ToSession) + Send + Sync + 'static,
    ) -> Result<SessionScreen, ImportError> {
        if screen.buffers.is_empty() {
            return Err(ImportError::Driver(
                "the session screen has no scanout buffers".into(),
            ));
        }
        if screen.buffers.len() > MAX_SCANOUT_BUFFERS {
            return Err(ImportError::Driver(format!(
                "the session screen has too many scanout buffers: {}",
                screen.buffers.len()
            )));
        }
        let (width, height) = screen.size;
        let mut targets = Vec::with_capacity(screen.buffers.len());
        for plane in screen.buffers {
            let texture = import_target(
                device,
                Dmabuf {
                    fd: plane.fd,
                    format: plane.format,
                    modifier: plane.modifier,
                    width,
                    height,
                    offset: plane.offset,
                    stride: plane.stride,
                },
            )?;
            let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
            targets.push(Target {
                texture,
                view,
                held: true,
            });
        }
        Ok(SessionScreen {
            serial: screen.serial,
            size: screen.size,
            refresh_mhz: screen.refresh_mhz,
            targets,
            paused: false,
            send: Arc::new(send),
        })
    }

    /// The screen's number.
    #[must_use]
    pub fn serial(&self) -> u64 {
        self.serial
    }

    /// Its size in pixels.
    #[must_use]
    pub fn size(&self) -> (u32, u32) {
        self.size
    }

    /// Its refresh in millihertz.
    #[must_use]
    pub fn refresh_mhz(&self) -> u32 {
        self.refresh_mhz
    }

    /// A buffer Live holds and may draw into now, if any (none while the
    /// session is paused).
    #[must_use]
    pub fn free_buffer(&self) -> Option<usize> {
        if self.paused {
            return None;
        }
        self.targets.iter().position(|t| t.held)
    }

    /// Take in a message of the Floor's. Those of another screen are
    /// ignored. Returns the frame shown, for [`FromSession::Shown`].
    pub fn message(&mut self, message: &FromSession) -> Option<Shown> {
        match message {
            FromSession::Shown {
                screen,
                frame: Frame::Buffer(buffer),
                ..
            } if *screen == self.serial && *buffer >= self.targets.len() => None,
            FromSession::Shown {
                screen,
                frame,
                sequence,
                time,
            } if *screen == self.serial => Some(Shown {
                frame: *frame,
                sequence: *sequence,
                time: *time,
            }),
            FromSession::Free {
                screen,
                frame: Frame::Buffer(buffer),
            } if *screen == self.serial => {
                if let Some(t) = self.targets.get_mut(*buffer) {
                    t.held = true;
                }
                None
            }
            FromSession::Paused => {
                self.paused = true;
                for t in &mut self.targets {
                    t.held = true;
                }
                None
            }
            FromSession::Resumed => {
                self.paused = false;
                None
            }
            _ => None,
        }
    }

    /// Show client buffer `id` (`plane`, `size` pixels) as it is in
    /// place of a frame (direct scanout): presented now (the client's
    /// GPU work is done before Live gets a buffer). Nothing while the
    /// session is paused.
    pub fn scanout(&self, id: u64, plane: DmabufPlane, size: (u32, u32)) -> bool {
        if self.paused {
            return false;
        }
        (self.send)(ToSession::Scanout {
            screen: self.serial,
            id,
            plane,
            size,
        });
        true
    }

    /// Client buffer `id` is gone: the Floor may let go of what it made
    /// of it.
    pub fn forget(&self, id: u64) {
        (self.send)(ToSession::Forget(id));
    }

    /// Draw a frame into a buffer Live holds with `draw` (it gets the
    /// buffer as a [`RenderTarget`] at `scale` and must draw all of it
    /// and submit its work), then present it: "present" goes to the
    /// Floor once the GPU finished the work submitted to `queue` so far.
    /// The buffer is the Floor's until it is given back.
    ///
    /// Returns the buffer drawn, or `None` when Live holds none or the
    /// session is paused (nothing is drawn).
    ///
    /// # Errors
    /// What `draw` returns; the buffer stays Live's and nothing is
    /// presented.
    pub fn render<E>(
        &mut self,
        queue: &wgpu::Queue,
        scale: f32,
        draw: impl FnOnce(&RenderTarget<'_>) -> Result<(), E>,
    ) -> Result<Option<usize>, E> {
        self.render_damaged(queue, scale, None, draw)
    }

    /// As [`Self::render`], carrying physical-pixel damage to the Floor.
    /// `None` means the whole target changed.
    pub fn render_damaged<E>(
        &mut self,
        queue: &wgpu::Queue,
        scale: f32,
        damage: Option<Vec<DamageRect>>,
        draw: impl FnOnce(&RenderTarget<'_>) -> Result<(), E>,
    ) -> Result<Option<usize>, E> {
        let Some(buffer) = self.free_buffer() else {
            return Ok(None);
        };
        let target = &self.targets[buffer];
        draw(&RenderTarget {
            texture: &target.texture,
            view: &target.view,
            format: target.texture.format(),
            usage: target.texture.usage(),
            size_px: self.size,
            scale,
        })?;
        self.targets[buffer].held = false;
        let (send, screen) = (self.send.clone(), self.serial);
        queue.on_submitted_work_done(move || {
            send(ToSession::Present {
                screen,
                buffer,
                damage,
            })
        });
        Ok(Some(buffer))
    }
}
