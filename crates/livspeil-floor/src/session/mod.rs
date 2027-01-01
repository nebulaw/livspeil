// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The screen of Live's session (`livspeil wake`, D98, D86, D89;
//! desk spec slice T1): the Floor drives the monitor, Live draws each
//! frame into the Floor's scanout buffers.
//!
//! The parts:
//!
//! - The messages between the two, kept apart from the protocol server's
//!   ([`crate::server`]) so that each can change alone: [`FromSession`]
//!   and [`ToSession`].
//! - Choices made from what the hardware says, pure and tested here:
//!   the mode ([`pick_mode`]), the layouts of the scanout buffers
//!   ([`choose_layouts`]), a mode's refresh ([`refresh_mhz`]) and a
//!   plane's `IN_FORMATS` ([`parse_in_formats`]).
//! - The bookkeeping of the buffers ([`Flips`]): which one Live may draw
//!   into, which waits for a flip, which is on the screen.
//! - [`probe`]: what the GPUs, connectors, modes and planes are, read
//!   without DRM master, so it is safe to run inside another desktop.
//! - The seat's keyboard and pointer ([`Keyboard`], [`PointerInput`],
//!   [`vt_key`]): libinput's events turned into messages for Live, with
//!   xkb's keymap from `XKB_DEFAULT_*`; Ctrl+Alt+F1 to F12 switch
//!   consoles here (desk spec slice T2).
//! - `backend` (feature `session`): the thread that takes the seat
//!   through libseat, opens the primary GPU, sets the mode and flips,
//!   and reads the seat's input devices with libinput. It needs libseat,
//!   libudev, libgbm and libinput; this module without it does not.
//!
//! # How a frame reaches the screen
//!
//! 1. The Floor takes the seat and the GPU and tells Live which GPU
//!    drives the screen ([`FromSession::Gpu`], its render node). Live
//!    makes its device on it and says which layouts it can draw into
//!    ([`ToSession::Targets`], from `livspeil-gpu-interop`).
//! 2. The Floor picks a connector and mode, chooses a layout both the
//!    primary plane and Live take at the selected mode's dimensions, and
//!    allocates the scanout buffers with GBM
//!    (three), adds a DRM framebuffer for each, checks the first can be
//!    shown (an atomic test with the modeset), and lends them to Live
//!    ([`FromSession::Screen`]): DMA-BUF planes, the size and refresh.
//! 3. Live draws a frame into a buffer it holds and, once its GPU is done
//!    with it, presents it ([`ToSession::Present`]). The first present
//!    sets the mode; later ones flip at the next vblank.
//! 4. At the flip the Floor says which buffer is on the screen, with the
//!    vblank's number and time ([`FromSession::Shown`]), and gives back
//!    the one it replaced ([`FromSession::Free`]).
//!
//! A buffer presented while a flip waits replaces any other waiting one,
//! which goes back to Live unshown (newest wins, the lowest latency).
//! When the session pauses (a VT switch away) every buffer goes back to
//! Live and nothing is shown until it resumes; the next present sets the
//! mode again. A frame sent before Live read of the pause names the seat's
//! epoch it was drawn in and is dropped.
//!
//! Every present is answered: shown, given back, or, when Live presents a
//! buffer that the Floor still has, by what becomes of that buffer.
//!
//! # Input
//!
//! On the same seat the Floor reads the keyboards and pointers through
//! libinput (touchpads tap to click) and sends each key and pointer
//! event to Live as it comes ([`FromSession::Key`],
//! [`FromSession::Pointer`]). Live does the rest: key repeat, where the
//! pointer is, drawing it. While the session is paused nothing is read.
//!
//! # Direct scanout
//!
//! When a client's buffer is all the screen would show, Live presents
//! it in place of a frame ([`ToSession::Scanout`]): the Floor makes a
//! framebuffer of it (kept until [`ToSession::Forget`], at most
//! [`CLIENT_FRAMEBUFFERS`]) and flips it like one of its own buffers
//! ([`Frame::Client`]); it goes back to Live when another frame replaces
//! it on the screen ([`FromSession::Free`]). One the primary plane does
//! not take (its format and modifier, its size) or the driver refuses
//! is [`FromSession::Refused`]. The client's GPU work is done before
//! Live gets the buffer (the server waits for it), so no fence goes with
//! the flip.
//!
//! # Variable refresh rate
//!
//! Only for an app that is the whole screen (D94): Live asks for it
//! while one is ([`ToSession::Vrr`]), and the Floor switches it with the
//! next flip where the connector can without a modeset; elsewhere it
//! stays off. It is turned off when the Floor starts and set again as
//! Live wants it after a console switch.
//!
//! The screen follows its one monitor: switched off or unplugged, it goes
//! dark and the session goes on; back, the mode is set again; another
//! monitor or mode gets a screen of its own (`specs/floor.md`, part 4, A74).
//!
//! Not done (later, the hub's F4.2): a second monitor, tearing control and
//! gamma; touch screens, tablets' pens and
//! gestures. Output damage, direct scanout and fullscreen VRR are implemented;
//! real-seat acceptance remains owner validation.

#[cfg(feature = "session")]
mod backend;
#[cfg(feature = "session")]
mod connectors;
#[cfg(feature = "session")]
mod cursor_plane;
#[cfg(feature = "session")]
mod driver;
#[cfg(feature = "session")]
mod flight;
#[cfg(feature = "session")]
mod headless;
mod input;
#[cfg(feature = "session")]
mod monitor;
mod probe;
#[cfg(feature = "session")]
mod recovery;
#[cfg(feature = "session")]
mod refusals;
#[cfg(feature = "session")]
mod seat;
#[cfg(feature = "session")]
mod seat_epoch;
#[cfg(feature = "session")]
mod seat_loss;
#[cfg(feature = "session")]
mod virtual_screen;

use std::time::Duration;

use crate::DmabufLayout;

#[cfg(feature = "session")]
pub use backend::{MAX_SCANOUT_BUFFERS, OutputOptions, SessionError, SessionOutput, SessionSender};
#[cfg(feature = "session")]
pub use headless::{
    FlipTap, FlippedFrame, HeadlessOptions, HeadlessRecord, MAX_RECORDED_VBLANKS, Vblank,
};
pub use input::{
    Acceleration, Fingers, InputSettings, KeyInput, KeyOutcome, Keyboard, KeymapError, KeymapNames,
    PointerInput, PointerSettings, ScrollSource, absolute, axis, motion, vt_key,
};
pub use probe::{Connector, Gpu, ModeInfo, Plane, PlaneKind, ProbeError, gpus, probe};
#[cfg(feature = "session")]
pub use virtual_screen::{CommitKind, Ended, Fault, PointerSeen, VirtualScreen};

pub use crate::server::{DmabufPlane, Mods};

/// What the Floor tells Live about the screen.
#[derive(Debug)]
pub enum FromSession {
    /// The GPU that drives the screen, by its render node (`dev_t`): Live
    /// draws on it, and answers with [`ToSession::Targets`].
    Gpu {
        /// The render node.
        render_node: u64,
    },
    /// The screen is ready: its buffers are lent to Live, all of them
    /// Live's to draw into until presented.
    Screen(Screen),
    /// `frame` of screen `screen` is on the screen since vblank
    /// `sequence`, at `time` (`CLOCK_MONOTONIC`, when the driver gives
    /// it). One per flip: the time to draw the next frame from.
    Shown {
        /// The screen's number.
        screen: u64,
        /// What is shown: a buffer of the screen's or a client's.
        frame: Frame,
        /// The vblank's number (the CRTC's counter).
        sequence: u32,
        /// When it happened, on the monotonic clock.
        time: Option<Duration>,
    },
    /// `frame` of screen `screen` is Live's again: nothing shows it, or
    /// it was presented and dropped unshown. A client's buffer may go
    /// back to its client.
    Free {
        /// The screen's number.
        screen: u64,
        /// The buffer of the screen's or the client's.
        frame: Frame,
    },
    /// Client buffer `id`, presented with [`ToSession::Scanout`], cannot
    /// be shown as it is (its layout, size or the driver): it is Live's
    /// again, and Live draws it into its frames instead.
    Refused {
        /// The screen's number.
        screen: u64,
        /// The client buffer.
        id: u64,
    },
    /// The session paused (a VT switch away, or access denied while the seat
    /// may be going): every buffer is Live's and nothing is shown until
    /// [`FromSession::Resumed`].
    Paused,
    /// The session is active again: present a frame (it sets the mode).
    Resumed {
        /// The seat's epoch from here on: every frame drawn now carries it
        /// ([`ToSession::Present`]), and the Floor drops one of an older
        /// epoch, which was on its way when the seat went.
        epoch: u64,
    },
    /// The cursor plane is put aside, as a commit with it was refused: Live
    /// draws the pointer into its frames ([`PointerIn::Frame`]) until
    /// [`FromSession::CursorRestored`]. The plane keeps showing the pointer
    /// where it was until the first such frame is on the screen; a frame that
    /// leaves the pointer to the plane goes back unshown.
    CursorDisabled,
    /// The cursor plane may be used again: Live sends the pointer's picture
    /// and place and draws a frame without it.
    CursorRestored {
        /// The plane's size, as in [`Screen::cursor`].
        size: (u32, u32),
    },
    /// A key of the seat's keyboard (never Ctrl+Alt+F1 to F12, which
    /// switch consoles). Live repeats held keys itself.
    Key(KeyInput),
    /// The seat's pointer moved, clicked or scrolled.
    Pointer(PointerInput),
    /// The Floor gave up the screen and will send nothing more.
    Stopped(String),
}

/// A screen and the buffers lent for it.
#[derive(Debug)]
pub struct Screen {
    /// Its number: [`ToSession::Present`] names it, so a buffer of an
    /// older screen is never mistaken for one of this.
    pub serial: u64,
    /// The seat's epoch as the screen is lent, until the next
    /// [`FromSession::Resumed`].
    pub epoch: u64,
    /// The connector's name (`DP-1`).
    pub connector: String,
    /// The mode's size in pixels.
    pub size: (u32, u32),
    /// The monitor's size in millimetres, as it says (EDID); some say
    /// nothing or only their aspect ratio.
    pub size_mm: Option<(u32, u32)>,
    /// The mode's refresh in millihertz.
    pub refresh_mhz: u32,
    /// The cursor plane's size in pixels, when the screen has one Live
    /// may put the pointer on ([`ToSession::CursorImage`]); `None`: Live
    /// draws the pointer into its frames.
    pub cursor: Option<(u32, u32)>,
    /// DRM format of every buffer.
    pub format: u32,
    /// DRM format modifier of every buffer.
    pub modifier: u64,
    /// The buffers, numbered by their place here: each the Floor's own
    /// copy of the plane's file.
    pub buffers: Vec<DmabufPlane>,
}

/// A damaged rectangle in physical screen pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DamageRect {
    /// Left edge.
    pub x: i32,
    /// Top edge.
    pub y: i32,
    /// Width, never zero.
    pub width: u32,
    /// Height, never zero.
    pub height: u32,
}

/// Who shows the pointer while a frame is on the screen. The Floor turns the
/// cursor plane on or off in the commit that shows the frame, so the pointer
/// is seen once whatever the plane did before.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PointerIn {
    /// The cursor plane, where Live puts it ([`ToSession::CursorAt`]).
    #[default]
    Plane,
    /// The frame: Live drew the pointer, or there is none to see.
    Frame,
}

/// Maximum number of damage rectangles accepted for one presentation.
/// More rectangles are cheaper and safer as a full-frame update.
pub const MAX_DAMAGE_RECTS: usize = 64;

/// Maximum number of render-target layout offers considered in one session
/// handshake. The protocol is internal, but bounding it keeps malformed or
/// accidentally duplicated metadata from turning target selection into an
/// unbounded search.
pub const MAX_TARGET_LAYOUTS: usize = 4096;

/// Maximum number of formats or modifier records accepted from one DRM
/// `IN_FORMATS` description. Kernel metadata is trusted by the driver, but a
/// malformed blob must still have a bounded parsing cost at this boundary.
const MAX_LAYOUT_RECORDS: usize = 4096;

/// What Live tells the Floor about the screen.
#[derive(Debug)]
pub enum ToSession {
    /// Live draws on the GPU with render node `render_node` (`dev_t`)
    /// and can draw into these layouts (DRM format, modifier and maximum
    /// dimensions). The Floor makes the screen with one of them only when
    /// the selected mode fits the reported limit.
    Targets {
        /// Live's render node.
        render_node: u64,
        /// The layouts.
        layouts: Vec<DmabufLayout>,
    },
    /// Show buffer `buffer` of screen `screen`: Live's GPU finished
    /// drawing it.
    Present {
        /// The screen's number.
        screen: u64,
        /// The seat's epoch as the frame was submitted, not as it is sent:
        /// the GPU may finish it after the seat went and came back.
        epoch: u64,
        /// The buffer.
        buffer: usize,
        /// Damage in physical pixels. `None` means the whole buffer.
        damage: Option<Vec<DamageRect>>,
        /// Who shows the pointer while this frame is on the screen.
        pointer: PointerIn,
    },
    /// Show client buffer `id` as it is, the whole screen, in place of
    /// a frame of Live's (direct scanout): presented as
    /// [`ToSession::Present`] presents a buffer, and Live's until it is
    /// [`FromSession::Free`] (or [`FromSession::Refused`]). `plane` is
    /// the buffer's (one plane, `size` the screen's, its contents
    /// finished); the Floor makes a framebuffer of it the first time and
    /// keeps it until [`ToSession::Forget`].
    Scanout {
        /// The screen's number.
        screen: u64,
        /// The seat's epoch, as in [`ToSession::Present`].
        epoch: u64,
        /// The client buffer, numbered by Live.
        id: u64,
        /// Its plane.
        plane: DmabufPlane,
        /// Its width and height.
        size: (u32, u32),
    },
    /// Client buffer `id` is gone: its framebuffer may go once the
    /// screen no longer shows it.
    Forget(u64),
    /// Variable refresh rate on (an app is the whole screen, D94) or off
    /// (the desktop). The Floor switches it only where that needs no
    /// modeset, with the next flip; elsewhere it stays off.
    Vrr(bool),
    /// How the pointing devices behave, now and as they are plugged in
    /// (libinput's natural scrolling, acceleration, speed and tapping;
    /// scroll distance). Until it comes, [`InputSettings::default`].
    Input(InputSettings),
    /// The pointer's picture for the cursor plane: `size` pixels (the
    /// plane's, [`Screen::cursor`]) in ARGB8888 (B, G, R, A bytes,
    /// premultiplied), row by row, the pointer's tip at `hotspot`.
    CursorImage {
        /// The pixels.
        pixels: Vec<u8>,
        /// Width and height.
        size: (u32, u32),
        /// The tip, from the top left.
        hotspot: (i32, i32),
    },
    /// Where the pointer is on the screen, in pixels; `None` hides it.
    CursorAt(Option<(i32, i32)>),
    /// Give the screen up and stop.
    Shutdown,
}

/// The most client framebuffers the Floor keeps for direct scanout: a
/// client's swapchain is two to four buffers; more are let go, oldest
/// first, once nothing shows them.
pub const CLIENT_FRAMEBUFFERS: usize = 8;

/// A mode's refresh in millihertz, from its pixel clock (kHz), totals and
/// flags, as the kernel computes it (`drm_mode_vrefresh`, rounded to the
/// nearest millihertz instead of hertz).
#[must_use]
pub fn refresh_mhz(
    clock_khz: u32,
    htotal: u16,
    vtotal: u16,
    interlace: bool,
    doublescan: bool,
    vscan: u16,
) -> u32 {
    let mut frame = u64::from(htotal) * u64::from(vtotal);
    if frame == 0 {
        return 0;
    }
    let mut num = u64::from(clock_khz) * 1_000_000;
    if interlace {
        num *= 2;
    }
    if doublescan {
        frame *= 2;
    }
    if vscan > 1 {
        frame *= u64::from(vscan);
    }
    u32::try_from((num + frame / 2) / frame).unwrap_or(u32::MAX)
}

/// How long one refresh lasts at `refresh_mhz` (zero when unknown): the
/// time between two vblanks, to pace frames by.
#[must_use]
pub fn frame_time(refresh_mhz: u32) -> Duration {
    if refresh_mhz == 0 {
        return Duration::ZERO;
    }
    Duration::from_nanos(1_000_000_000_000 / u64::from(refresh_mhz))
}

/// The mode to use of `modes`: the preferred mode's size at the highest
/// refresh offered for that size (a monitor often prefers 60 Hz at its
/// native size and offers 144 Hz too); without a preferred mode, the
/// largest, then fastest. Interlaced modes are never picked. `None` when
/// nothing is left.
#[must_use]
pub fn pick_mode(modes: &[ModeInfo]) -> Option<usize> {
    let usable = |m: &&ModeInfo| !m.interlaced;
    let size = modes
        .iter()
        .filter(usable)
        .find(|m| m.preferred)
        .map(|m| m.size)
        .or_else(|| {
            modes
                .iter()
                .filter(usable)
                .map(|m| m.size)
                .max_by_key(|s| u32::from(s.0) * u32::from(s.1))
        })?;
    modes
        .iter()
        .enumerate()
        .filter(|(_, m)| usable(m) && m.size == size)
        .max_by_key(|(i, m)| (m.refresh_mhz, m.preferred, std::cmp::Reverse(*i)))
        .map(|(i, _)| i)
}

/// A layout to try for the scanout buffers: a format and the modifiers
/// GBM may pick from. The size is already known to fit Live's importer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Candidate {
    /// DRM format.
    pub format: u32,
    /// Modifiers both the plane and Live take, in the plane's order.
    pub modifiers: Vec<u64>,
}

/// The formats of a screen, best first: X formats (the screen has no use
/// for alpha), and B, G, R first (what every primary plane takes).
pub const FORMATS: [u32; 4] = [XRGB8888, ARGB8888, XBGR8888, ABGR8888];

const fn fourcc(code: &[u8; 4]) -> u32 {
    (code[0] as u32) | ((code[1] as u32) << 8) | ((code[2] as u32) << 16) | ((code[3] as u32) << 24)
}

/// `DRM_FORMAT_XRGB8888`.
pub const XRGB8888: u32 = fourcc(b"XR24");
/// `DRM_FORMAT_ARGB8888`.
pub const ARGB8888: u32 = fourcc(b"AR24");
/// `DRM_FORMAT_XBGR8888`.
pub const XBGR8888: u32 = fourcc(b"XB24");
/// `DRM_FORMAT_ABGR8888`.
pub const ABGR8888: u32 = fourcc(b"AB24");
/// `DRM_FORMAT_MOD_LINEAR`.
pub const MOD_LINEAR: u64 = 0;
/// `DRM_FORMAT_MOD_INVALID`: no explicit modifier.
pub const MOD_INVALID: u64 = 0x00ff_ffff_ffff_ffff;

/// The layouts to try, best first: for each of [`FORMATS`] that the
/// plane (`plane`, its format and modifier pairs) and Live (`targets`)
/// both take at `size`, one candidate with every modifier they share.
/// Empty when they share nothing or the importing device cannot handle the
/// selected mode dimensions.
#[must_use]
pub fn choose_layouts(
    plane: &[(u32, u64)],
    targets: &[DmabufLayout],
    size: (u32, u32),
) -> Vec<Candidate> {
    let plane = &plane[..plane.len().min(MAX_LAYOUT_RECORDS)];
    let targets = &targets[..targets.len().min(MAX_TARGET_LAYOUTS)];
    FORMATS
        .iter()
        .filter_map(|&format| {
            let mut modifiers: Vec<u64> = Vec::new();
            for &(f, m) in plane {
                if f == format
                    && m != MOD_INVALID
                    && targets.iter().any(|target| {
                        target.format == f
                            && target.modifier == m
                            && target.max_width >= size.0
                            && target.max_height >= size.1
                    })
                    && !modifiers.contains(&m)
                {
                    modifiers.push(m);
                }
            }
            (!modifiers.is_empty()).then_some(Candidate { format, modifiers })
        })
        .collect()
}

/// The format and modifier pairs of a plane's `IN_FORMATS` blob
/// (`struct drm_format_modifier_blob`), or `None` when it is not one.
/// Every offset and count is checked against the blob's length.
#[must_use]
pub fn parse_in_formats(blob: &[u8]) -> Option<Vec<(u32, u64)>> {
    let u32_at = |at: usize| -> Option<u32> {
        let b = blob.get(at..at.checked_add(4)?)?;
        Some(u32::from_ne_bytes(b.try_into().ok()?))
    };
    let u64_at = |at: usize| -> Option<u64> {
        let b = blob.get(at..at.checked_add(8)?)?;
        Some(u64::from_ne_bytes(b.try_into().ok()?))
    };
    // version, flags, count_formats, formats_offset, count_modifiers,
    // modifiers_offset.
    if u32_at(0)? != 1 {
        return None;
    }
    let count_formats = usize::try_from(u32_at(8)?).ok()?;
    let formats_offset = usize::try_from(u32_at(12)?).ok()?;
    let count_modifiers = usize::try_from(u32_at(16)?).ok()?;
    let modifiers_offset = usize::try_from(u32_at(20)?).ok()?;
    if count_formats > MAX_LAYOUT_RECORDS || count_modifiers > MAX_LAYOUT_RECORDS {
        return None;
    }
    let formats_end = formats_offset.checked_add(count_formats.checked_mul(4)?)?;
    let modifiers_end = modifiers_offset.checked_add(count_modifiers.checked_mul(24)?)?;
    if formats_end > blob.len() || modifiers_end > blob.len() {
        return None;
    }
    let mut formats = Vec::with_capacity(count_formats.min(256));
    for i in 0..count_formats {
        formats.push(u32_at(formats_offset.checked_add(i.checked_mul(4)?)?)?);
    }
    let mut pairs = Vec::new();
    for i in 0..count_modifiers {
        // struct drm_format_modifier: u64 formats (a bit per format from
        // `offset`), u32 offset, u32 pad, u64 modifier.
        let at = modifiers_offset.checked_add(i.checked_mul(24)?)?;
        let bits = u64_at(at)?;
        let offset = usize::try_from(u32_at(at.checked_add(8)?)?).ok()?;
        let modifier = u64_at(at.checked_add(16)?)?;
        for bit in 0..64 {
            if bits & (1 << bit) != 0 {
                let format = *formats.get(offset.checked_add(bit)?)?;
                pairs.push((format, modifier));
            }
        }
    }
    Some(pairs)
}

/// Where a scanout buffer is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Held {
    /// Live's: it may draw into it.
    Live,
    /// Presented, waiting for the flip in progress to end.
    Ready,
    /// In a flip (or the modeset) the driver has not finished.
    Flipping,
    /// On the screen.
    Shown,
}

/// What the Floor does next, from [`Flips`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Step {
    /// Put `buffer` on the screen: a page flip, or a commit that sets the
    /// mode when `modeset`.
    Flip {
        /// The buffer.
        buffer: usize,
        /// Set the mode with it.
        modeset: bool,
        /// Damage in physical pixels. `None` means the whole buffer.
        damage: Option<Vec<DamageRect>>,
    },
    /// `buffer` is Live's again: tell Live.
    Free(usize),
    /// `buffer` is on the screen now: tell Live, with the vblank.
    Shown(usize),
    /// Commit the screen's state alone, with an event: the cursor plane
    /// (it moved or changed) and the CRTC's settings (variable refresh),
    /// when no flip is coming to carry them.
    State,
    /// Put client buffer `id` on the screen as [`Step::Flip`] does.
    FlipClient {
        /// The client buffer, as Live names it.
        id: u64,
        /// Set the mode with it.
        modeset: bool,
    },
    /// Client buffer `id` is off the screen: tell Live (it gives it
    /// back to its client).
    FreeClient(u64),
    /// Client buffer `id` is on the screen now: tell Live.
    ShownClient(u64),
    /// The driver refused to show client buffer `id`: tell Live, which
    /// draws it instead.
    Refused(u64),
}

impl Step {
    /// A step that commits to the display (and so needs the DRM master),
    /// as opposed to one that only tells Live about a frame.
    #[must_use]
    pub fn is_commit(&self) -> bool {
        matches!(
            self,
            Step::Flip { .. } | Step::FlipClient { .. } | Step::State
        )
    }
}

/// What the screen shows, or is about to: one of its buffers, or a
/// client's buffer as it is (direct scanout).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Frame {
    /// The screen's buffer, by its place in [`Screen::buffers`].
    Buffer(usize),
    /// A client's buffer, by the number Live gave it
    /// ([`ToSession::Scanout`]).
    Client(u64),
}

/// The scanout buffers of one screen: which Live holds, which waits,
/// which flips and which is shown, and the cursor's commits. Pure: the
/// backend does the steps.
///
/// A frame is one of the screen's buffers or a client's buffer shown as
/// it is ([`Frame`]); both go the same way: presented, waiting behind a
/// flip (the newest wins), flipping, shown, then given back when another
/// replaces it.
///
/// Every flip carries the screen's state as it is then (the cursor plane,
/// variable refresh); a change of it with no flip coming goes in a commit
/// of its own ([`Step::State`]). One commit is in flight at a time: a
/// present waits behind a state commit as behind a flip, and a state
/// change behind either.
#[derive(Clone, Debug)]
pub struct Flips {
    /// Who shows the pointer, as each buffer was presented last.
    pointers: Vec<PointerIn>,
    ready: Option<PendingFrame>,
    flipping: Option<PendingFrame>,
    shown: Option<Frame>,
    active: bool,
    modeset: bool,
    /// A state-only commit is in flight.
    state: bool,
    /// The state changed since the last commit that carried it.
    state_dirty: bool,
    /// No commit starts now ([`Flips::hold`]): frames wait.
    held_off: bool,
    /// The monitor is gone ([`Flips::go_dark`]): no commit starts, frames
    /// wait.
    dark: bool,
    /// The monitor is back ([`Flips::lit`]): the frame shown before it went
    /// is shown again with the mode, unless a newer one comes first.
    relight: bool,
}

#[derive(Clone, Debug)]
struct PendingFrame {
    frame: Frame,
    damage: Option<Vec<DamageRect>>,
    /// Shown again after the monitor came back: Live was told of it.
    again: bool,
}

/// [`Flips::present`] of a buffer the screen does not have.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NotLive(pub usize);

fn free(frame: Frame) -> Step {
    match frame {
        Frame::Buffer(b) => Step::Free(b),
        Frame::Client(id) => Step::FreeClient(id),
    }
}

fn free_pending(frame: PendingFrame) -> Step {
    free(frame.frame)
}

fn sanitize_damage(damage: Option<Vec<DamageRect>>) -> Option<Vec<DamageRect>> {
    let rects = damage?;
    if rects.len() > MAX_DAMAGE_RECTS
        || rects
            .iter()
            .any(|r| r.x < 0 || r.y < 0 || r.width == 0 || r.height == 0)
    {
        return None;
    }
    (!rects.is_empty()).then_some(rects)
}

fn shown(frame: Frame) -> Step {
    match frame {
        Frame::Buffer(b) => Step::Shown(b),
        Frame::Client(id) => Step::ShownClient(id),
    }
}

impl Flips {
    /// `count` buffers, all Live's, the mode not set yet.
    #[must_use]
    pub fn new(count: usize) -> Flips {
        Flips {
            pointers: vec![PointerIn::Plane; count],
            ready: None,
            flipping: None,
            shown: None,
            active: true,
            modeset: true,
            state: false,
            state_dirty: false,
            held_off: false,
            dark: false,
            relight: false,
        }
    }

    /// Where `buffer` is.
    #[must_use]
    pub fn held(&self, buffer: usize) -> Option<Held> {
        if buffer >= self.pointers.len() {
            return None;
        }
        let b = Frame::Buffer(buffer);
        Some(if self.ready.as_ref().is_some_and(|f| f.frame == b) {
            Held::Ready
        } else if self.flipping.as_ref().is_some_and(|f| f.frame == b) {
            Held::Flipping
        } else if self.shown == Some(b) {
            Held::Shown
        } else {
            Held::Live
        })
    }

    /// Whether client buffer `id` waits, flips or is shown: the Floor
    /// keeps its framebuffer while it does.
    #[must_use]
    pub fn uses_client(&self, id: u64) -> bool {
        let c = Frame::Client(id);
        self.ready.as_ref().is_some_and(|f| f.frame == c)
            || self.flipping.as_ref().is_some_and(|f| f.frame == c)
            || self.shown == Some(c)
    }

    /// Who shows the pointer once `commit` is on the screen: with the frame
    /// it shows, or the one that stays when it changes the state alone. An
    /// app's own buffer never has Live's pointer in it.
    #[must_use]
    pub fn pointer_with(&self, commit: &Step) -> PointerIn {
        let buffer = match commit {
            Step::Flip { buffer, .. } => Some(*buffer),
            Step::State => match self.shown {
                Some(Frame::Buffer(buffer)) => Some(buffer),
                _ => None,
            },
            _ => None,
        };
        buffer
            .and_then(|buffer| self.pointers.get(buffer).copied())
            .unwrap_or_default()
    }

    /// Whether the session is active (not paused).
    #[must_use]
    pub fn active(&self) -> bool {
        self.active
    }

    /// Whether a commit is in flight: a flip or a commit of the state alone,
    /// whose vblank has not come.
    #[must_use]
    pub fn in_flight(&self) -> bool {
        self.busy()
    }

    /// A commit is in flight: a flip or a cursor commit.
    fn busy(&self) -> bool {
        self.state || self.flipping.is_some()
    }

    fn start(&mut self, pending: PendingFrame) -> Step {
        self.relight = false;
        let frame = pending.frame;
        let damage = pending.damage.clone();
        self.flipping = Some(pending);
        // The flip carries the cursor as it is.
        self.state_dirty = false;
        let modeset = std::mem::take(&mut self.modeset);
        let damage = (!modeset).then_some(damage).flatten();
        match frame {
            Frame::Buffer(buffer) => Step::Flip {
                buffer,
                modeset,
                damage,
            },
            Frame::Client(id) => Step::FlipClient { id, modeset },
        }
    }

    /// After a commit ended or failed: the waiting frame flips, else a
    /// cursor change waiting goes alone.
    fn next(&mut self) -> Option<Step> {
        if self.held_off || self.dark {
            return None;
        }
        if let Some(next) = self.ready.take() {
            return Some(self.start(next));
        }
        if self.relight
            && self.active
            && let Some(frame) = self.shown.take()
        {
            return Some(self.start(PendingFrame {
                frame,
                damage: None,
                again: true,
            }));
        }
        if self.state_dirty && self.active && !self.modeset {
            self.state_dirty = false;
            self.state = true;
            return Some(Step::State);
        }
        None
    }

    /// Start no commit until [`Flips::try_again`] or a pause: the driver
    /// refused one, and the next is tried a little later. A frame presented
    /// meanwhile waits as behind a flip, the newest wins.
    pub fn hold(&mut self) {
        self.held_off = true;
    }

    /// The hold is over: the waiting frame flips, or a waiting state change
    /// goes.
    pub fn try_again(&mut self) -> Vec<Step> {
        self.held_off = false;
        if self.busy() {
            return Vec::new();
        }
        self.next().into_iter().collect()
    }

    /// The screen's state changed (the cursor moved or changed, variable
    /// refresh was switched). It goes now in a commit of its own when
    /// nothing is in flight and a frame is shown; else with the next
    /// commit (a flip carries it; the mode is set with a frame).
    pub fn state_changed(&mut self) -> Vec<Step> {
        self.state_dirty = true;
        if self.busy() {
            return Vec::new();
        }
        self.next().into_iter().collect()
    }

    /// The driver refused a state-only commit, or there was nothing to
    /// commit it with: it is dropped (the next change or flip carries the
    /// state), and a waiting frame flips.
    pub fn state_failed(&mut self) -> Vec<Step> {
        if !self.state {
            return Vec::new();
        }
        self.state = false;
        self.state_dirty = false;
        self.next().into_iter().collect()
    }

    fn present_frame(&mut self, frame: Frame, damage: Option<Vec<DamageRect>>) -> Vec<Step> {
        let pending = PendingFrame {
            frame,
            damage,
            again: false,
        };
        if !self.active {
            return vec![free_pending(pending)];
        }
        if self.busy() || self.held_off || self.dark {
            let old = self.ready.replace(pending);
            return old.map(free_pending).into_iter().collect();
        }
        vec![self.start(pending)]
    }

    /// Live presents `buffer`. While paused it goes straight back to
    /// Live; while a flip is in progress it waits (replacing, and giving
    /// back, a frame that waited); otherwise it flips.
    ///
    /// # Errors
    /// When the screen has no such buffer: nothing changes.
    pub fn present(&mut self, buffer: usize) -> Result<Vec<Step>, NotLive> {
        self.present_with_damage(buffer, None, PointerIn::Plane)
    }

    /// Live presents `buffer` with the physical rectangles changed since its
    /// previous contents. `None` means the whole buffer changed. `pointer`
    /// says who shows the pointer with it.
    ///
    /// A buffer the Floor still has is not shown twice: one waiting or
    /// flipping is answered when its turn comes, one on the screen at once
    /// (what Live drew into it is seen already).
    ///
    /// # Errors
    /// As [`Flips::present`].
    pub fn present_with_damage(
        &mut self,
        buffer: usize,
        damage: Option<Vec<DamageRect>>,
        pointer: PointerIn,
    ) -> Result<Vec<Step>, NotLive> {
        match self.held(buffer).ok_or(NotLive(buffer))? {
            Held::Live => {}
            Held::Shown => return Ok(vec![Step::Shown(buffer)]),
            Held::Flipping => {
                self.answer_in_flight(Frame::Buffer(buffer));
                return Ok(Vec::new());
            }
            Held::Ready => {
                // Drawn over while it waits: what changed is not known.
                if let Some(ready) = &mut self.ready {
                    ready.damage = None;
                }
                return Ok(Vec::new());
            }
        }
        if let Some(slot) = self.pointers.get_mut(buffer) {
            *slot = pointer;
        }
        Ok(self.present_frame(Frame::Buffer(buffer), sanitize_damage(damage)))
    }

    /// Live presents client buffer `id` to be shown as it is: as
    /// [`Flips::present`]. One already waiting or flipping is answered when its
    /// turn comes, one on the screen at once: none is released twice.
    pub fn present_client(&mut self, id: u64) -> Vec<Step> {
        if self.shown == Some(Frame::Client(id)) {
            return vec![Step::ShownClient(id)];
        }
        if self.uses_client(id) {
            self.answer_in_flight(Frame::Client(id));
            return Vec::new();
        }
        self.present_frame(Frame::Client(id), None)
    }

    /// Live presents `frame`, which is in flight: when it is shown again
    /// after the monitor came back, Live is told at its vblank after all.
    fn answer_in_flight(&mut self, frame: Frame) {
        if let Some(flipping) = self.flipping.as_mut().filter(|f| f.frame == frame) {
            flipping.again = false;
        }
    }

    /// The commit in flight ended (its vblank came). A flip's frame is
    /// shown and the one shown before goes back; then a waiting frame
    /// flips, or a cursor change waiting goes.
    pub fn flipped(&mut self) -> Vec<Step> {
        let Some(new) = self.flipping.take() else {
            if std::mem::take(&mut self.state) {
                return self.next().into_iter().collect();
            }
            return Vec::new();
        };
        let mut steps: Vec<Step> = self
            .shown
            .replace(new.frame)
            .map(free)
            .into_iter()
            .collect();
        if !new.again {
            steps.push(shown(new.frame));
        }
        steps.extend(self.next());
        steps
    }

    /// The driver refused the flip of `buffer` (a `Step::Flip` with
    /// `modeset`): it goes back to Live, the mode is set again with the
    /// next flip when it was a modeset, and a waiting frame flips.
    pub fn failed(&mut self, buffer: usize, modeset: bool) -> Vec<Step> {
        self.failed_frame(Frame::Buffer(buffer), modeset)
    }

    /// The driver refused to show client buffer `id` (a
    /// [`Step::FlipClient`], or its framebuffer could not be made): as
    /// [`Flips::failed`], and Live is told it was refused rather than
    /// that it is free.
    pub fn failed_client(&mut self, id: u64, modeset: bool) -> Vec<Step> {
        self.failed_frame(Frame::Client(id), modeset)
    }

    fn failed_frame(&mut self, frame: Frame, modeset: bool) -> Vec<Step> {
        let Some(failed) = self.flipping.take_if(|f| f.frame == frame) else {
            return Vec::new();
        };
        self.modeset |= modeset;
        if failed.again {
            // The screen still shows it, as before the commit: it is tried
            // again, and Live hears nothing of it.
            self.shown = Some(frame);
            self.relight = true;
            return self.next().into_iter().collect();
        }
        let mut steps = vec![match frame {
            Frame::Buffer(b) => Step::Free(b),
            Frame::Client(id) => Step::Refused(id),
        }];
        steps.extend(self.next());
        steps
    }

    /// The monitor is gone: no commit starts until [`Flips::lit`]. Frames
    /// presented meanwhile wait, the newest wins, and the one shown stays
    /// (nothing shows it, and nothing draws into it). A commit in flight
    /// ends at its vblank or its time limit.
    pub fn go_dark(&mut self) {
        self.dark = true;
        self.relight = false;
        // A pause after refused commits ends here: no commit is refused while
        // dark, and the monitor's return sets the mode anyway.
        self.held_off = false;
    }

    /// The monitor is back: the next flip sets the mode, with the newest
    /// frame waiting, or else the one shown before, again (Live is not told
    /// of it), so the picture comes back with no frame of Live's.
    pub fn lit(&mut self) -> Vec<Step> {
        self.dark = false;
        self.relight = true;
        self.modeset = true;
        if self.busy() {
            return Vec::new();
        }
        self.next().into_iter().collect()
    }

    /// The frame the commit in flight shows, if it is a flip.
    #[must_use]
    pub fn flipping(&self) -> Option<Frame> {
        self.flipping.as_ref().map(|f| f.frame)
    }

    /// Whether the monitor is gone ([`Flips::go_dark`]).
    #[must_use]
    pub fn dark(&self) -> bool {
        self.dark
    }

    /// The commit in flight never ended: its vblank did not come in time. As
    /// when the driver refuses it, a frame goes back to Live (an app's is
    /// refused, so Live draws it) and the next flip sets the mode, since what
    /// the screen shows now is not known; a state change is dropped (the
    /// next one carries the state). Then a waiting frame may flip.
    pub fn lost(&mut self) -> Vec<Step> {
        match self.flipping.as_ref().map(|f| f.frame) {
            Some(frame) => self.failed_frame(frame, true),
            None => self.state_failed(),
        }
    }

    /// The session paused: every frame goes back to Live (each one Live
    /// did not hold is freed), and the next flip sets the mode.
    pub fn pause(&mut self) -> Vec<Step> {
        self.active = false;
        self.modeset = true;
        // The modeset after the pause carries the cursor.
        self.state = false;
        self.state_dirty = false;
        self.held_off = false;
        self.relight = false;
        let pending = [self.flipping.take(), self.ready.take()];
        let mut frames = [self.shown.take(), None, None];
        for (slot, pending) in frames[1..].iter_mut().zip(pending) {
            *slot = pending.map(|p| p.frame);
        }
        frames.sort_by_key(|f| match f {
            Some(Frame::Buffer(b)) => (0, *b as u64),
            Some(Frame::Client(id)) => (1, *id),
            None => (2, 0),
        });
        frames.into_iter().flatten().map(free).collect()
    }

    /// The session is active again.
    pub fn resume(&mut self) {
        self.active = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mode(w: u16, h: u16, hz: u32, preferred: bool) -> ModeInfo {
        ModeInfo {
            size: (w, h),
            refresh_mhz: hz * 1000,
            preferred,
            interlaced: false,
            name: format!("{w}x{h}"),
        }
    }

    fn target(format: u32, modifier: u64) -> DmabufLayout {
        DmabufLayout {
            format,
            modifier,
            plane_count: 1,
            max_width: 8192,
            max_height: 8192,
        }
    }

    #[test]
    fn t10_refresh_is_computed_as_the_kernel_does() {
        // CEA 1920x1080@60: 148.5 MHz, 2200 by 1125.
        assert_eq!(refresh_mhz(148_500, 2200, 1125, false, false, 0), 60_000);
        // 2560x1440 at 165 Hz (CVT-RB2-like timings): 645 MHz,
        // 2640 by 1481.
        assert_eq!(refresh_mhz(645_000, 2640, 1481, false, false, 0), 164_968);
        // Interlaced counts fields, doublescan halves.
        assert_eq!(refresh_mhz(74_250, 2200, 1125, true, false, 0), 60_000);
        assert_eq!(refresh_mhz(148_500, 2200, 1125, false, true, 0), 30_000);
        assert_eq!(refresh_mhz(148_500, 2200, 1125, false, false, 2), 30_000);
        assert_eq!(refresh_mhz(148_500, 0, 1125, false, false, 0), 0);
        assert_eq!(frame_time(60_000), Duration::from_nanos(16_666_666));
        assert_eq!(frame_time(165_000), Duration::from_nanos(6_060_606));
        assert_eq!(frame_time(0), Duration::ZERO);
    }

    #[test]
    fn t11_the_preferred_size_at_its_highest_refresh_is_picked() {
        let modes = [
            mode(3840, 2160, 30, false),
            mode(2560, 1440, 60, true),
            mode(2560, 1440, 165, false),
            mode(2560, 1440, 144, false),
            mode(1920, 1080, 240, false),
        ];
        assert_eq!(pick_mode(&modes), Some(2));
        // Without a preferred mode: the largest, then fastest.
        let modes = [mode(1920, 1080, 60, false), mode(2560, 1440, 60, false)];
        assert_eq!(pick_mode(&modes), Some(1));
        // Interlaced modes are never picked.
        let mut i = mode(1920, 1080, 60, true);
        i.interlaced = true;
        assert_eq!(pick_mode(&[i.clone()]), None);
        assert_eq!(pick_mode(&[i, mode(1280, 720, 60, false)]), Some(1));
        assert_eq!(pick_mode(&[]), None);
    }

    #[test]
    fn t12_layouts_are_what_both_take_best_format_first() {
        const NV: u64 = 0x0300_0000_0060_6015;
        let plane = [
            (ARGB8888, MOD_LINEAR),
            (ARGB8888, NV),
            (XRGB8888, MOD_LINEAR),
            (XRGB8888, NV),
            (XRGB8888, MOD_INVALID),
            (fourcc(b"NV12"), MOD_LINEAR),
        ];
        let targets = [
            target(ARGB8888, NV),
            target(XRGB8888, NV),
            target(ABGR8888, NV),
        ];
        assert_eq!(
            choose_layouts(&plane, &targets, (2560, 1440)),
            vec![
                Candidate {
                    format: XRGB8888,
                    modifiers: vec![NV],
                },
                Candidate {
                    format: ARGB8888,
                    modifiers: vec![NV],
                },
            ]
        );
        assert!(choose_layouts(&plane, &[target(XRGB8888, 7)], (2560, 1440)).is_empty());
        assert!(
            choose_layouts(
                &plane,
                &[DmabufLayout {
                    max_width: 1920,
                    max_height: 1080,
                    plane_count: 1,
                    ..target(XRGB8888, NV)
                }],
                (2560, 1440)
            )
            .is_empty()
        );
    }

    #[test]
    fn target_layout_metadata_is_bounded_before_matching() {
        const NV: u64 = 0x0300_0000_0060_6015;
        let plane = [(XRGB8888, NV)];
        let mut targets = vec![target(ARGB8888, NV); MAX_TARGET_LAYOUTS];
        targets.push(target(XRGB8888, NV));
        assert!(choose_layouts(&plane, &targets, (1, 1)).is_empty());
    }

    #[test]
    fn drm_layout_metadata_counts_are_bounded_before_parsing() {
        let mut blob = vec![0u8; 24];
        blob[..4].copy_from_slice(&1u32.to_ne_bytes());
        blob[8..12].copy_from_slice(&((MAX_LAYOUT_RECORDS + 1) as u32).to_ne_bytes());
        blob[12..16].copy_from_slice(&24u32.to_ne_bytes());
        blob[16..20].copy_from_slice(&0u32.to_ne_bytes());
        assert_eq!(parse_in_formats(&blob), None);

        let mut blob = vec![0u8; 24];
        blob[..4].copy_from_slice(&1u32.to_ne_bytes());
        blob[8..12].copy_from_slice(&0u32.to_ne_bytes());
        blob[16..20].copy_from_slice(&((MAX_LAYOUT_RECORDS + 1) as u32).to_ne_bytes());
        blob[20..24].copy_from_slice(&24u32.to_ne_bytes());
        assert_eq!(parse_in_formats(&blob), None);
    }

    #[test]
    fn plane_layout_matching_is_bounded_before_searching() {
        const NV: u64 = 0x0300_0000_0060_6015;
        let mut plane = vec![(ARGB8888, NV); MAX_LAYOUT_RECORDS];
        plane.push((XRGB8888, NV));
        assert!(choose_layouts(&plane, &[target(XRGB8888, NV)], (1, 1)).is_empty());
    }

    /// An `IN_FORMATS` blob: a header, the formats, the modifiers.
    fn blob(formats: &[u32], modifiers: &[(u64, u32, u64)]) -> Vec<u8> {
        let mut b = Vec::new();
        let formats_offset = 24u32;
        let modifiers_offset = formats_offset + 4 * formats.len() as u32;
        for v in [
            1,
            0,
            formats.len() as u32,
            formats_offset,
            modifiers.len() as u32,
            modifiers_offset,
        ] {
            b.extend_from_slice(&v.to_ne_bytes());
        }
        for f in formats {
            b.extend_from_slice(&f.to_ne_bytes());
        }
        for (bits, offset, modifier) in modifiers {
            b.extend_from_slice(&bits.to_ne_bytes());
            b.extend_from_slice(&offset.to_ne_bytes());
            b.extend_from_slice(&0u32.to_ne_bytes());
            b.extend_from_slice(&modifier.to_ne_bytes());
        }
        b
    }

    #[test]
    fn t13_in_formats_is_read_and_a_bad_blob_refused() {
        let b = blob(
            &[XRGB8888, ARGB8888, ABGR8888],
            &[(0b011, 0, MOD_LINEAR), (0b10, 1, 9)],
        );
        assert_eq!(
            parse_in_formats(&b),
            Some(vec![
                (XRGB8888, MOD_LINEAR),
                (ARGB8888, MOD_LINEAR),
                (ABGR8888, 9)
            ])
        );
        // Cut short, a bit past the formats, another version.
        assert_eq!(parse_in_formats(&b[..b.len() - 1]), None);
        assert_eq!(parse_in_formats(&blob(&[XRGB8888], &[(0b10, 0, 0)])), None);
        let mut v2 = b.clone();
        v2[..4].copy_from_slice(&2u32.to_ne_bytes());
        assert_eq!(parse_in_formats(&v2), None);
        assert_eq!(parse_in_formats(&[]), None);
        // Offsets far past the end do not overflow.
        let mut far = b;
        far[12..16].copy_from_slice(&u32::MAX.to_ne_bytes());
        assert_eq!(parse_in_formats(&far), None);
    }

    #[test]
    fn t14_the_first_present_sets_the_mode_then_frames_flip_at_vblank() {
        let mut f = Flips::new(3);
        assert_eq!(
            f.present(0),
            Ok(vec![Step::Flip {
                buffer: 0,
                modeset: true,
                damage: None,
            }])
        );
        // Presented twice, or a buffer that is not one: refused.
        assert_eq!(f.present(0), Ok(vec![]), "its vblank answers");
        assert_eq!(f.present(3), Err(NotLive(3)));
        assert_eq!(f.flipped(), vec![Step::Shown(0)]);
        assert_eq!(
            f.present(1),
            Ok(vec![Step::Flip {
                buffer: 1,
                modeset: false,
                damage: None,
            }])
        );
        // The vblank shows 1 and gives 0 back.
        assert_eq!(f.flipped(), vec![Step::Free(0), Step::Shown(1)]);
        assert_eq!(f.held(0), Some(Held::Live));
        assert_eq!(f.held(1), Some(Held::Shown));
        // A vblank with no flip in progress does nothing.
        assert_eq!(f.flipped(), vec![]);
    }

    #[test]
    fn t15_a_present_during_a_flip_waits_and_the_newest_wins() {
        let mut f = Flips::new(3);
        f.present(0).expect("live");
        assert_eq!(f.present(1), Ok(vec![]));
        assert_eq!(f.held(1), Some(Held::Ready));
        // 2 replaces 1, which goes back unshown.
        assert_eq!(f.present(2), Ok(vec![Step::Free(1)]));
        assert_eq!(
            f.flipped(),
            vec![
                Step::Shown(0),
                Step::Flip {
                    buffer: 2,
                    modeset: false,
                    damage: None,
                }
            ]
        );
        assert_eq!(f.flipped(), vec![Step::Free(0), Step::Shown(2)]);
    }

    #[test]
    fn a_replaced_frame_keeps_only_the_new_damage() {
        let mut f = Flips::new(3);
        let first = vec![DamageRect {
            x: 1,
            y: 2,
            width: 3,
            height: 4,
        }];
        let newest = vec![DamageRect {
            x: 10,
            y: 20,
            width: 30,
            height: 40,
        }];
        assert_eq!(
            f.present_with_damage(0, Some(first.clone()), PointerIn::Plane),
            Ok(vec![Step::Flip {
                buffer: 0,
                modeset: true,
                damage: None,
            }])
        );
        assert_eq!(
            f.present_with_damage(1, Some(first.clone()), PointerIn::Plane),
            Ok(vec![])
        );
        assert_eq!(
            f.present_with_damage(2, Some(newest.clone()), PointerIn::Plane),
            Ok(vec![Step::Free(1)])
        );
        assert_eq!(
            f.flipped(),
            vec![
                Step::Shown(0),
                Step::Flip {
                    buffer: 2,
                    modeset: false,
                    damage: Some(newest),
                },
            ]
        );
    }

    #[test]
    fn malformed_or_unbounded_damage_falls_back_to_full_frame() {
        let mut f = Flips::new(2);
        assert_eq!(
            f.present_with_damage(
                0,
                Some(vec![DamageRect {
                    x: -1,
                    y: 0,
                    width: 1,
                    height: 1,
                }]),
                PointerIn::Plane,
            ),
            Ok(vec![Step::Flip {
                buffer: 0,
                modeset: true,
                damage: None,
            }])
        );
        f.flipped();
        let too_many = vec![
            DamageRect {
                x: 0,
                y: 0,
                width: 1,
                height: 1,
            };
            MAX_DAMAGE_RECTS + 1
        ];
        assert_eq!(
            f.present_with_damage(1, Some(too_many), PointerIn::Plane),
            Ok(vec![Step::Flip {
                buffer: 1,
                modeset: false,
                damage: None,
            }])
        );
    }

    #[test]
    fn t16_a_refused_flip_gives_the_buffer_back_and_keeps_the_modeset() {
        let mut f = Flips::new(3);
        f.present(0).expect("live");
        f.present(1).expect("live");
        assert_eq!(
            f.failed(0, true),
            vec![
                Step::Free(0),
                Step::Flip {
                    buffer: 1,
                    modeset: true,
                    damage: None,
                }
            ]
        );
        // Not flipping: nothing.
        assert_eq!(f.failed(0, false), vec![]);
    }

    #[test]
    fn a_lost_flip_gives_its_frame_back_and_the_next_one_sets_the_mode() {
        let mut f = Flips::new(3);
        f.present(0).expect("live");
        f.flipped();
        assert_eq!(f.lost(), vec![], "nothing in flight");
        f.present(1).expect("live");
        f.present(2).expect("live");
        assert!(f.in_flight());
        assert_eq!(
            f.lost(),
            vec![
                Step::Free(1),
                Step::Flip {
                    buffer: 2,
                    modeset: true,
                    damage: None,
                }
            ],
            "the shown frame stays, the waiting one goes with the mode"
        );
        assert_eq!(f.held(0), Some(Held::Shown));
        assert_eq!(f.present_client(7), vec![]);
        f.flipped();
        assert_eq!(f.lost(), vec![Step::Refused(7)], "an app's frame is drawn");
        assert!(!f.in_flight());
    }

    #[test]
    fn a_lost_state_commit_holds_back_neither_frames_nor_the_pointer() {
        let mut f = Flips::new(3);
        f.present(0).expect("live");
        f.flipped();
        assert_eq!(f.state_changed(), vec![Step::State]);
        assert_eq!(f.present(1), Ok(vec![]), "it waits behind the state");
        assert_eq!(
            f.lost(),
            vec![Step::Flip {
                buffer: 1,
                modeset: false,
                damage: None,
            }]
        );
        f.flipped();
        assert_eq!(f.state_changed(), vec![Step::State], "the pointer moves on");
    }

    fn flip(buffer: usize, modeset: bool) -> Step {
        Step::Flip {
            buffer,
            modeset,
            damage: None,
        }
    }

    #[test]
    fn without_a_monitor_nothing_commits_and_the_newest_frame_waits() {
        let mut f = Flips::new(3);
        f.present(0).expect("live");
        f.flipped();
        f.go_dark();
        assert_eq!(f.present(1), Ok(vec![]));
        assert_eq!(f.present(2), Ok(vec![Step::Free(1)]), "the newest wins");
        assert_eq!(f.state_changed(), vec![], "nor the pointer");
        assert_eq!(f.try_again(), vec![], "a pause's end does not light it");
        assert_eq!(f.held(0), Some(Held::Shown), "nothing draws into it");
        assert_eq!(f.lit(), vec![flip(2, true)]);
        assert_eq!(
            f.flipped(),
            vec![Step::Free(0), Step::Shown(2)],
            "the pointer went with the mode"
        );
    }

    #[test]
    fn a_monitor_back_shows_the_last_frame_again_with_the_mode() {
        let mut f = Flips::new(3);
        f.present(0).expect("live");
        f.flipped();
        f.go_dark();
        assert_eq!(f.lit(), vec![flip(0, true)], "with no frame of Live's");
        assert_eq!(f.held(0), Some(Held::Flipping));
        assert_eq!(f.flipped(), vec![], "Live hears nothing of it");
        assert_eq!(f.held(0), Some(Held::Shown));
        assert_eq!(f.present(1), Ok(vec![flip(1, false)]));
        assert_eq!(f.flipped(), vec![Step::Free(0), Step::Shown(1)], "once");
    }

    #[test]
    fn a_refused_relight_keeps_the_frame_on_the_screen_and_is_tried_again() {
        let mut f = Flips::new(3);
        f.present(0).expect("live");
        f.flipped();
        f.go_dark();
        f.lit();
        f.hold();
        assert_eq!(f.failed(0, true), vec![], "Live hears nothing of it");
        assert_eq!(f.held(0), Some(Held::Shown));
        assert_eq!(f.try_again(), vec![flip(0, true)]);
        assert_eq!(f.pause(), vec![Step::Free(0)], "given back once");
    }

    #[test]
    fn a_monitor_back_during_a_flip_sets_the_mode_after_it() {
        let mut f = Flips::new(3);
        f.present(0).expect("live");
        f.go_dark();
        assert_eq!(f.lit(), vec![], "one commit at a time");
        assert_eq!(f.flipped(), vec![Step::Shown(0), flip(0, true)]);
        assert_eq!(f.present(0), Ok(vec![]), "Live presents it again");
        assert_eq!(f.flipped(), vec![Step::Shown(0)], "and is answered");
    }

    #[test]
    fn a_client_frame_shown_again_is_kept_until_replaced() {
        let mut f = Flips::new(3);
        f.present_client(5);
        f.flipped();
        f.go_dark();
        assert_eq!(
            f.lit(),
            vec![Step::FlipClient {
                id: 5,
                modeset: true
            }]
        );
        assert!(f.uses_client(5));
        assert_eq!(f.flipped(), vec![]);
        f.present(0).expect("live");
        assert_eq!(f.flipped(), vec![Step::FreeClient(5), Step::Shown(0)]);
    }

    #[test]
    fn a_failed_page_flip_returns_only_the_failed_frame_and_retries_the_waiting_one() {
        use Step::*;

        let mut f = Flips::new(3);
        f.present(0).expect("live");
        assert_eq!(f.flipped(), vec![Shown(0)]);
        assert_eq!(
            f.present(1).unwrap(),
            vec![Flip {
                buffer: 1,
                modeset: false,
                damage: None,
            }]
        );
        assert_eq!(f.present(2), Ok(vec![]), "the newest frame waits");

        // A page-flip error returns only the frame the driver rejected. The
        // already-shown frame remains on screen, and the waiting frame is
        // retried without accidentally repeating the old frame or losing the
        // cursor/modeset state.
        assert_eq!(
            f.failed(1, false),
            vec![
                Free(1),
                Flip {
                    buffer: 2,
                    modeset: false,
                    damage: None,
                },
            ]
        );
        assert_eq!(f.held(0), Some(Held::Shown));
        assert_eq!(f.held(1), Some(Held::Live));
        assert_eq!(f.held(2), Some(Held::Flipping));

        // A duplicate late failure for the old frame must be harmless.
        assert!(f.failed(1, false).is_empty());
        assert_eq!(f.flipped(), vec![Free(0), Shown(2)]);
    }

    #[test]
    fn a_failed_modeset_keeps_the_modeset_requirement_for_the_retry() {
        use Step::*;

        let mut f = Flips::new(2);
        assert_eq!(
            f.present(0).unwrap(),
            vec![Flip {
                buffer: 0,
                modeset: true,
                damage: None,
            }]
        );
        assert_eq!(f.failed(0, true), vec![Free(0)]);
        assert_eq!(f.held(0), Some(Held::Live));

        // The next attempt must set the mode again, even after the failed
        // modeset reported no vblank and no frame became shown.
        assert_eq!(
            f.present(1).unwrap(),
            vec![Flip {
                buffer: 1,
                modeset: true,
                damage: None,
            }]
        );
    }

    #[test]
    fn t17_a_pause_gives_every_buffer_back_and_the_resume_sets_the_mode() {
        let mut f = Flips::new(3);
        f.present(0).expect("live");
        f.flipped();
        f.present(1).expect("live");
        f.present(2).expect("live");
        let mut freed = f.pause();
        freed.sort_by_key(|s| match s {
            Step::Free(b) => *b,
            _ => usize::MAX,
        });
        assert_eq!(freed, vec![Step::Free(0), Step::Free(1), Step::Free(2)]);
        assert!(!f.active());
        // While paused a present goes straight back, and a late vblank
        // does nothing.
        assert_eq!(f.present(1), Ok(vec![Step::Free(1)]));
        assert_eq!(f.flipped(), vec![]);
        f.resume();
        assert_eq!(
            f.present(2),
            Ok(vec![Step::Flip {
                buffer: 2,
                modeset: true,
                damage: None,
            }])
        );
    }

    #[test]
    fn terminal_pause_releases_every_held_frame_once_and_ignores_late_events() {
        use Step::*;

        let mut f = Flips::new(3);
        f.present(0).expect("live");
        assert_eq!(f.flipped(), vec![Shown(0)]);
        assert_eq!(
            f.present_client(41),
            vec![FlipClient {
                id: 41,
                modeset: false
            }]
        );
        assert_eq!(f.present(1), Ok(vec![]));

        let mut released = f.pause();
        released.sort_by_key(|step| match step {
            Free(buffer) => (0, *buffer as u64),
            FreeClient(id) => (1, *id),
            _ => (2, 0),
        });
        assert_eq!(released, vec![Free(0), Free(1), FreeClient(41)]);
        assert!(!f.active());

        // A vblank or a failure callback already queued by the dead output
        // must not revive the frame ledger or release anything twice.
        assert!(f.flipped().is_empty());
        assert!(f.failed_client(41, false).is_empty());
        assert_eq!(f.present(2), Ok(vec![Free(2)]));
        assert!(f.pause().is_empty());

        f.resume();
        assert_eq!(
            f.present(2),
            Ok(vec![Flip {
                buffer: 2,
                modeset: true,
                damage: None,
            }])
        );
    }

    /// A63: the kernel takes the DRM master before libseat's pause
    /// arrives, so the backend pauses the ledger on the permission error
    /// and the seat's own pause follows. Both orders end in one state,
    /// with every frame released once.
    #[test]
    fn a63_a_permission_error_then_the_seat_pause_releases_once() {
        use Step::*;

        let mut f = Flips::new(3);
        f.present(0).expect("live");
        f.flipped();
        f.present(1).expect("live");
        // The flip of 1 is in flight; 2 waits.
        f.present(2).expect("live");
        // The backend's reaction to EACCES on the flip: pause the ledger.
        let mut lost = f.pause();
        lost.sort_by_key(|s| if let Free(b) = s { *b } else { usize::MAX });
        assert_eq!(lost, vec![Free(0), Free(1), Free(2)]);
        // The failure callback of the lost flip, then the seat's pause.
        assert!(f.failed(1, false).is_empty());
        assert!(f.pause().is_empty(), "no double release");
        assert!(!f.active());
        // The way back: the first present sets the mode again.
        f.resume();
        assert_eq!(
            f.present(0),
            Ok(vec![Flip {
                buffer: 0,
                modeset: true,
                damage: None
            }])
        );
    }

    #[test]
    fn a63_only_display_commits_need_the_master() {
        use Step::*;
        assert!(State.is_commit());
        assert!(
            Flip {
                buffer: 0,
                modeset: false,
                damage: None
            }
            .is_commit()
        );
        assert!(
            FlipClient {
                id: 1,
                modeset: false
            }
            .is_commit()
        );
        for step in [Free(0), Shown(0), FreeClient(1), ShownClient(1), Refused(1)] {
            assert!(!step.is_commit(), "{step:?}");
        }
    }

    #[test]
    fn a63_the_seat_pause_first_then_the_late_permission_error_changes_nothing() {
        use Step::*;

        let mut f = Flips::new(2);
        f.present(0).expect("live");
        assert_eq!(f.pause(), vec![Free(0)]);
        assert!(f.failed(0, true).is_empty());
        assert!(f.state_failed().is_empty());
        assert!(!f.active());
    }

    #[test]
    fn a63_rapid_switching_keeps_one_owner_per_frame() {
        use Step::*;

        let mut f = Flips::new(2);
        for _ in 0..5 {
            f.resume();
            // Live presents; the flip is refused with EACCES because the
            // seat is leaving again before the resume completed.
            let Ok(steps) = f.present(0) else {
                // Buffer 0 came back as Free below; Live holds it again.
                unreachable!("live holds buffer 0 at the top of each round");
            };
            assert_eq!(
                steps,
                vec![Flip {
                    buffer: 0,
                    modeset: true,
                    damage: None
                }]
            );
            assert_eq!(f.pause(), vec![Free(0)]);
            assert!(f.pause().is_empty());
        }
    }

    #[test]
    fn t19_the_cursor_rides_on_flips_or_goes_alone() {
        use Step::*;
        let mut f = Flips::new(3);
        // Nothing shown yet: the mode is set with a frame, which carries it.
        assert!(f.state_changed().is_empty());
        assert_eq!(
            f.present(0).unwrap(),
            vec![Flip {
                buffer: 0,
                modeset: true,
                damage: None,
            }]
        );
        // A change during a flip waits; the flip ending sends it.
        assert!(f.state_changed().is_empty());
        assert_eq!(f.flipped(), vec![Shown(0), State]);
        // A present during the cursor commit waits behind it.
        assert_eq!(f.present(1).unwrap(), vec![]);
        assert_eq!(f.held(1), Some(Held::Ready));
        assert_eq!(
            f.flipped(),
            vec![Flip {
                buffer: 1,
                modeset: false,
                damage: None,
            }]
        );
        // A change while a frame waits goes with that frame, not alone.
        assert!(f.state_changed().is_empty());
        assert_eq!(f.present(2).unwrap(), vec![]);
        assert_eq!(
            f.flipped(),
            vec![
                Free(0),
                Shown(1),
                Flip {
                    buffer: 2,
                    modeset: false,
                    damage: None,
                }
            ]
        );
        assert_eq!(
            f.flipped(),
            vec![Free(1), Shown(2)],
            "carried: no cursor commit"
        );
        // Idle: a change goes at once; a refused one is dropped.
        assert_eq!(f.state_changed(), vec![State]);
        assert!(f.state_changed().is_empty(), "one in flight");
        assert_eq!(f.state_failed(), vec![]);
        assert_eq!(f.state_changed(), vec![State]);
        // A pause drops it; after it the modeset carries the cursor.
        f.pause();
        f.resume();
        assert!(f.state_changed().is_empty());
        assert_eq!(
            f.present(0).unwrap(),
            vec![Flip {
                buffer: 0,
                modeset: true,
                damage: None,
            }]
        );
        assert_eq!(f.flipped(), vec![Shown(0)]);
    }

    #[test]
    fn cursor_updates_queued_around_pause_never_schedule_a_commit_until_resume() {
        use Step::*;

        let mut f = Flips::new(2);
        assert_eq!(
            f.present(0),
            Ok(vec![Flip {
                buffer: 0,
                modeset: true,
                damage: None,
            }])
        );

        // The seat may have revoked DRM before PauseSession is delivered.
        // Pause first invalidates the in-flight commit and gives ownership
        // back; cursor messages arriving before or after that transition are
        // remembered without requesting a DRM commit.
        assert_eq!(f.pause(), vec![Free(0)]);
        assert!(f.state_changed().is_empty());
        assert_eq!(f.present(1), Ok(vec![Free(1)]));
        assert!(f.flipped().is_empty());

        f.resume();
        assert!(f.state_changed().is_empty());
        assert_eq!(
            f.present(1),
            Ok(vec![Flip {
                buffer: 1,
                modeset: true,
                damage: None,
            }])
        );
    }

    #[test]
    fn t61_a_clients_buffer_flips_like_the_screens() {
        use Step::*;
        let mut f = Flips::new(2);
        assert_eq!(
            f.present(0).unwrap(),
            vec![Flip {
                buffer: 0,
                modeset: true,
                damage: None,
            }]
        );
        assert_eq!(f.flipped(), vec![Shown(0)]);
        // A client's buffer replaces the screen's; the screen's goes back
        // when it is shown.
        assert_eq!(
            f.present_client(7),
            vec![FlipClient {
                id: 7,
                modeset: false
            }]
        );
        assert!(f.uses_client(7));
        assert_eq!(f.flipped(), vec![Free(0), ShownClient(7)]);
        // The newest wins while one flips; presenting an already-held client
        // buffer is answered again and must not manufacture a duplicate release.
        assert_eq!(
            f.present_client(8),
            vec![FlipClient {
                id: 8,
                modeset: false
            }]
        );
        assert_eq!(f.flipped(), vec![FreeClient(7), ShownClient(8)]);
        assert_eq!(f.present_client(8), vec![ShownClient(8)]);
        assert_eq!(
            f.present_client(9),
            vec![FlipClient {
                id: 9,
                modeset: false
            }]
        );
        assert_eq!(f.present_client(10), vec![]);
        assert_eq!(f.present_client(9), vec![], "its vblank answers");
        assert_eq!(
            f.flipped(),
            vec![
                FreeClient(8),
                ShownClient(9),
                FlipClient {
                    id: 10,
                    modeset: false
                }
            ]
        );
        // Refused: Live is told, the shown one stays, and the screen's
        // buffer flips after.
        assert_eq!(f.present(1).unwrap(), vec![]);
        assert_eq!(
            f.failed_client(10, false),
            vec![
                Refused(10),
                Flip {
                    buffer: 1,
                    modeset: false,
                    damage: None,
                }
            ]
        );
        assert!(!f.uses_client(10));
        assert_eq!(f.flipped(), vec![FreeClient(9), Shown(1)]);
        // A pause gives everything back, the client's too.
        assert_eq!(
            f.present_client(11),
            vec![FlipClient {
                id: 11,
                modeset: false
            }]
        );
        assert_eq!(f.pause(), vec![Free(1), FreeClient(11)]);
        assert!(!f.uses_client(11));
        assert_eq!(f.present_client(12), vec![FreeClient(12)], "paused");
    }
}
