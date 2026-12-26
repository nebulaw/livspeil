// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! A screen with no monitor: the session's screen as the seat backend
//! lends it, played on a render node so Live's session host runs
//! unchanged and headless (the presentation tests of `specs/floor.md`,
//! part 6, F2).
//!
//! The buffers are GBM buffers on the render node, lent to Live in a
//! [`Screen`] as the seat's are. Every present, direct scanout and state
//! change goes through the seat backend's own bookkeeping
//! ([`VirtualScreen`]); only the driver is replaced: a commit in flight
//! completes at the next tick of a timer running at the mode's refresh, and
//! that tick is the vblank. A test may ask for commits to be refused and for
//! the seat to go, and for its monitor to be unplugged and plugged again,
//! with the same mode or another ([`HeadlessOptions::faults`]); none does by
//! default. Each vblank is recorded ([`HeadlessRecord`]) for the test to
//! read; a test that needs the pixels too gets each flipped buffer at
//! that moment ([`FlipTap`]). There is no DRM master, no modeset, no
//! devices (input comes from [`HeadlessOptions::input`] and [`HeadlessOptions::keys`]) and no
//! cursor image; nothing is published outside the process. After
//! [`HeadlessOptions::run_for`] the screen says [`FromSession::Stopped`]
//! and stops, which ends the session host's loop.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use smithay::backend::allocator::gbm::{GbmBuffer, GbmBufferFlags, GbmDevice};
use smithay::backend::allocator::{Fourcc, Modifier};
use smithay::backend::drm::DrmNode;
use smithay::reexports::calloop::channel::{Channel, Event as ChannelEvent};
use smithay::reexports::calloop::timer::{TimeoutAction, Timer};
use smithay::reexports::calloop::{self, EventLoop, LoopSignal};

use super::backend::{SessionError, SessionOutput, SessionSender};
use super::driver::ScreenDriver;
use super::virtual_screen::{CURSOR_PLANE, Fault, PointerSeen, VirtualScreen};
use super::{
    Candidate, DmabufPlane, FORMATS, Flips, Frame, FromSession, KeyOutcome, Keyboard, KeymapNames,
    MOD_INVALID, PointerInput, Screen, ToSession, choose_layouts,
};
use crate::DmabufLayout;

/// The most vblanks a [`HeadlessRecord`] keeps; later ones are counted
/// in [`HeadlessRecord::dropped`] only.
pub const MAX_RECORDED_VBLANKS: usize = 1 << 16;

/// How many buffers the screen lends, as the seat backend does by default.
const BUFFERS: usize = 3;

/// A headless screen's mode and run.
#[derive(Clone, Debug)]
pub struct HeadlessOptions {
    /// The mode's size in pixels.
    pub size: (u32, u32),
    /// The mode's refresh in millihertz (the timer's rate).
    pub refresh_mhz: u32,
    /// Offer a cursor plane, so Live puts the pointer on it (and may show
    /// a covering app directly) as on the seat.
    pub cursor: bool,
    /// How long the screen runs before it says [`FromSession::Stopped`].
    pub run_for: Duration,
    /// The render node to use; `None`: the first one GBM opens.
    pub render_node: Option<PathBuf>,
    /// Where each vblank is recorded.
    pub record: HeadlessRecord,
    /// Pointer input to send, each at its time after the start, as the
    /// seat sends what libinput reads (the screen has no devices).
    pub input: Vec<(Duration, PointerInput)>,
    /// Keys to press and release, by evdev code (`KEY_A` is 30), each at its
    /// time after the start, through a [`Keyboard`] with the default keymap,
    /// as on the seat.
    pub keys: Vec<(Duration, u32, bool)>,
    /// What goes wrong, each at its time after the start.
    pub faults: Vec<(Duration, Fault)>,
    /// Called with each frame a flip puts on the screen, to read it.
    pub on_flip: Option<FlipTap>,
}

/// A test's look at what the headless screen shows: called on the
/// screen's thread at the vblank that puts a frame on the screen, with
/// the buffer itself. The screen holds that buffer until a later flip
/// replaces it, and flips only on this thread, so nobody draws into it
/// while the tap reads: these are the pixels a monitor would show.
#[derive(Clone)]
pub struct FlipTap(Arc<dyn Fn(FlippedFrame) + Send + Sync>);

impl FlipTap {
    /// Call `tap` at each flip. A slow one delays the next vblank.
    pub fn new(tap: impl Fn(FlippedFrame) + Send + Sync + 'static) -> Self {
        FlipTap(Arc::new(tap))
    }
}

impl std::fmt::Debug for FlipTap {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("FlipTap")
    }
}

/// A frame a headless screen just put up ([`FlipTap`]).
#[derive(Debug)]
pub struct FlippedFrame {
    /// The vblank's number, as in [`Vblank::sequence`].
    pub sequence: u32,
    /// A buffer of the screen's or a client's.
    pub frame: Frame,
    /// The buffer's plane (a copy of its file), or why there is none: the
    /// tap hears of every flip, so a frame it cannot read is not missed.
    pub plane: Result<DmabufPlane, SessionError>,
    /// Its size in pixels.
    pub size: (u32, u32),
}

impl Default for HeadlessOptions {
    fn default() -> Self {
        HeadlessOptions {
            size: (1280, 720),
            refresh_mhz: 60_000,
            cursor: true,
            run_for: Duration::from_secs(5),
            render_node: None,
            record: HeadlessRecord::default(),
            input: Vec::new(),
            keys: Vec::new(),
            faults: Vec::new(),
            on_flip: None,
        }
    }
}

/// One vblank of a headless screen: what its commit put on the screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Vblank {
    /// Its number, from 1.
    pub sequence: u32,
    /// The frame a flip put on the screen at this vblank, if one did.
    pub flipped: Option<Frame>,
    /// The number of the screen lent last ([`Screen::serial`]): a new one is
    /// lent for another mode.
    pub screen: u64,
    /// A state-only commit (cursor, variable refresh) ended here.
    pub state: bool,
    /// Variable refresh as Live last asked for it.
    pub vrr: bool,
    /// Where the pointer is seen from here on.
    pub pointer: PointerSeen,
}

/// The vblanks of a headless screen, shared with the test that reads them.
#[derive(Clone, Debug, Default)]
pub struct HeadlessRecord(Arc<Mutex<Recorded>>);

#[derive(Debug, Default)]
struct Recorded {
    vblanks: Vec<Vblank>,
    dropped: u64,
}

impl HeadlessRecord {
    /// The vblanks recorded so far, in order.
    #[must_use]
    pub fn vblanks(&self) -> Vec<Vblank> {
        self.0.lock().map(|r| r.vblanks.clone()).unwrap_or_default()
    }

    /// Vblanks past [`MAX_RECORDED_VBLANKS`], not kept.
    #[must_use]
    pub fn dropped(&self) -> u64 {
        self.0.lock().map(|r| r.dropped).unwrap_or_default()
    }

    fn push(&self, vblank: Vblank) {
        if let Ok(mut r) = self.0.lock() {
            if r.vblanks.len() < MAX_RECORDED_VBLANKS {
                r.vblanks.push(vblank);
            } else {
                r.dropped = r.dropped.saturating_add(1);
            }
        }
    }
}

impl SessionOutput {
    /// Start a screen with no monitor (see the module): the first message
    /// is [`FromSession::Gpu`], as from [`SessionOutput::start`]. `wake`
    /// is called after each message, from the screen's thread.
    ///
    /// # Errors
    /// When no render node opens with GBM, the refresh is zero, or the
    /// thread cannot start.
    pub fn start_headless(
        options: HeadlessOptions,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> Result<(SessionOutput, mpsc::Receiver<FromSession>), SessionError> {
        if options.refresh_mhz == 0 {
            return Err(SessionError::Failed(
                "a headless screen needs a refresh".into(),
            ));
        }
        let (node, gbm) = open_render_node(options.render_node.as_deref())?;
        let (tx, rx) = mpsc::channel();
        let outbox = Outbox {
            tx,
            wake: Arc::new(wake),
        };
        let (sender, channel) = calloop::channel::channel::<ToSession>();
        let thread = std::thread::Builder::new()
            .name("livspeil-headless-screen".to_owned())
            .spawn(move || run(options, node, gbm, outbox, channel))
            .map_err(|e| SessionError::Failed(format!("headless screen thread: {e}")))?;
        Ok((SessionOutput::from_parts(SessionSender(sender), thread), rx))
    }
}

/// The first render node GBM opens (or `path`), with its `dev_t`.
fn open_render_node(path: Option<&Path>) -> Result<(u64, GbmDevice<std::fs::File>), SessionError> {
    let candidates: Vec<PathBuf> = match path {
        Some(path) => vec![path.to_owned()],
        None => (128..192)
            .map(|minor| PathBuf::from(format!("/dev/dri/renderD{minor}")))
            .filter(|p| p.exists())
            .collect(),
    };
    for path in candidates {
        let Ok(node) = DrmNode::from_path(&path) else {
            continue;
        };
        let Ok(file) = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&path)
        else {
            continue;
        };
        if let Ok(gbm) = GbmDevice::new(file) {
            return Ok((node.dev_id(), gbm));
        }
    }
    Err(SessionError::NoRenderNode(
        "no render node opens with GBM".into(),
    ))
}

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

/// The planes of the buffers a flip may show, kept for the tap: the
/// screen's own, and clients' by number.
#[derive(Default)]
struct Planes {
    of: HashMap<Frame, DmabufPlane>,
    /// Clients' buffers that are gone, kept while the screen uses them.
    forgotten: HashSet<u64>,
}

impl Planes {
    fn keep(&mut self, frame: Frame, plane: DmabufPlane) {
        self.of.insert(frame, plane);
    }

    /// A copy of `frame`'s plane.
    fn copy(&self, frame: Frame) -> Result<DmabufPlane, SessionError> {
        let plane = self
            .of
            .get(&frame)
            .ok_or_else(|| SessionError::Failed(format!("no plane was kept for {frame:?}")))?;
        copy(plane)
    }

    /// Client buffer `id` is gone: its plane may go once nothing in
    /// `flips` uses it ([`Self::prune`]).
    fn forget(&mut self, id: u64, flips: Option<&Flips>) {
        self.forgotten.insert(id);
        self.prune(flips);
    }

    /// Let go of forgotten buffers that neither wait, flip nor show, as
    /// the seat backend does with their framebuffers.
    fn prune(&mut self, flips: Option<&Flips>) {
        let of = &mut self.of;
        self.forgotten.retain(|id| {
            let used = flips.is_some_and(|f| f.uses_client(*id));
            if !used {
                of.remove(&Frame::Client(*id));
            }
            used
        });
    }
}

/// `plane` with a file of its own.
fn copy(plane: &DmabufPlane) -> Result<DmabufPlane, SessionError> {
    Ok(DmabufPlane {
        fd: plane
            .fd
            .try_clone()
            .map_err(|e| SessionError::Failed(format!("copy a buffer's file: {e}")))?,
        ..*plane
    })
}

/// The screen's thread state.
struct Headless {
    options: HeadlessOptions,
    render_node: u64,
    gbm: GbmDevice<std::fs::File>,
    outbox: Outbox,
    /// The lent buffers (kept alive while Live may draw into them).
    buffers: Vec<GbmBuffer>,
    /// For the tap: empty without one.
    planes: Planes,
    screen: VirtualScreen,
    /// Made for the first of [`HeadlessOptions::keys`].
    keyboard: Option<Keyboard>,
    signal: LoopSignal,
    /// What Live draws into ([`ToSession::Targets`]), for each screen made.
    layouts: Vec<DmabufLayout>,
    /// The mode's size of the screen lent last.
    size: (u32, u32),
}

fn run(
    options: HeadlessOptions,
    render_node: u64,
    gbm: GbmDevice<std::fs::File>,
    outbox: Outbox,
    channel: Channel<ToSession>,
) {
    let Ok(mut event_loop) = EventLoop::<Headless>::try_new() else {
        outbox.send(FromSession::Stopped(
            "headless screen: no event loop".into(),
        ));
        return;
    };
    let handle = event_loop.handle();
    let interval = Duration::from_nanos(1_000_000_000_000 / u64::from(options.refresh_mhz));
    let run_for = options.run_for;
    let input = options.input.clone();
    let keys = options.keys.clone();
    let faults = options.faults.clone();
    let told = outbox.clone();
    let screen = VirtualScreen::new(
        (options.size, options.refresh_mhz),
        options.cursor,
        move |m| told.send(m),
    );
    let size = options.size;
    let mut state = Headless {
        options,
        render_node,
        gbm,
        outbox,
        buffers: Vec::new(),
        planes: Planes::default(),
        screen,
        keyboard: None,
        signal: event_loop.get_signal(),
        layouts: Vec::new(),
        size,
    };
    let sources = [
        handle
            .insert_source(channel, |event, (), state: &mut Headless| match event {
                ChannelEvent::Msg(message) => state.message(message),
                ChannelEvent::Closed => state.signal.stop(),
            })
            .is_ok(),
        handle
            .insert_source(Timer::from_duration(interval), move |_, (), state| {
                state.vblank();
                TimeoutAction::ToDuration(interval)
            })
            .is_ok(),
        handle
            .insert_source(Timer::from_duration(run_for), |_, (), state| {
                state
                    .outbox
                    .send(FromSession::Stopped("headless screen: ran its time".into()));
                state.signal.stop();
                TimeoutAction::Drop
            })
            .is_ok(),
    ];
    let inputs = input.into_iter().all(|(at, event)| {
        handle
            .insert_source(
                Timer::from_duration(at),
                move |_, (), state: &mut Headless| {
                    state.outbox.send(FromSession::Pointer(event));
                    TimeoutAction::Drop
                },
            )
            .is_ok()
    });
    let keys = keys.into_iter().all(|(at, code, pressed)| {
        handle
            .insert_source(
                Timer::from_duration(at),
                move |_, (), state: &mut Headless| {
                    state.key(code, pressed, at);
                    TimeoutAction::Drop
                },
            )
            .is_ok()
    });
    let faults = faults.into_iter().all(|(at, fault)| {
        handle
            .insert_source(
                Timer::from_duration(at),
                move |_, (), state: &mut Headless| {
                    state.screen.fault(fault);
                    TimeoutAction::Drop
                },
            )
            .is_ok()
    });
    if sources.contains(&false) || !inputs || !keys || !faults {
        state.outbox.send(FromSession::Stopped(
            "headless screen: its event sources failed".into(),
        ));
        return;
    }
    state.outbox.send(FromSession::Gpu { render_node });
    if event_loop.run(None, &mut state, |_| {}).is_err() {
        state.outbox.send(FromSession::Stopped(
            "headless screen: event loop failed".into(),
        ));
    }
}

impl Headless {
    /// The key at `code` goes down or up `time` after the start.
    fn key(&mut self, code: u32, pressed: bool, time: Duration) {
        if self.keyboard.is_none() {
            match Keyboard::new(&KeymapNames::default()) {
                Ok(keyboard) => self.keyboard = Some(keyboard),
                Err(e) => {
                    let why = format!("headless screen: no keyboard: {e}");
                    self.outbox.send(FromSession::Stopped(why));
                    return self.signal.stop();
                }
            }
        }
        let outcome = self.keyboard.as_mut().map(|k| k.key(code, pressed, time));
        if let Some(KeyOutcome::Key(key)) = outcome {
            self.outbox.send(FromSession::Key(key));
        }
    }

    fn message(&mut self, message: ToSession) {
        match message {
            ToSession::Targets {
                render_node,
                layouts,
            } => {
                if render_node != self.render_node {
                    self.stop("Live draws on another render node");
                    return;
                }
                self.layouts = layouts;
                let serial = self.serial() + 1;
                self.screen.lend(serial, BUFFERS);
                self.make_screen();
            }
            ToSession::Scanout {
                screen,
                epoch,
                id,
                plane,
                size,
            } => {
                if let Some(kept) = self.kept_for_the_tap(&plane) {
                    self.planes.keep(Frame::Client(id), kept);
                }
                self.screen.message(ToSession::Scanout {
                    screen,
                    epoch,
                    id,
                    plane,
                    size,
                });
            }
            ToSession::Forget(id) => self.planes.forget(id, self.screen.flips()),
            ToSession::Shutdown => self.signal.stop(),
            message => self.screen.message(message),
        }
    }

    /// `plane` with a file of its own, when a tap may read it.
    fn kept_for_the_tap(&self, plane: &DmabufPlane) -> Option<DmabufPlane> {
        self.options.on_flip.as_ref().and_then(|_| copy(plane).ok())
    }

    /// The number of the screen lent last; 0 before the first.
    fn serial(&self) -> u64 {
        self.screen.serial().unwrap_or(0)
    }

    /// Make the buffers of the screen lent last, of the mode's size, in a
    /// layout Live draws into, and send it to Live.
    fn make_screen(&mut self) {
        // The headless "plane" takes every layout Live draws into.
        let plane: Vec<(u32, u64)> = self
            .layouts
            .iter()
            .filter(|l| FORMATS.contains(&l.format))
            .map(|l| (l.format, l.modifier))
            .collect();
        let candidates = choose_layouts(&plane, &self.layouts, self.size);
        match candidates.iter().find_map(|c| self.allocate(c).ok()) {
            Some(screen) => self.outbox.send(FromSession::Screen(screen)),
            None => self.stop("no layout GBM makes and Live draws into"),
        }
    }

    fn allocate(&mut self, candidate: &Candidate) -> Result<Screen, SessionError> {
        let format = Fourcc::try_from(candidate.format)
            .map_err(|e| SessionError::Failed(format!("format: {e}")))?;
        let (w, h) = self.size;
        let modifiers: Vec<Modifier> = candidate
            .modifiers
            .iter()
            .filter(|m| **m != MOD_INVALID)
            .map(|m| Modifier::from(*m))
            .collect();
        let mut buffers = Vec::with_capacity(BUFFERS);
        let mut planes = Vec::with_capacity(BUFFERS);
        for _ in 0..BUFFERS {
            let bo = self
                .gbm
                .create_buffer_object_with_modifiers2::<()>(
                    w,
                    h,
                    format,
                    modifiers.iter().copied(),
                    GbmBufferFlags::RENDERING,
                )
                .map_err(|e| SessionError::Failed(format!("GBM buffer: {e}")))?;
            if bo.plane_count() != 1 {
                return Err(SessionError::Failed(
                    "a buffer of more than one plane".into(),
                ));
            }
            let fd = bo
                .fd_for_plane(0)
                .map_err(|e| SessionError::Failed(format!("export: {e}")))?;
            planes.push(DmabufPlane {
                fd,
                format: candidate.format,
                modifier: u64::from(bo.modifier()),
                offset: bo.offset(0),
                stride: bo.stride_for_plane(0),
            });
            buffers.push(GbmBuffer::from_bo(bo, false));
        }
        let modifier = planes.first().map_or(MOD_INVALID, |p| p.modifier);
        if planes.iter().any(|p| p.modifier != modifier) {
            return Err(SessionError::Failed(
                "GBM picked different modifiers".into(),
            ));
        }
        if self.options.on_flip.is_some() {
            for (buffer, plane) in planes.iter().enumerate() {
                self.planes.keep(Frame::Buffer(buffer), copy(plane)?);
            }
        }
        self.buffers = buffers;
        Ok(Screen {
            serial: self.serial(),
            epoch: self.screen.epoch(),
            connector: "HEADLESS-1".into(),
            size: self.size,
            size_mm: None,
            refresh_mhz: self.options.refresh_mhz,
            cursor: self.options.cursor.then_some(CURSOR_PLANE),
            format: candidate.format,
            modifier,
            buffers: planes,
        })
    }

    /// The timer's tick: the commit in flight ends here.
    fn vblank(&mut self) {
        let ended = self.screen.vblank();
        let vblank = Vblank {
            sequence: self.screen.sequence(),
            flipped: ended.flipped,
            screen: self.serial(),
            state: ended.state,
            vrr: self.screen.vrr(),
            pointer: self.screen.pointer(),
        };
        self.tap(vblank);
        self.planes.prune(self.screen.flips());
        self.options.record.push(vblank);
        self.screen.due();
        if let Some(size) = self.screen.take_remade() {
            self.size = size;
            self.make_screen();
        }
        if self.screen.stopped() {
            self.signal.stop();
        }
    }

    /// Hand the frame `vblank` put on the screen to the test's tap.
    fn tap(&self, vblank: Vblank) {
        let (Some(tap), Some(frame)) = (&self.options.on_flip, vblank.flipped) else {
            return;
        };
        (tap.0)(FlippedFrame {
            sequence: vblank.sequence,
            frame,
            plane: self.planes.copy(frame),
            size: self.size,
        });
    }

    fn stop(&mut self, why: &str) {
        self.outbox
            .send(FromSession::Stopped(format!("headless screen: {why}")));
        self.signal.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plane() -> DmabufPlane {
        DmabufPlane {
            fd: std::fs::File::open("/dev/null").expect("a file").into(),
            format: 0,
            modifier: 0,
            offset: 0,
            stride: 0,
        }
    }

    #[test]
    fn a_forgotten_buffers_plane_stays_until_it_is_off_the_screen() {
        let mut planes = Planes::default();
        let mut flips = Flips::new(BUFFERS);
        for id in [1, 2] {
            planes.keep(Frame::Client(id), plane());
        }
        // Flipping, then shown, then shown while another one flips.
        flips.present_client(1);
        planes.forget(1, Some(&flips));
        assert!(planes.copy(Frame::Client(1)).is_ok(), "it flips");
        flips.flipped();
        planes.prune(Some(&flips));
        assert!(planes.copy(Frame::Client(1)).is_ok(), "it shows");
        flips.present_client(2);
        planes.prune(Some(&flips));
        assert!(planes.copy(Frame::Client(1)).is_ok(), "it still shows");
        flips.flipped();
        planes.prune(Some(&flips));
        assert!(planes.copy(Frame::Client(1)).is_err(), "replaced");
        assert!(planes.copy(Frame::Client(2)).is_ok(), "never forgotten");
        assert!(planes.forgotten.is_empty());
    }

    #[test]
    fn a_forgotten_buffer_nothing_uses_goes_at_once() {
        let mut planes = Planes::default();
        planes.keep(Frame::Client(1), plane());
        planes.forget(1, Some(&Flips::new(BUFFERS)));
        assert!(planes.copy(Frame::Client(1)).is_err());
        planes.keep(Frame::Client(2), plane());
        planes.forget(2, None);
        assert!(planes.copy(Frame::Client(2)).is_err(), "no screen yet");
    }
}
