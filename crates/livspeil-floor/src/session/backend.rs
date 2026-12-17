// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The session's screen on a thread of its own (feature `session`): the
//! seat through libseat, the primary GPU through udev, the mode and the
//! flips through Smithay's DRM backend, the scanout buffers through GBM,
//! the input devices through libinput (`seat`). See the module docs of
//! `session` for the exchange with Live.
//!
//! Never run in tests: it takes the seat and sets the mode. The owner's
//! first run is `floor-tty --try-screen` (`specs/floor.md` (part 4)).

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::{Arc, mpsc};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use smithay::backend::allocator::dmabuf::{Dmabuf, DmabufFlags};
use smithay::backend::allocator::format::get_opaque;
use smithay::backend::allocator::gbm::{GbmBuffer, GbmBufferFlags, GbmDevice};
use smithay::backend::allocator::{Fourcc, Modifier};
use smithay::backend::drm::gbm::{GbmFramebuffer, framebuffer_from_bo, framebuffer_from_dmabuf};
use smithay::backend::drm::{
    DrmDevice, DrmDeviceFd, DrmError, DrmEvent, DrmEventMetadata, DrmEventTime, DrmNode,
    DrmSurface, NodeType, PlaneConfig, PlaneDamageClips, PlaneState, VrrSupport,
};
use smithay::backend::libinput::LibinputInputBackend;
use smithay::backend::session::libseat::LibSeatSession;
use smithay::backend::session::{Event as SessionEvent, Session};
use smithay::backend::udev::{all_gpus, primary_gpu};
use smithay::reexports::calloop::{self, EventLoop};
use smithay::reexports::drm::control::{Device as ControlDevice, Mode, connector, crtc};
use smithay::reexports::rustix::fs::OFlags;
use smithay::utils::{DeviceFd, Physical, Rectangle, Size, Transform};

use super::probe::{connector_name, mode_info};
use super::seat::{Action, SeatInput};
use super::seat_loss::{ErrorClass, SeatLoss, Verdict, classify};
use super::{
    CLIENT_FRAMEBUFFERS, Candidate, DmabufPlane, Flips, Frame, FromSession, Screen, Step,
    ToSession, choose_layouts, pick_mode,
};

/// How to start the session's screen.
#[derive(Clone, Debug)]
pub struct OutputOptions {
    /// The connector to light (`DP-1`); `None` for the first connected
    /// one with a free CRTC.
    pub connector: Option<String>,
    /// How many scanout buffers to lend (at least 2; 3 lets Live draw
    /// while one is shown and one waits for its flip).
    pub buffers: usize,
    /// Read the seat's keyboards and pointers (libinput) and send them
    /// to Live; Ctrl+Alt+F1 to F12 switch consoles. On by default: a
    /// session without input has no way back but its time limit.
    pub input: bool,
}

/// The maximum number of scanout buffers a session output will allocate.
///
/// More than three rarely improves latency because one buffer is shown, one
/// may be waiting for vblank, and one is available for rendering. The bound
/// also keeps a malformed or accidental public option from turning into an
/// unbounded GBM allocation.
pub const MAX_SCANOUT_BUFFERS: usize = 8;

/// Maximum number of old screen generations retained while a newer
/// generation waits for its first vblank. A normal output replacement has at
/// most one such generation; the bound protects the session from repeated
/// renegotiation while the CRTC is wedged.
pub const MAX_RETIRED_SCREENS: usize = 4;

fn scanout_count(requested: usize) -> usize {
    requested.clamp(2, MAX_SCANOUT_BUFFERS)
}

impl Default for OutputOptions {
    fn default() -> Self {
        OutputOptions {
            connector: None,
            buffers: 3,
            input: true,
        }
    }
}

/// Why the screen could not be taken.
#[derive(Debug)]
pub struct SessionError(pub String);

impl std::fmt::Display for SessionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for SessionError {}

fn ctx(what: &str, e: impl std::fmt::Display) -> SessionError {
    SessionError(format!("{what}: {e}"))
}

/// The session's screen, driven from its own thread. Dropping it gives
/// the screen and the seat up and waits for the thread.
#[derive(Debug)]
pub struct SessionOutput {
    sender: SessionSender,
    thread: Option<JoinHandle<()>>,
}

/// Maximum time the session worker may take to publish its startup result.
///
/// Seat acquisition and DRM discovery happen before the worker enters its
/// event loop. A failed or wedged backend must not leave Live blocked forever
/// waiting for readiness.
const STARTUP_TIMEOUT: Duration = Duration::from_secs(10);

/// Keep terminal diagnostics useful without allowing a driver or backend
/// error to turn one failure into an unbounded log/message allocation.
const MAX_STOP_DETAIL_BYTES: usize = 512;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum StopClass {
    /// The DRM device or its CRTC rejected an operation.
    Drm,
    /// The calloop/session source could no longer dispatch safely.
    EventLoop,
    /// The output could not negotiate a usable target.
    Output,
    /// A buffer or framebuffer could not be exported or constructed.
    Resource,
}

impl StopClass {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Drm => "drm",
            Self::EventLoop => "event-loop",
            Self::Output => "output",
            Self::Resource => "resource",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct StopReason {
    class: StopClass,
    detail: String,
}

impl StopReason {
    fn new(class: StopClass, detail: impl std::fmt::Display) -> Self {
        let mut detail = detail.to_string();
        if detail.len() > MAX_STOP_DETAIL_BYTES {
            let mut end = MAX_STOP_DETAIL_BYTES.saturating_sub('…'.len_utf8());
            while !detail.is_char_boundary(end) {
                end = end.saturating_sub(1);
            }
            detail.truncate(end);
            detail.push('…');
        }
        Self { class, detail }
    }

    fn message(&self) -> String {
        format!("{}: {}", self.class.as_str(), self.detail)
    }
}

impl std::fmt::Display for StopReason {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.class.as_str(), self.detail)
    }
}

/// Sends messages to the session's screen. Cheap to clone, usable from
/// any thread (a GPU callback); a message after it stopped is dropped.
#[derive(Clone, Debug)]
pub struct SessionSender(pub(super) calloop::channel::Sender<ToSession>);

impl SessionSender {
    /// A sender with no session behind it, for tests of code that only
    /// reports to the session. Messages queue in the returned receiver,
    /// which must stay alive for sends to succeed.
    #[cfg(any(test, feature = "testing"))]
    #[must_use]
    pub fn detached() -> (Self, calloop::channel::Channel<ToSession>) {
        let (sender, receiver) = calloop::channel::channel();
        (Self(sender), receiver)
    }

    /// Send `message`.
    pub fn send(&self, message: ToSession) {
        let _ = self.0.send(message);
    }
}

impl SessionOutput {
    /// Take the seat (libseat: logind or seatd), open the primary GPU
    /// and pick the connector and mode, on a thread of its own. Returns
    /// once that is done; the first message is [`FromSession::Gpu`].
    /// `wake` is called after each message is sent, from that thread.
    ///
    /// # Errors
    /// When the seat cannot be taken (another session has it: run from a
    /// text console), no GPU or connector is found, the input devices
    /// cannot be read (with [`OutputOptions::input`]), or the thread
    /// cannot start.
    pub fn start(
        options: OutputOptions,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> Result<(SessionOutput, mpsc::Receiver<FromSession>), SessionError> {
        let (tx, rx) = mpsc::channel();
        let outbox = Outbox {
            tx,
            wake: Arc::new(wake),
        };
        let (sender, channel) = calloop::channel::channel::<ToSession>();
        let (ready_tx, ready_rx) = mpsc::sync_channel(1);
        let thread = std::thread::Builder::new()
            .name("livspeil-session".to_owned())
            .spawn(move || run(&options, outbox, channel, &ready_tx))
            .map_err(|e| ctx("session thread", e))?;
        match ready_rx.recv_timeout(STARTUP_TIMEOUT) {
            Ok(Ok(())) => Ok((
                SessionOutput {
                    sender: SessionSender(sender),
                    thread: Some(thread),
                },
                rx,
            )),
            Ok(Err(e)) => {
                let _ = thread.join();
                Err(e)
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                let _ = sender.send(ToSession::Shutdown);
                reap_startup_worker(thread);
                Err(SessionError(format!(
                    "the session did not start within {STARTUP_TIMEOUT:?}"
                )))
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                let _ = thread.join();
                Err(SessionError("the session stopped while starting".into()))
            }
        }
    }

    /// A screen driven by another backend's thread (the headless one).
    pub(super) fn from_parts(sender: SessionSender, thread: JoinHandle<()>) -> SessionOutput {
        SessionOutput {
            sender,
            thread: Some(thread),
        }
    }

    /// A sender for messages to the screen.
    #[must_use]
    pub fn sender(&self) -> SessionSender {
        self.sender.clone()
    }

    /// Send `message`.
    pub fn send(&self, message: ToSession) {
        self.sender.send(message);
    }
}

/// Finish a worker that outlived the bounded startup handshake.
///
/// Seat and DRM discovery happen before the calloop channel can observe the
/// shutdown message. Joining here would turn the startup timeout back into an
/// unbounded wait, while dropping the handle would detach a worker that may
/// still own the seat. A small named reaper preserves the caller's timeout and
/// keeps the worker's eventual cleanup and panic visible to structured logs.
fn reap_startup_worker(thread: JoinHandle<()>) {
    let spawn = std::thread::Builder::new()
        .name("livspeil-session-reaper".to_owned())
        .spawn(move || {
            if thread.join().is_err() {
                tracing::error!("session worker panicked while stopping after startup timeout");
            }
        });
    if let Err(error) = spawn {
        tracing::error!(%error, "cannot spawn session startup reaper; worker detached");
    }
}

impl Drop for SessionOutput {
    fn drop(&mut self) {
        self.sender.send(ToSession::Shutdown);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Where the messages go: a channel, and a call that wakes Live.
#[derive(Clone)]
struct Outbox {
    tx: mpsc::Sender<FromSession>,
    wake: Arc<dyn Fn() + Send + Sync>,
}

impl Outbox {
    fn send(&self, message: FromSession) {
        if self.tx.send(message).is_ok() {
            (self.wake)();
        }
    }
}

/// A connector to light.
struct Pick {
    connector: connector::Handle,
    crtc: crtc::Handle,
    mode: Mode,
    name: String,
    /// The monitor's size in millimetres, when it says.
    size_mm: Option<(u32, u32)>,
}

/// One scanout buffer: its GBM buffer object and DRM framebuffer.
struct Scanout {
    bo: GbmBuffer,
    fb: GbmFramebuffer,
}

/// The cursor plane: two buffers (the picture changes into the one not
/// shown), the picture's tip, and where the pointer is.
struct Cursor {
    plane: smithay::reexports::drm::control::plane::Handle,
    size: (u32, u32),
    buffers: [Scanout; 2],
    /// The buffer with the newest picture.
    current: usize,
    /// A picture was given.
    image: bool,
    hotspot: (i32, i32),
    /// The pointer on the screen; `None`: hidden.
    at: Option<(i32, i32)>,
}

fn cursor_position(at: (i32, i32), hotspot: (i32, i32)) -> (i32, i32) {
    (
        at.0.saturating_sub(hotspot.0),
        at.1.saturating_sub(hotspot.1),
    )
}

impl Cursor {
    /// The cursor plane of `surface`, if it takes ARGB8888 and the driver
    /// is atomic, with its two buffers.
    fn new(
        surface: &DrmSurface,
        gbm: &GbmDevice<DrmDeviceFd>,
        drm_fd: &DrmDeviceFd,
        size: (u32, u32),
    ) -> Result<Option<Cursor>, SessionError> {
        if surface.is_legacy() {
            return Ok(None);
        }
        let Some(plane) = surface.planes().cursor.iter().find(|p| {
            p.formats
                .iter()
                .any(|f| f.code == Fourcc::Argb8888 && f.modifier == Modifier::Linear)
        }) else {
            return Ok(None);
        };
        let make = || -> Result<Scanout, SessionError> {
            let bo = gbm
                .create_buffer_object::<()>(
                    size.0,
                    size.1,
                    Fourcc::Argb8888,
                    GbmBufferFlags::CURSOR | GbmBufferFlags::WRITE,
                )
                .map_err(|e| ctx("GBM cursor buffer", e))?;
            let bo = GbmBuffer::from_bo(bo, true);
            let fb = framebuffer_from_bo(drm_fd, &bo, false)
                .map_err(|e| ctx("cursor framebuffer", e))?;
            Ok(Scanout { bo, fb })
        };
        Ok(Some(Cursor {
            plane: plane.handle,
            size,
            buffers: [make()?, make()?],
            current: 0,
            image: false,
            hotspot: (0, 0),
            at: None,
        }))
    }

    /// Take a new picture: into the buffer not shown.
    fn set_image(
        &mut self,
        pixels: &[u8],
        size: (u32, u32),
        hotspot: (i32, i32),
    ) -> Result<(), String> {
        let want = u64::from(self.size.0) * u64::from(self.size.1) * 4;
        if size != self.size || pixels.len() as u64 != want {
            return Err(format!(
                "a cursor of {size:?} with {} bytes, the plane is {:?}",
                pixels.len(),
                self.size
            ));
        }
        let next = 1 - self.current;
        self.buffers[next]
            .bo
            .write(pixels)
            .map_err(|e| format!("write the cursor: {e}"))?;
        self.current = next;
        self.image = true;
        self.hotspot = hotspot;
        Ok(())
    }

    /// The plane as it is now: the picture at the pointer, or off.
    fn state<'a>(&self) -> PlaneState<'a> {
        let config = match self.at {
            Some((x, y)) if self.image => {
                let (w, h) = self.size;
                let (wi, hi) = (
                    i32::try_from(w).unwrap_or(i32::MAX),
                    i32::try_from(h).unwrap_or(i32::MAX),
                );
                Some(PlaneConfig {
                    src: Rectangle::from_size(Size::from((f64::from(w), f64::from(h)))),
                    dst: Rectangle::<i32, Physical>::new(
                        cursor_position((x, y), self.hotspot).into(),
                        (wi, hi).into(),
                    ),
                    transform: Transform::Normal,
                    alpha: 1.0,
                    damage_clips: None,
                    fb: *self.buffers[self.current].fb.as_ref(),
                    fence: None,
                })
            }
            _ => None,
        };
        PlaneState {
            handle: self.plane,
            config,
        }
    }
}

/// The buffers of one screen and where each is.
struct Scanouts {
    serial: u64,
    buffers: Vec<Scanout>,
    flips: Flips,
}

/// Everything the thread's sources touch. Fields drop in this order: the
/// buffers before the device, the seat last.
struct Output {
    screen: Option<Scanouts>,
    /// Screens before the current one, kept until the newest one is shown:
    /// removing a framebuffer that is on the screen would turn the CRTC off.
    /// There can be more than one while Live renegotiates before a vblank.
    retired: Vec<Scanouts>,
    drm: DrmDevice,
    drm_fd: DrmDeviceFd,
    gbm: GbmDevice<DrmDeviceFd>,
    surface: DrmSurface,
    render_node: u64,
    name: String,
    size: (u32, u32),
    size_mm: Option<(u32, u32)>,
    refresh_mhz: u32,
    /// The primary plane's format and modifier pairs.
    plane: Vec<(u32, u64)>,
    /// The cursor plane, when the screen has one Live may use.
    cursor: Option<Cursor>,
    /// VRR can be switched without a modeset.
    vrr: bool,
    /// Live wants VRR on (an app is the whole screen).
    vrr_wanted: bool,
    /// Framebuffers of clients' buffers shown as they are, oldest first.
    clients: Vec<(u64, GbmFramebuffer)>,
    /// Client buffers Live said are gone, whose framebuffers go once
    /// nothing shows them.
    forgotten: Vec<u64>,
    count: usize,
    serial: u64,
    outbox: Outbox,
    stop: bool,
    /// The seat's input devices, when read.
    input: Option<SeatInput>,
    session: LibSeatSession,
    /// Accepted seat transitions and duplicate callback diagnostics.
    seat_epoch: SeatEpoch,
    /// A permission error waiting for the seat's pause (A63).
    seat_loss: SeatLoss,
}

/// Deduplicate libseat lifecycle callbacks before they reach DRM and the
/// client-facing ownership state machine. Backends may report the same seat
/// transition more than once while a VT switch is settling; repeating pause
/// or activation work would otherwise create misleading diagnostics and race
/// cursor/flip cleanup.
#[derive(Debug)]
struct SeatEpoch {
    active: bool,
    epoch: u64,
    duplicate_callbacks: u64,
}

impl Default for SeatEpoch {
    fn default() -> Self {
        Self {
            active: true,
            epoch: 0,
            duplicate_callbacks: 0,
        }
    }
}

impl SeatEpoch {
    fn transition(&mut self, active: bool) -> bool {
        if self.active == active {
            self.duplicate_callbacks = self.duplicate_callbacks.saturating_add(1);
            return false;
        }
        self.active = active;
        self.epoch = self.epoch.saturating_add(1);
        true
    }
}

fn run(
    options: &OutputOptions,
    outbox: Outbox,
    channel: calloop::channel::Channel<ToSession>,
    ready: &mpsc::SyncSender<Result<(), SessionError>>,
) {
    let mut event_loop: EventLoop<Output> = match EventLoop::try_new() {
        Ok(l) => l,
        Err(e) => {
            let _ = ready.send(Err(ctx("event loop", e)));
            return;
        }
    };
    let (mut output, notifiers) = match open(options, outbox.clone()) {
        Ok(o) => o,
        Err(e) => {
            let _ = ready.send(Err(e));
            return;
        }
    };
    let (session_notifier, drm_notifier, input_source) = notifiers;
    let handle = event_loop.handle();
    let inserted = handle
        .insert_source(channel, |event, (), output: &mut Output| match event {
            calloop::channel::Event::Msg(message) => output.message(message),
            calloop::channel::Event::Closed => output.shutdown(),
        })
        .map_err(|e| ctx("message source", e.error))
        .and_then(|_| {
            handle
                .insert_source(drm_notifier, |event, meta, output: &mut Output| {
                    output.drm_event(&event, meta.as_ref());
                })
                .map_err(|e| ctx("DRM source", e.error))
        })
        .and_then(|_| {
            handle
                .insert_source(session_notifier, |event, (), output: &mut Output| {
                    output.session_event(&event);
                })
                .map_err(|e| ctx("session source", e.error))
        })
        .and_then(|_| {
            let Some(source) = input_source else {
                return Ok(());
            };
            handle
                .insert_source(source, |event, (), output: &mut Output| {
                    output.input_event(event);
                })
                .map(|_| ())
                .map_err(|e| ctx("libinput source", e.error))
        });
    if let Err(e) = inserted {
        let _ = ready.send(Err(e));
        return;
    }
    let _ = ready.send(Ok(()));
    output.outbox.send(FromSession::Gpu {
        render_node: output.render_node,
    });
    while !output.stop {
        if let Err(e) = event_loop.dispatch(output.seat_loss.timeout(Instant::now()), &mut output) {
            tracing::error!("session loop: {e}");
            // A dispatch failure is just as terminal as a DRM error. Use the
            // same epoch transition so Live gets every frame back before it
            // observes Stopped; dropping Output alone would strand buffers
            // that were waiting for, or still shown by, the failed CRTC.
            output.give_up(StopReason::new(StopClass::EventLoop, e));
            break;
        }
        output.check_seat_loss();
    }
    // `output` drops here: the buffers, the surface and device, then the
    // seat (field order).
}

type Notifiers = (
    smithay::backend::session::libseat::LibSeatSessionNotifier,
    smithay::backend::drm::DrmDeviceNotifier,
    Option<LibinputInputBackend>,
);

/// Take the seat, open the GPU, pick the output and make its surface.
fn open(options: &OutputOptions, outbox: Outbox) -> Result<(Output, Notifiers), SessionError> {
    let (mut session, session_notifier) = LibSeatSession::new().map_err(|e| {
        ctx(
            "the seat (run from a text console, not inside another desktop)",
            e,
        )
    })?;
    let seat = session.seat();
    let path: PathBuf = match primary_gpu(&seat).map_err(|e| ctx("udev", e))? {
        Some(p) => p,
        None => all_gpus(&seat)
            .map_err(|e| ctx("udev", e))?
            .into_iter()
            .next()
            .ok_or_else(|| SessionError(format!("no GPU on seat {seat}")))?,
    };
    tracing::info!("seat {seat}, GPU {}", path.display());
    let fd = session
        .open(
            &path,
            OFlags::RDWR | OFlags::CLOEXEC | OFlags::NOCTTY | OFlags::NONBLOCK,
        )
        .map_err(|e| ctx("open the GPU through the seat", e))?;
    let drm_fd = DrmDeviceFd::new(DeviceFd::from(fd));
    let (mut drm, drm_notifier) =
        DrmDevice::new(drm_fd.clone(), true).map_err(|e| ctx("DRM device", e))?;
    let gbm = GbmDevice::new(drm_fd.clone()).map_err(|e| ctx("GBM on the GPU", e))?;
    let render_node = DrmNode::from_dev_id(drm.device_id())
        .ok()
        .and_then(|n| n.node_with_type(NodeType::Render))
        .and_then(Result::ok)
        .map(|n| n.dev_id())
        .ok_or_else(|| SessionError(format!("{} has no render node", path.display())))?;
    let pick = pick_output(&drm, options.connector.as_deref())?;
    let info = mode_info(&pick.mode);
    tracing::info!(
        "output {}: {} at {}.{:03} Hz, atomic {}",
        pick.name,
        info.name,
        info.refresh_mhz / 1000,
        info.refresh_mhz % 1000,
        drm.is_atomic()
    );
    let surface = drm
        .create_surface(pick.crtc, pick.mode, &[pick.connector])
        .map_err(|e| ctx("DRM surface", e))?;
    let plane = surface
        .plane_info()
        .formats
        .iter()
        .map(|f| (f.code as u32, u64::from(f.modifier)))
        .collect();
    let (input, input_source) = if options.input {
        let (input, source) = SeatInput::new(&session)?;
        (Some(input), Some(source))
    } else {
        (None, None)
    };
    let cursor_size = drm.cursor_size();
    let cursor = match Cursor::new(&surface, &gbm, &drm_fd, (cursor_size.w, cursor_size.h)) {
        Ok(Some(c)) => {
            tracing::info!("cursor plane, {}x{}", c.size.0, c.size.1);
            Some(c)
        }
        Ok(None) => {
            tracing::info!("no cursor plane Live can use: it draws the pointer");
            None
        }
        Err(e) => {
            tracing::warn!("cursor plane: {e}; Live draws the pointer");
            None
        }
    };
    // VRR only where it switches without a modeset (the screen never
    // goes dark for it), and off until Live asks (another session may
    // have left it on).
    let vrr = match surface.vrr_supported(pick.connector) {
        Ok(VrrSupport::Supported) => match surface.use_vrr(false) {
            Ok(()) => {
                tracing::info!("VRR: supported, on for fullscreen apps");
                true
            }
            Err(e) => {
                tracing::warn!("VRR: cannot be turned off ({e}); not used");
                false
            }
        },
        Ok(VrrSupport::RequiresModeset) => {
            tracing::info!("VRR: needs a modeset to switch; not used");
            false
        }
        Ok(VrrSupport::NotSupported) => {
            tracing::info!("VRR: not supported");
            false
        }
        Err(e) => {
            tracing::info!("VRR: unknown ({e}); not used");
            false
        }
    };
    let (w, h) = pick.mode.size();
    let count = scanout_count(options.buffers);
    if count != options.buffers {
        tracing::warn!(
            requested = options.buffers,
            using = count,
            "session: scanout buffer count outside supported range"
        );
    }
    let output = Output {
        screen: None,
        retired: Vec::new(),
        drm,
        drm_fd,
        gbm,
        surface,
        render_node,
        name: pick.name,
        size: (u32::from(w), u32::from(h)),
        size_mm: pick.size_mm,
        refresh_mhz: info.refresh_mhz,
        plane,
        cursor,
        vrr,
        vrr_wanted: false,
        clients: Vec::new(),
        forgotten: Vec::new(),
        count,
        serial: 0,
        outbox,
        stop: false,
        input,
        session,
        seat_epoch: SeatEpoch::default(),
        seat_loss: SeatLoss::default(),
    };
    Ok((output, (session_notifier, drm_notifier, input_source)))
}

/// The connector named `wanted`, or the first connected one, with its
/// mode ([`pick_mode`]) and a CRTC: the one driving it now, else a free
/// one it can use. As DRM master, so the monitor is probed again.
fn pick_output(drm: &DrmDevice, wanted: Option<&str>) -> Result<Pick, SessionError> {
    let resources = drm
        .resource_handles()
        .map_err(|e| ctx("DRM resources", e))?;
    let mut used: Vec<crtc::Handle> = Vec::new();
    let mut connectors = Vec::new();
    for handle in resources.connectors() {
        let Ok(info) = drm.get_connector(*handle, true) else {
            continue;
        };
        if let Some(crtc) = info
            .current_encoder()
            .and_then(|e| drm.get_encoder(e).ok())
            .and_then(|e| e.crtc())
        {
            used.push(crtc);
        }
        connectors.push(info);
    }
    for info in &connectors {
        let name = connector_name(info);
        if wanted.is_some_and(|w| w != name) || info.state() != connector::State::Connected {
            continue;
        }
        let modes: Vec<_> = info.modes().iter().map(mode_info).collect();
        let Some(index) = pick_mode(&modes) else {
            continue;
        };
        let current = info
            .current_encoder()
            .and_then(|e| drm.get_encoder(e).ok())
            .and_then(|e| e.crtc());
        let crtc = current.or_else(|| {
            info.encoders()
                .iter()
                .filter_map(|e| drm.get_encoder(*e).ok())
                .flat_map(|e| resources.filter_crtcs(e.possible_crtcs()))
                .find(|c| !used.contains(c))
        });
        if let Some(crtc) = crtc {
            return Ok(Pick {
                connector: info.handle(),
                crtc,
                mode: info.modes()[index],
                name,
                size_mm: info.size(),
            });
        }
    }
    Err(SessionError(match wanted {
        Some(w) => format!("connector {w} is not connected or has no free CRTC"),
        None => "no connected connector with a free CRTC".into(),
    }))
}

impl Output {
    fn message(&mut self, message: ToSession) {
        match message {
            ToSession::Targets {
                render_node,
                layouts,
            } => self.targets(render_node, &layouts),
            ToSession::Present {
                screen,
                buffer,
                damage,
            } => {
                let Some(s) = self.screen.as_mut().filter(|s| s.serial == screen) else {
                    tracing::debug!("present of screen {screen}, not the current one");
                    return;
                };
                match s.flips.present_with_damage(buffer, damage) {
                    Ok(steps) => self.steps(steps, None),
                    Err(e) => tracing::warn!("Live presented buffer {} it does not hold", e.0),
                }
            }
            ToSession::Scanout {
                screen,
                id,
                plane,
                size,
            } => self.scanout(screen, id, plane, size),
            ToSession::Vrr(on) => {
                self.vrr_wanted = on;
                self.apply_vrr();
            }
            ToSession::Input(settings) => {
                if let Some(input) = self.input.as_mut() {
                    input.set_settings(settings);
                }
            }
            ToSession::Forget(id) => {
                if !self.forgotten.contains(&id) {
                    self.forgotten.push(id);
                }
                self.prune();
            }
            ToSession::CursorImage {
                pixels,
                size,
                hotspot,
            } => {
                let Some(cursor) = self.cursor.as_mut() else {
                    tracing::debug!("a cursor picture, with no cursor plane");
                    return;
                };
                if let Err(e) = cursor.set_image(&pixels, size, hotspot) {
                    tracing::warn!("{e}");
                    return;
                }
                self.state_changed();
            }
            ToSession::CursorAt(at) => {
                let Some(cursor) = self.cursor.as_mut() else {
                    return;
                };
                if cursor.at == at {
                    return;
                }
                cursor.at = at;
                self.state_changed();
            }
            ToSession::Shutdown => self.shutdown(),
        }
    }

    /// Live presents client buffer `id` to be shown as it is: make its
    /// framebuffer the first time, then flip it as a frame. Refused when
    /// the primary plane does not take it.
    fn scanout(&mut self, screen: u64, id: u64, plane: DmabufPlane, size: (u32, u32)) {
        let Some(serial) = self.screen.as_ref().map(|s| s.serial) else {
            return;
        };
        if serial != screen {
            tracing::debug!("a client buffer for screen {screen}, not the current one");
            self.outbox.send(FromSession::Refused { screen, id });
            return;
        }
        if !self.clients.iter().any(|(c, _)| *c == id) {
            // Its layout, for the seat's evidence (A48).
            let (format, modifier, stride) = (plane.format, plane.modifier, plane.stride);
            match self.client_framebuffer(plane, size) {
                Ok(fb) => {
                    tracing::info!(
                        format = format!("{format:#010x}"),
                        modifier = format!("{modifier:#018x}"),
                        stride,
                        "direct scanout: client buffer {id} ({size:?}) goes to the screen as it is"
                    );
                    self.clients.push((id, fb));
                    self.prune();
                }
                Err(why) => {
                    tracing::info!("direct scanout of client buffer {id} refused: {why}");
                    self.outbox.send(FromSession::Refused { screen, id });
                    return;
                }
            }
        }
        let steps = self
            .screen
            .as_mut()
            .map(|s| s.flips.present_client(id))
            .unwrap_or_default();
        self.steps(steps, None);
    }

    /// A framebuffer of a client's buffer, if the primary plane takes
    /// its layout and it is the screen's size.
    fn client_framebuffer(
        &self,
        plane: DmabufPlane,
        size: (u32, u32),
    ) -> Result<GbmFramebuffer, String> {
        if size != self.size {
            return Err(format!("{size:?}, the screen is {:?}", self.size));
        }
        let format = Fourcc::try_from(plane.format).map_err(|e| e.to_string())?;
        // Shown opaque: an alpha format goes as its opaque twin.
        let shown = get_opaque(format).unwrap_or(format);
        if !self.plane.contains(&(shown as u32, plane.modifier)) {
            return Err(format!(
                "the primary plane does not take {shown:?} with modifier {:#018x}",
                plane.modifier
            ));
        }
        let (w, h) = (
            i32::try_from(size.0).map_err(|e| e.to_string())?,
            i32::try_from(size.1).map_err(|e| e.to_string())?,
        );
        let mut builder = Dmabuf::builder(
            (w, h),
            format,
            Modifier::from(plane.modifier),
            DmabufFlags::empty(),
        );
        builder.add_plane(plane.fd, 0, plane.offset, plane.stride);
        let dmabuf = builder.build().ok_or("no plane")?;
        framebuffer_from_dmabuf(&self.drm_fd, &self.gbm, &dmabuf, true, false)
            .map_err(|e| e.to_string())
    }

    /// Let go of client framebuffers nothing shows: those forgotten, and
    /// the oldest past [`CLIENT_FRAMEBUFFERS`]. One on the screen is kept
    /// (removing it would turn the CRTC off).
    fn prune(&mut self) {
        let used = |id: u64| {
            self.screen
                .iter()
                .chain(self.retired.iter())
                .any(|s| s.flips.uses_client(id))
        };
        let mut keep = Vec::with_capacity(self.clients.len());
        let mut over = self.clients.len().saturating_sub(CLIENT_FRAMEBUFFERS);
        for (id, fb) in std::mem::take(&mut self.clients) {
            if used(id) {
                keep.push((id, fb));
            } else if let Some(at) = self.forgotten.iter().position(|f| *f == id) {
                self.forgotten.swap_remove(at);
            } else if over > 0 {
                over -= 1;
            } else {
                keep.push((id, fb));
            }
        }
        self.clients = keep;
        // Forgotten ones never made into framebuffers.
        let clients = &self.clients;
        self.forgotten
            .retain(|f| clients.iter().any(|(c, _)| c == f));
    }

    /// Set VRR as Live wants it, where it switches without a modeset: it
    /// goes to the screen now, in a commit of its own when no flip is
    /// coming, so a screen that shows a still picture follows Live too.
    fn apply_vrr(&mut self) {
        // libseat can revoke the DRM master before calloop delivers
        // PauseSession. The seat state, rather than the DRM device's cached
        // active bit, is the authority for all writes.
        if !self.session.is_active() || !self.vrr || self.surface.vrr_enabled() == self.vrr_wanted {
            return;
        }
        match self.surface.use_vrr(self.vrr_wanted) {
            Ok(()) => {
                tracing::info!("VRR {}", if self.vrr_wanted { "on" } else { "off" });
                self.state_changed();
            }
            Err(e) => tracing::warn!("VRR {}: {e}", self.vrr_wanted),
        }
    }

    /// The screen's state changed (the cursor, variable refresh): commit
    /// it now, or with the next commit.
    fn state_changed(&mut self) {
        // A message can race libseat's pause notification. Preserve the new
        // logical cursor state, but never submit it after seat revocation.
        if !self.session.is_active() {
            return;
        }
        let steps = self
            .screen
            .as_mut()
            .map(|s| s.flips.state_changed())
            .unwrap_or_default();
        self.steps(steps, None);
    }

    /// Live said what it draws into: make the screen with a layout both
    /// it and the plane take.
    fn targets(&mut self, render_node: u64, layouts: &[crate::DmabufLayout]) {
        if render_node != self.render_node {
            self.give_up(StopReason::new(
                StopClass::Output,
                format!(
                    "Live draws on render node {render_node:#x}, the screen is on {:#x}",
                    self.render_node
                ),
            ));
            return;
        }
        let candidates = choose_layouts(&self.plane, layouts, self.size);
        if candidates.is_empty() {
            self.give_up(StopReason::new(
                StopClass::Output,
                "no layout both the primary plane and Live take",
            ));
            return;
        }
        for candidate in candidates {
            match self.allocate(&candidate) {
                Ok(buffers) => {
                    self.lend(buffers);
                    return;
                }
                Err(e) => tracing::warn!(
                    "format {:#010x}, modifiers {:x?}: {e}",
                    candidate.format,
                    candidate.modifiers
                ),
            }
        }
        self.give_up(StopReason::new(
            StopClass::Resource,
            "no scanout buffer could be made and shown",
        ));
    }

    /// Make the scanout buffers of `candidate`, add their framebuffers,
    /// and check the first can be shown with the mode.
    fn allocate(&self, candidate: &Candidate) -> Result<Vec<Scanout>, SessionError> {
        let format = Fourcc::try_from(candidate.format).map_err(|e| ctx("format", e))?;
        let (w, h) = self.size;
        let mut buffers: Vec<Scanout> = Vec::with_capacity(self.count);
        for _ in 0..self.count {
            let bo = self
                .gbm
                .create_buffer_object_with_modifiers2::<()>(
                    w,
                    h,
                    format,
                    candidate.modifiers.iter().map(|m| Modifier::from(*m)),
                    GbmBufferFlags::SCANOUT | GbmBufferFlags::RENDERING,
                )
                .map_err(|e| ctx("GBM buffer", e))?;
            if bo.plane_count() != 1 {
                return Err(SessionError(format!(
                    "{} planes, not one",
                    bo.plane_count()
                )));
            }
            let modifier = u64::from(bo.modifier());
            if let Some(first) = buffers.first()
                && u64::from(first.bo.modifier()) != modifier
            {
                return Err(SessionError("GBM picked different modifiers".into()));
            }
            let bo = GbmBuffer::from_bo(bo, false);
            let fb = framebuffer_from_bo(&self.drm_fd, &bo, false)
                .map_err(|e| ctx("DRM framebuffer", e))?;
            buffers.push(Scanout { bo, fb });
        }
        // The legacy API can only test by showing the buffer (its
        // contents are undefined yet): the first present tells there.
        if !self.surface.is_legacy() {
            let first = buffers
                .first()
                .ok_or_else(|| SessionError("no buffers".into()))?;
            self.surface
                .test_state([self.plane_state(first)], true)
                .map_err(|e| ctx("atomic test with the mode", e))?;
        }
        Ok(buffers)
    }

    /// Lend `buffers` to Live as a new screen.
    fn lend(&mut self, buffers: Vec<Scanout>) {
        let mut planes = Vec::with_capacity(buffers.len());
        for b in &buffers {
            let fd = match b.bo.fd_for_plane(0) {
                Ok(fd) => fd,
                Err(e) => {
                    self.give_up(StopReason::new(
                        StopClass::Resource,
                        format!("export a scanout buffer: {e}"),
                    ));
                    return;
                }
            };
            planes.push(DmabufPlane {
                fd,
                format: b.bo.format() as u32,
                modifier: u64::from(b.bo.modifier()),
                offset: b.bo.offset(0),
                stride: b.bo.stride_for_plane(0),
            });
        }
        let Some(first) = planes.first() else {
            return;
        };
        let (format, modifier) = (first.format, first.modifier);
        self.serial += 1;
        tracing::info!(
            "screen {}: {} buffers, format {format:#010x}, modifier {modifier:#018x}",
            self.serial,
            planes.len()
        );
        let mut flips = Flips::new(buffers.len());
        if !self.drm.is_active() {
            let _ = flips.pause();
        }
        let old = self.screen.replace(Scanouts {
            serial: self.serial,
            buffers,
            flips,
        });
        if let Some(old) = old {
            self.retired.push(old);
        }
        if retired_over_budget(self.retired.len()) {
            self.give_up(StopReason::new(
                StopClass::Output,
                format!(
                    "too many retired screen generations (limit {})",
                    MAX_RETIRED_SCREENS
                ),
            ));
            return;
        }
        self.outbox.send(FromSession::Screen(Screen {
            serial: self.serial,
            connector: self.name.clone(),
            size: self.size,
            size_mm: self.size_mm,
            refresh_mhz: self.refresh_mhz,
            cursor: self.cursor.as_ref().map(|c| c.size),
            format,
            modifier,
            buffers: planes,
        }));
    }

    fn plane_state<'a>(&self, buffer: &Scanout) -> PlaneState<'a> {
        self.primary_state(*buffer.fb.as_ref(), None)
    }

    /// The primary plane showing framebuffer `fb`, the screen's size.
    fn primary_state<'a>(
        &self,
        fb: smithay::reexports::drm::control::framebuffer::Handle,
        damage: Option<&'a PlaneDamageClips>,
    ) -> PlaneState<'a> {
        let (w, h) = self.size;
        let (wi, hi) = (
            i32::try_from(w).unwrap_or(i32::MAX),
            i32::try_from(h).unwrap_or(i32::MAX),
        );
        PlaneState {
            handle: self.surface.plane(),
            config: Some(PlaneConfig {
                src: Rectangle::from_size(Size::from((f64::from(w), f64::from(h)))),
                dst: Rectangle::<i32, Physical>::from_size(Size::from((wi, hi))),
                transform: Transform::Normal,
                alpha: 1.0,
                damage_clips: damage.map(PlaneDamageClips::blob),
                fb,
                fence: None,
            }),
        }
    }

    /// Do `steps` of the current screen, and those they lead to.
    fn steps(&mut self, steps: Vec<Step>, vblank: Option<&DrmEventMetadata>) {
        let mut queue: VecDeque<Step> = steps.into();
        while let Some(step) = queue.pop_front() {
            let Some(screen) = self.screen.as_ref() else {
                return;
            };
            let serial = screen.serial;
            match step {
                Step::Free(buffer) => self.outbox.send(FromSession::Free {
                    screen: serial,
                    frame: Frame::Buffer(buffer),
                }),
                Step::FreeClient(id) => {
                    self.outbox.send(FromSession::Free {
                        screen: serial,
                        frame: Frame::Client(id),
                    });
                    self.prune();
                }
                Step::Refused(id) => {
                    self.outbox
                        .send(FromSession::Refused { screen: serial, id });
                    self.prune();
                }
                Step::ShownClient(id) => {
                    self.retired.clear();
                    let (sequence, time) = vblank_of(vblank);
                    self.outbox.send(FromSession::Shown {
                        screen: serial,
                        frame: Frame::Client(id),
                        sequence,
                        time,
                    });
                }
                Step::FlipClient { id, modeset } => {
                    if !self.session.is_active() {
                        return;
                    }
                    let Some(fb) = self
                        .clients
                        .iter()
                        .find(|(c, _)| *c == id)
                        .map(|(_, fb)| *fb.as_ref())
                    else {
                        if let Some(s) = self.screen.as_mut() {
                            queue.extend(s.flips.failed_client(id, modeset));
                        }
                        continue;
                    };
                    let planes = std::iter::once(self.primary_state(fb, None))
                        .chain(self.cursor.as_ref().map(Cursor::state));
                    let done = if modeset {
                        self.surface.commit(planes, true)
                    } else {
                        self.surface.page_flip(planes, true)
                    };
                    if let Err(e) = done {
                        if let Some(freed) =
                            self.seat_loss_steps(&e, modeset, "direct scanout flip")
                        {
                            queue.retain(|s| !s.is_commit());
                            queue.extend(freed);
                            continue;
                        }
                        tracing::info!("direct scanout of client buffer {id} refused: {e}");
                        let next = self
                            .screen
                            .as_mut()
                            .map(|s| s.flips.failed_client(id, modeset))
                            .unwrap_or_default();
                        if self.cursor.is_some()
                            && !self.disable_cursor("direct scanout commit rejected")
                        {
                            return;
                        }
                        queue.extend(next);
                    }
                }
                Step::Shown(buffer) => {
                    self.retired.clear();
                    let (sequence, time) = vblank_of(vblank);
                    self.outbox.send(FromSession::Shown {
                        screen: serial,
                        frame: Frame::Buffer(buffer),
                        sequence,
                        time,
                    });
                }
                Step::Flip {
                    buffer,
                    modeset,
                    damage,
                } => {
                    if !self.session.is_active() {
                        return;
                    }
                    let Some(scanout) = screen.buffers.get(buffer) else {
                        tracing::error!(
                            screen = serial,
                            buffer,
                            "session: invalid scanout flip step"
                        );
                        if let Some(s) = self.screen.as_mut() {
                            queue.extend(s.flips.failed(buffer, modeset));
                        }
                        continue;
                    };
                    let damage_clips = (!modeset).then_some(damage).flatten().and_then(|rects| {
                        let (w, h) = self.size;
                        let src = Rectangle::from_size(Size::from((f64::from(w), f64::from(h))));
                        let dst = Rectangle::<i32, Physical>::from_size(Size::from((
                            i32::try_from(w).unwrap_or(i32::MAX),
                            i32::try_from(h).unwrap_or(i32::MAX),
                        )));
                        PlaneDamageClips::from_damage(
                            &self.drm_fd,
                            src,
                            dst,
                            rects.into_iter().map(|r| {
                                Rectangle::<i32, Physical>::new(
                                    (r.x, r.y).into(),
                                    (
                                        i32::try_from(r.width).unwrap_or(i32::MAX),
                                        i32::try_from(r.height).unwrap_or(i32::MAX),
                                    )
                                        .into(),
                                )
                            }),
                        )
                        .ok()
                        .flatten()
                    });
                    // Every flip carries the cursor as it is.
                    let planes = std::iter::once(
                        self.primary_state(*scanout.fb.as_ref(), damage_clips.as_ref()),
                    )
                    .chain(self.cursor.as_ref().map(Cursor::state));
                    let done = if modeset {
                        self.surface.commit(planes, true)
                    } else {
                        self.surface.page_flip(planes, true)
                    };
                    if let Err(e) = done {
                        if let Some(freed) = self.seat_loss_steps(&e, modeset, "scanout flip") {
                            queue.retain(|s| !s.is_commit());
                            queue.extend(freed);
                            continue;
                        }
                        tracing::warn!("flip of buffer {buffer} (modeset {modeset}): {e}");
                        let next = self
                            .screen
                            .as_mut()
                            .map(|s| s.flips.failed(buffer, modeset))
                            .unwrap_or_default();
                        if self.cursor.is_some() && !self.disable_cursor("scanout commit rejected")
                        {
                            return;
                        }
                        queue.extend(next);
                    }
                }
                Step::State => {
                    if !self.session.is_active() {
                        return;
                    }
                    let Some(cursor) = self.cursor.as_ref() else {
                        // Nothing to commit the state with: it rides the
                        // next flip, and the commit is not in flight.
                        let next = self
                            .screen
                            .as_mut()
                            .map(|s| s.flips.state_failed())
                            .unwrap_or_default();
                        queue.extend(next);
                        continue;
                    };
                    // The commit carries the CRTC's state too (Smithay
                    // puts variable refresh in every flip).
                    if let Err(e) = self.surface.page_flip([cursor.state()], true) {
                        if let Some(freed) = self.seat_loss_steps(&e, false, "state commit") {
                            queue.retain(|s| !s.is_commit());
                            queue.extend(freed);
                            continue;
                        }
                        tracing::warn!("state commit: {e}");
                        let next = self
                            .screen
                            .as_mut()
                            .map(|s| s.flips.state_failed())
                            .unwrap_or_default();
                        if !self.disable_cursor("state commit (with the cursor) rejected") {
                            return;
                        }
                        queue.extend(next);
                    }
                }
            }
        }
    }

    fn drm_event(&mut self, event: &DrmEvent, meta: Option<&DrmEventMetadata>) {
        match event {
            DrmEvent::VBlank(crtc) if *crtc == self.surface.crtc() => {
                let steps = self
                    .screen
                    .as_mut()
                    .map(|s| s.flips.flipped())
                    .unwrap_or_default();
                self.steps(steps, meta);
            }
            DrmEvent::VBlank(_) => {}
            DrmEvent::Error(e) => {
                if let Some(freed) = self.seat_loss_steps(e, false, "DRM event") {
                    self.steps(freed, None);
                } else {
                    self.give_up(StopReason::new(StopClass::Drm, e));
                }
            }
        }
    }

    fn session_event(&mut self, event: &SessionEvent) {
        match event {
            SessionEvent::PauseSession => {
                if !self.seat_epoch.transition(false) {
                    return;
                }
                let output_serial = self
                    .screen
                    .as_ref()
                    .map_or(self.serial, |screen| screen.serial);
                tracing::info!(
                    session_epoch = self.seat_epoch.epoch,
                    output_serial,
                    seat_active = self.session.is_active(),
                    duplicate_callbacks = self.seat_epoch.duplicate_callbacks,
                    cursor_plane = self.cursor.is_some(),
                    "session paused (a VT switch away)"
                );
                // Make the state machine inactive before doing anything that
                // could schedule a DRM operation. libseat may already have
                // revoked master before this callback reaches us.
                // The seat's pause is the answer to a suspected loss (A63).
                self.seat_loss.clear();
                let steps = self
                    .screen
                    .as_mut()
                    .map(|s| s.flips.pause())
                    .unwrap_or_default();
                if let Some(cursor) = self.cursor.as_mut() {
                    cursor.at = None;
                    // A VT switch must not leave the old hardware cursor
                    // visible to the compositor that takes the seat next.
                    // libseat sets `is_active` false in the callback that
                    // got us here, so this clear only runs for a notifier
                    // that reports the pause before revoking; with no
                    // master there is no safe write left to make, and the
                    // next owner resets the planes.
                    if self.session.is_active()
                        && let Err(error) = self.surface.clear_plane(cursor.plane)
                    {
                        tracing::warn!(%error, "failed to clear cursor plane during VT pause");
                    }
                }
                if let Some(input) = &mut self.input {
                    input.suspend();
                }
                self.drm.pause();
                self.steps(steps, None);
                self.outbox.send(FromSession::Paused);
            }
            SessionEvent::ActivateSession => {
                if !self.seat_epoch.transition(true) {
                    return;
                }
                let output_serial = self
                    .screen
                    .as_ref()
                    .map_or(self.serial, |screen| screen.serial);
                tracing::info!(
                    session_epoch = self.seat_epoch.epoch,
                    output_serial,
                    seat_active = self.session.is_active(),
                    duplicate_callbacks = self.seat_epoch.duplicate_callbacks,
                    cursor_plane = self.cursor.is_some(),
                    "session active again"
                );
                self.seat_loss.clear();
                if let Err(e) = self.drm.activate(false) {
                    self.give_up(StopReason::new(StopClass::Drm, format!("activate: {e}")));
                    return;
                }
                if let Err(e) = self.surface.reset_state() {
                    // Switched away again before the reset: the next pause
                    // is on its way. No `Resumed` is sent, so Live can see
                    // `Paused` twice.
                    if self.seat_loss_steps(&e, false, "surface reset").is_some() {
                        return;
                    }
                    self.give_up(StopReason::new(
                        StopClass::Drm,
                        format!("surface reset: {e}"),
                    ));
                    return;
                }
                // Another session may have changed it.
                self.apply_vrr();
                if let Some(s) = self.screen.as_mut() {
                    s.flips.resume();
                }
                // reset_state clears the kernel's remembered plane state.
                // Keep our cursor logically hidden until Live supplies a
                // fresh position; its next update is committed while active.
                if let Some(cursor) = self.cursor.as_mut() {
                    cursor.at = None;
                }
                if let Some(input) = &mut self.input {
                    input.resume();
                }
                self.outbox.send(FromSession::Resumed);
            }
        }
    }

    /// An event of the seat's input devices: to Live, or a console
    /// switch (the session pauses when it happens).
    fn input_event(&mut self, event: smithay::backend::input::InputEvent<LibinputInputBackend>) {
        let Some(input) = &mut self.input else {
            return;
        };
        match input.event(event) {
            Some(Action::Send(message)) => self.outbox.send(message),
            Some(Action::SwitchVt(vt)) => {
                tracing::info!("switch to console {vt}");
                if let Err(e) = self.session.change_vt(vt) {
                    tracing::warn!("switch to console {vt}: {e}");
                }
            }
            None => {}
        }
    }

    fn give_up(&mut self, reason: StopReason) {
        if self.stop {
            tracing::debug!(
                failure_class = reason.class.as_str(),
                reason = %reason.detail,
                "session screen already stopped"
            );
            return;
        }
        let output_serial = self
            .screen
            .as_ref()
            .map_or(self.serial, |screen| screen.serial);
        tracing::error!(
            session_epoch = self.seat_epoch.epoch,
            output_serial,
            seat_active = self.session.is_active(),
            cursor_plane = self.cursor.is_some(),
            failure_class = reason.class.as_str(),
            reason = %reason.detail,
            "session screen stopped"
        );
        // Return every frame that was waiting for or being shown by the
        // failed output before telling Live that no more progress is
        // possible. This is the same epoch transition used for a VT pause;
        // it prevents a fatal DRM path from leaving client or scanout
        // ownership stranded behind a dead CRTC.
        let steps = self
            .screen
            .as_mut()
            .map(|screen| screen.flips.pause())
            .unwrap_or_default();
        self.steps(steps, None);
        // A new screen can be lent before its first modeset/vblank. In that
        // interval the old screen remains in `retired` because its
        // framebuffer may still be scanned out. A fatal event can happen in
        // exactly that interval; dropping the generations would strand the
        // old screen's ownership on the Live side. Return every held frame
        // with its own serial before publishing the terminal boundary.
        self.release_retired();
        self.outbox.send(FromSession::Stopped(reason.message()));
        self.stop = true;
    }

    /// A63: the seat-loss rule (`seat_loss.rs`) applied to a failed commit
    /// (`modeset` says whether it set the mode). `Some(steps)`: the seat is
    /// lost, the grace started and the frames went back once; the seat's
    /// pause then finds nothing to release. `None`: ordinary handling.
    fn seat_loss_steps(
        &mut self,
        error: &DrmError,
        modeset: bool,
        what: &str,
    ) -> Option<Vec<Step>> {
        let class = classify(error);
        let steps = self.seat_loss.commit_failed(
            class,
            modeset,
            Instant::now(),
            self.screen.as_mut().map(|s| &mut s.flips),
        );
        if class != ErrorClass::Other && (steps.is_some() || modeset) {
            tracing::warn!(
                session_epoch = self.seat_epoch.epoch,
                seat_active = self.session.is_active(),
                %error,
                "{what} may have lost the DRM master; waiting for the seat's pause"
            );
        }
        steps
    }

    /// End the grace of a suspected seat loss: a seat still active after
    /// it is a real permission fault, and fails closed; an inactive seat
    /// drops a stale suspicion.
    fn check_seat_loss(&mut self) {
        if self
            .seat_loss
            .check(Instant::now(), self.session.is_active())
            == Verdict::Fail
        {
            self.give_up(StopReason::new(
                StopClass::Drm,
                "DRM refused access and the seat stayed active",
            ));
        }
    }

    /// Retire a cursor plane after the kernel rejects a commit.
    ///
    /// Live must not switch to a software cursor while the old hardware plane
    /// can still be visible. Clear it while DRM ownership is available, then
    /// publish the capability transition. If the clear itself fails, stop the
    /// session instead of risking two cursors or a permanently stale one.
    fn disable_cursor(&mut self, reason: &str) -> bool {
        let Some(cursor) = self.cursor.take() else {
            return true;
        };
        if self.session.is_active()
            && let Err(error) = self.surface.clear_plane(cursor.plane)
        {
            if classify(&error) == ErrorClass::Permission {
                // The plane clear lost the master: the seat is going away,
                // and the cursor is not the problem. Keep it; the pause
                // hides it and the resume resets it.
                self.seat_loss.suspect(Instant::now());
                tracing::warn!(%error, "cursor plane clear lost the seat; waiting for its pause");
                self.cursor = Some(cursor);
                return true;
            }
            self.give_up(StopReason::new(
                StopClass::Drm,
                format!("disable cursor plane after {reason}: {error}"),
            ));
            return false;
        }
        tracing::warn!(reason, "cursor plane retired; Live will draw the pointer");
        self.outbox.send(FromSession::CursorDisabled);
        true
    }

    /// Return all output-owned frames during an ordinary shutdown. This is
    /// intentionally distinct from [`Self::give_up`]: a caller that drops
    /// the session has requested a normal stop and does not need a terminal
    /// error, but it still must not strand a buffer in an old flip ledger.
    fn shutdown(&mut self) {
        if self.stop {
            return;
        }
        // Disable the cursor plane on ordinary teardown while the seat still
        // grants DRM access. libseat may already have revoked master before
        // PauseSession, so this write must be skipped in that case.
        if let Some(cursor) = self.cursor.as_mut() {
            cursor.at = None;
            if self.session.is_active() {
                match self.surface.clear_plane(cursor.plane) {
                    Ok(()) => tracing::info!("cleared cursor plane during shutdown"),
                    Err(error) => {
                        tracing::warn!(%error, "failed to clear cursor plane during shutdown")
                    }
                }
            } else {
                tracing::info!("seat inactive; cursor plane cleanup deferred to next DRM owner");
            }
        }
        let steps = self
            .screen
            .as_mut()
            .map(|screen| screen.flips.pause())
            .unwrap_or_default();
        self.steps(steps, None);
        self.release_retired();
        self.stop = true;
    }

    /// Return frames held by screen generations that are waiting for a newer
    /// generation to become visible.
    ///
    /// `steps` normally goes through [`Output::steps`], which deliberately
    /// uses the current screen serial. Retired generations need their own
    /// serial, otherwise Live would discard the release as stale and a
    /// client or render target could remain owned by a dead output.
    fn release_retired(&mut self) {
        let mut returned = Vec::new();
        for screen in &mut self.retired {
            returned.extend(freed_frames(screen.serial, screen.flips.pause()));
        }
        self.retired.clear();
        for (screen, frame) in returned {
            self.outbox.send(FromSession::Free { screen, frame });
        }
        self.prune();
    }
}

/// Turn a terminal pause into ownership-return messages without losing the
/// output generation that owns each frame.
fn freed_frames(serial: u64, steps: Vec<Step>) -> Vec<(u64, Frame)> {
    steps
        .into_iter()
        .filter_map(|step| match step {
            Step::Free(buffer) => Some((serial, Frame::Buffer(buffer))),
            Step::FreeClient(id) => Some((serial, Frame::Client(id))),
            _ => None,
        })
        .collect()
}

fn retired_over_budget(count: usize) -> bool {
    count > MAX_RETIRED_SCREENS
}

/// The vblank's number and time (monotonic), when there was one.
fn vblank_of(vblank: Option<&DrmEventMetadata>) -> (u32, Option<std::time::Duration>) {
    vblank.map_or((0, None), |m| {
        let time = match m.time {
            DrmEventTime::Monotonic(d) => Some(d),
            DrmEventTime::Realtime(_) => None,
        };
        (m.sequence, time)
    })
}

#[cfg(test)]
mod tests {
    use super::{
        Flips, Frame, MAX_RETIRED_SCREENS, MAX_SCANOUT_BUFFERS, MAX_STOP_DETAIL_BYTES, SeatEpoch,
        Step, StopClass, StopReason, cursor_position, freed_frames, reap_startup_worker,
        retired_over_budget, scanout_count,
    };

    #[test]
    fn terminal_reasons_have_a_bounded_classified_message() {
        let reason = StopReason::new(StopClass::Drm, "page flip rejected");
        assert_eq!(reason.to_string(), "drm: page flip rejected");
        assert_eq!(reason.message(), "drm: page flip rejected");

        let reason = StopReason::new(StopClass::EventLoop, "x".repeat(1024));
        assert_eq!(reason.detail.len(), MAX_STOP_DETAIL_BYTES);
        assert!(reason.detail.ends_with('…'));
    }

    #[test]
    fn terminal_reason_truncation_preserves_utf8_boundaries() {
        let reason = StopReason::new(StopClass::Resource, "界".repeat(1024));
        assert!(reason.detail.is_char_boundary(reason.detail.len()));
        assert!(reason.detail.ends_with('…'));
        assert!(reason.detail.len() <= MAX_STOP_DETAIL_BYTES);
    }

    #[test]
    fn scanout_buffer_count_is_bounded() {
        assert_eq!(scanout_count(0), 2);
        assert_eq!(scanout_count(3), 3);
        assert_eq!(scanout_count(usize::MAX), MAX_SCANOUT_BUFFERS);
    }

    #[test]
    fn cursor_hotspots_cannot_overflow_position_arithmetic() {
        assert_eq!(
            cursor_position((i32::MAX, i32::MIN), (i32::MIN, i32::MAX)),
            (i32::MAX, i32::MIN)
        );
    }

    #[test]
    fn retired_pause_returns_frames_with_their_own_screen_serial() {
        let returned = freed_frames(
            42,
            vec![
                Step::Free(1),
                Step::FreeClient(99),
                Step::Shown(2),
                Step::State,
            ],
        );
        assert_eq!(
            returned,
            vec![(42, Frame::Buffer(1)), (42, Frame::Client(99))]
        );
    }

    #[test]
    fn terminal_recovery_returns_current_and_retired_frames_once() {
        // A fatal DRM, session or hotplug callback uses the same pause
        // transition as a terminal output failure. Exercise both the live
        // screen and a generation waiting for replacement so the backend
        // cannot strand ownership behind either serial.
        let mut current = Flips::new(3);
        current.present(0).expect("current buffer is live");
        assert_eq!(current.flipped(), vec![Step::Shown(0)]);
        assert_eq!(
            current.present_client(7),
            vec![Step::FlipClient {
                id: 7,
                modeset: false,
            }]
        );
        assert_eq!(current.present(1), Ok(Vec::new()));

        let mut retired = Flips::new(2);
        retired.present(0).expect("retired buffer is live");
        assert_eq!(retired.flipped(), vec![Step::Shown(0)]);
        assert_eq!(
            retired.present(1),
            Ok(vec![Step::Flip {
                buffer: 1,
                modeset: false,
                damage: None,
            }])
        );

        let mut returned = freed_frames(11, current.pause());
        returned.extend(freed_frames(10, retired.pause()));
        returned.sort_by_key(|(serial, frame)| {
            (
                *serial,
                match frame {
                    Frame::Buffer(buffer) => (0, *buffer),
                    Frame::Client(id) => (1, usize::try_from(*id).unwrap_or(usize::MAX)),
                },
            )
        });
        assert_eq!(
            returned,
            vec![
                (10, Frame::Buffer(0)),
                (10, Frame::Buffer(1)),
                (11, Frame::Buffer(0)),
                (11, Frame::Buffer(1)),
                (11, Frame::Client(7)),
            ]
        );

        // Late vblank/error callbacks from either dead output are harmless;
        // no frame can be returned a second time.
        assert!(retired.flipped().is_empty());
        assert!(current.flipped().is_empty());
    }

    #[test]
    fn retired_screen_generations_have_a_finite_admission_bound() {
        assert!(!retired_over_budget(MAX_RETIRED_SCREENS));
        assert!(retired_over_budget(MAX_RETIRED_SCREENS + 1));
        assert!(retired_over_budget(usize::MAX));
    }

    #[test]
    fn seat_epoch_deduplicates_callbacks_and_numbers_real_transitions() {
        let mut seat = SeatEpoch::default();

        assert!(!seat.transition(true));
        assert_eq!(seat.duplicate_callbacks, 1);
        assert!(seat.transition(false));
        assert_eq!(seat.epoch, 1);
        assert!(!seat.transition(false));
        assert_eq!(seat.duplicate_callbacks, 2);
        assert!(seat.transition(true));
        assert_eq!(seat.epoch, 2);
    }

    #[test]
    fn startup_reaper_joins_the_worker_without_blocking_the_caller() {
        let (done_tx, done_rx) = std::sync::mpsc::sync_channel(0);
        let worker = std::thread::spawn(move || {
            struct Done(std::sync::mpsc::SyncSender<()>);
            impl Drop for Done {
                fn drop(&mut self) {
                    let _ = self.0.send(());
                }
            }
            let _done = Done(done_tx);
        });

        reap_startup_worker(worker);
        done_rx
            .recv_timeout(std::time::Duration::from_secs(1))
            .expect("startup reaper did not finish the worker");
    }
}
