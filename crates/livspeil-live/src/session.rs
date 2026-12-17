// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Live's side of the session's screen (desk spec slice T1, Linux): the
//! scanout buffers the Floor lends ([`Screen`]) imported as render
//! targets, a frame drawn into one Live holds, and presented once the
//! GPU is done with it.
//!
//! This is the piece the session host
//! drives: it asks for [`targets`] when the Floor names the GPU, makes a
//! [`SessionScreen`] from the Floor's [`FromSession::Screen`], hands it
//! every later message ([`SessionScreen::message`], which says when a
//! frame was shown, to pace the next by), and draws with
//! [`SessionScreen::render`], whose closure gets the same
//! [`RenderTarget`] a window's surface texture gives, so the UI's
//! `SceneRenderer` draws into it unchanged.
//!
//! "Present" goes to the Floor from wgpu's `on_submitted_work_done`, so
//! the display never reads a buffer the GPU is still drawing; the session
//! host drives those callbacks from a submission-triggered completion
//! poller, away from input and scene rendering.

use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};
use std::time::Duration;

use livspeil_floor::{
    DmabufLayout,
    session::{
        DamageRect, DmabufPlane, Frame, FromSession, MAX_SCANOUT_BUFFERS, PointerIn, Screen,
        ToSession,
    },
};
use livspeil_gpu_interop::{
    Dmabuf, ExternalTargetState, ImportError, SyncError, acquire_target, dmabuf_support,
    import_target, release_target,
};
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
            .map(|l| DmabufLayout {
                format: l.format,
                modifier: l.modifier,
                plane_count: l.planes,
                max_width: l.max.0,
                max_height: l.max.1,
            })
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
    state: TargetState,
    /// Layout state at the next foreign-family ownership boundary.
    sync_state: ExternalTargetState,
}

/// Failure while acquiring/releasing a scanout target or drawing into it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RenderError<E> {
    /// The renderer callback failed before a frame could be presented.
    Draw(E),
    /// The external ownership protocol could not be recorded.
    Sync(SyncError),
}

impl<E: std::fmt::Display> std::fmt::Display for RenderError<E> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RenderError::Draw(error) => write!(f, "draw: {error}"),
            RenderError::Sync(error) => write!(f, "external image sync: {error}"),
        }
    }
}

/// Ownership state of one scanout target.
///
/// The Floor's `Free` and `Shown` messages are ordered in the normal path,
/// but they cross an asynchronous thread boundary. Keeping the display state
/// explicitly prevents a duplicate or reordered message from making the
/// currently displayed target writable.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TargetState {
    /// Live may render into the target.
    Held,
    /// Live submitted work and is waiting for the Floor to accept it.
    InFlight,
    /// The target is currently scanned out; it must not be rendered into.
    Shown,
}

impl TargetState {
    fn render(&mut self) -> bool {
        if *self != Self::Held {
            return false;
        }
        *self = Self::InFlight;
        true
    }

    fn shown(&mut self) -> bool {
        if *self != Self::InFlight {
            return false;
        }
        *self = Self::Shown;
        true
    }

    fn free(&mut self) {
        *self = Self::Held;
    }
}

/// The screen's buffers, imported, and which Live holds.
pub struct SessionScreen {
    device: wgpu::Device,
    serial: u64,
    size: (u32, u32),
    refresh_mhz: u32,
    targets: Vec<Target>,
    paused: bool,
    /// Invalidates GPU completion callbacks when the seat is paused. A
    /// callback from before a pause must not present a target that was
    /// returned to Live and reused after resume.
    epoch: Arc<AtomicU64>,
    send: Arc<dyn Fn(ToSession) + Send + Sync>,
}

fn completion_is_current(epoch: &AtomicU64, submitted: u64) -> bool {
    epoch.load(Ordering::Acquire) == submitted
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
                state: TargetState::Held,
                sync_state: ExternalTargetState::Uninitialized,
            });
        }
        Ok(SessionScreen {
            device: device.clone(),
            serial: screen.serial,
            size: screen.size,
            refresh_mhz: screen.refresh_mhz,
            targets,
            paused: false,
            epoch: Arc::new(AtomicU64::new(0)),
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

    /// How many buffers it has.
    pub(crate) fn buffer_count(&self) -> usize {
        self.targets.len()
    }

    /// A buffer Live holds and may draw into now, if any (none while the
    /// session is paused).
    #[must_use]
    pub fn free_buffer(&self) -> Option<usize> {
        if self.paused {
            return None;
        }
        self.targets
            .iter()
            .position(|t| t.state == TargetState::Held)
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
                frame: if let Frame::Buffer(buffer) = frame {
                    let target = self.targets.get_mut(*buffer)?;
                    if !target.state.shown() {
                        return None;
                    }
                    *frame
                } else {
                    *frame
                },
                sequence: *sequence,
                time: *time,
            }),
            FromSession::Free {
                screen,
                frame: Frame::Buffer(buffer),
            } if *screen == self.serial => {
                if let Some(t) = self.targets.get_mut(*buffer) {
                    t.state.free();
                }
                None
            }
            FromSession::Paused => {
                self.epoch.fetch_add(1, Ordering::AcqRel);
                self.paused = true;
                for t in &mut self.targets {
                    t.state.free();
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
    ) -> Result<Option<usize>, RenderError<E>> {
        self.render_damaged(queue, scale, None, PointerIn::Frame, draw)
    }

    /// As [`Self::render`], carrying physical-pixel damage to the Floor
    /// (`None` means the whole target changed) and who shows the pointer with
    /// this frame (in [`Self::render`] the frame does).
    pub fn render_damaged<E>(
        &mut self,
        queue: &wgpu::Queue,
        scale: f32,
        damage: Option<Vec<DamageRect>>,
        pointer: PointerIn,
        draw: impl FnOnce(&RenderTarget<'_>) -> Result<(), E>,
    ) -> Result<Option<usize>, RenderError<E>> {
        let Some(buffer) = self.free_buffer() else {
            return Ok(None);
        };
        let target = &self.targets[buffer];
        let sync_state = target.sync_state;
        let acquire =
            acquire_target(&self.device, &target.texture, sync_state).map_err(RenderError::Sync)?;
        queue.submit([acquire]);
        let draw_result = draw(&RenderTarget {
            texture: &target.texture,
            view: &target.view,
            format: target.texture.format(),
            usage: target.texture.usage(),
            size_px: self.size,
            scale,
        });
        if let Err(error) = draw_result {
            let release = release_target(&self.device, &target.texture, sync_state);
            match release {
                Ok(command) => {
                    queue.submit([command]);
                }
                Err(sync) => return Err(RenderError::Sync(sync)),
            }
            return Err(RenderError::Draw(error));
        }
        let release = release_target(
            &self.device,
            &target.texture,
            ExternalTargetState::ColorAttachment,
        )
        .map_err(RenderError::Sync)?;
        queue.submit([release]);
        self.targets[buffer].sync_state = ExternalTargetState::ColorAttachment;
        let Some(present) = self.submission(buffer, damage, pointer) else {
            return Ok(None);
        };
        let send = self.send.clone();
        let epoch = self.epoch.load(Ordering::Acquire);
        let current_epoch = self.epoch.clone();
        queue.on_submitted_work_done(move || {
            if completion_is_current(&current_epoch, epoch) {
                send(present);
            }
        });
        Ok(Some(buffer))
    }

    /// Buffer `buffer` was drawn: it is the Floor's from here on, with the
    /// message that presents it. `None` when Live did not hold it.
    fn submission(
        &mut self,
        buffer: usize,
        damage: Option<Vec<DamageRect>>,
        pointer: PointerIn,
    ) -> Option<ToSession> {
        let target = self.targets.get_mut(buffer)?;
        target.state.render().then_some(ToSession::Present {
            screen: self.serial,
            buffer,
            damage,
            pointer,
        })
    }

    /// Whether `message` gives back a buffer that was presented and never
    /// shown. Asked before [`Self::message`] takes it in.
    pub(crate) fn gives_back_unshown(&self, message: &FromSession) -> bool {
        matches!(
            message,
            FromSession::Free { screen, frame: Frame::Buffer(buffer) }
                if *screen == self.serial
                    && self.targets.get(*buffer).is_some_and(|t| t.state == TargetState::InFlight)
        )
    }
}

#[cfg(test)]
impl SessionScreen {
    /// A screen of `count` buffers on a device that draws nothing, for tests
    /// of what its messages change. `send` gets what it tells the Floor.
    pub(crate) fn without_a_gpu(
        serial: u64,
        count: usize,
        send: impl Fn(ToSession) + Send + Sync + 'static,
    ) -> SessionScreen {
        let (device, _queue) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size: wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Bgra8Unorm,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        });
        let target = || Target {
            texture: texture.clone(),
            view: texture.create_view(&wgpu::TextureViewDescriptor::default()),
            state: TargetState::Held,
            sync_state: ExternalTargetState::Uninitialized,
        };
        SessionScreen {
            serial,
            size: (1, 1),
            refresh_mhz: 60_000,
            targets: (0..count).map(|_| target()).collect(),
            paused: false,
            epoch: Arc::new(AtomicU64::new(0)),
            send: Arc::new(send),
            device,
        }
    }

    /// [`Self::render_damaged`] without the drawing, its GPU work done at
    /// once.
    pub(crate) fn submit_a_frame(&mut self, pointer: PointerIn) -> Option<usize> {
        let buffer = self.free_buffer()?;
        let present = self.submission(buffer, None, pointer)?;
        (self.send)(present);
        Some(buffer)
    }
}

#[cfg(test)]
mod target_state_tests {
    use std::sync::atomic::{AtomicU64, Ordering};

    use super::TargetState;

    #[test]
    fn target_ownership_rejects_duplicate_or_reordered_shown_messages() {
        let mut state = TargetState::Held;
        assert!(!state.shown());
        assert!(state.render());
        assert!(state.shown());
        assert!(!state.shown(), "a shown target cannot be shown twice");
        assert!(!state.render(), "a shown target cannot be rendered into");

        state.free();
        assert!(state.render());
        assert!(state.shown());
    }

    #[test]
    fn free_is_idempotent_and_returns_every_state_to_live() {
        for initial in [TargetState::Held, TargetState::InFlight, TargetState::Shown] {
            let mut state = initial;
            state.free();
            state.free();
            assert_eq!(state, TargetState::Held);
        }
    }

    #[test]
    fn pause_epoch_invalidates_old_gpu_completions() {
        let epoch = AtomicU64::new(0);
        let submitted = epoch.load(Ordering::Acquire);
        epoch.fetch_add(1, Ordering::AcqRel);

        assert!(!super::completion_is_current(&epoch, submitted));
    }
}
