// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The Floor as a protocol-only Wayland server for Live (D89, desk spec
//! slice N1).
//!
//! It runs on a thread of its own with its own calloop loop and draws
//! nothing: it serves `wl_compositor`, `wl_subcompositor`, its own
//! `wl_shm`, `xdg_shell` toplevels with server-side decorations, a seat
//! with pointer and keyboard, one `wl_output` and `xdg_activation`, and
//! hands Live windows, pictures and requests as messages ([`FromFloor`]).
//! Live answers with messages too ([`ToFloor`]): configures, closes,
//! focus, input and "frame done". Nothing is shared between the two.
//!
//! Every value a client sends is untrusted. Buffers are checked when they
//! are made (size, stride, offset, format, a regular file behind the
//! pool) and read with `pread` when committed, never mapped, so a client
//! that shrinks its file under the server gets a read error and is
//! disconnected; nothing here panics on a client's input.
//!
//! Pictures: each mapped surface part has one whole picture, which goes back
//! and forth between the server and Live. A commit's damage is read into it
//! (only those rows, with one `pread` when they lie together) and it is lent
//! to Live as part of an immutable surface-tree frame; meanwhile the newest
//! buffer is kept unread and its damage added up. Nothing is converted (the
//! GPU reads B, G, R, A itself; XRGB is drawn opaque). Configures are paced:
//! a client is sent its newest state only once it answered the last (acked
//! and committed), or 100 ms passed. Scale: the output has Live's scale;
//! clients are told it as `wp_fractional_scale_v1`, or rounded up as the
//! output's scale, and draw with `wp_viewporter`; a picture's
//! logical size comes from its buffer scale and viewport.
//!
//! GPU buffers (D91): once Live says what its GPU imports
//! ([`ToFloor::Dmabuf`]), `linux-dmabuf-v1` is offered (version 5, with
//! feedback; clients bind 4 or 5) with those single-plane layouts and
//! Live's render node as the main device. A buffer in another layout, or
//! larger than its importing device's per-layout limit, is refused when
//! made. A commit of one waits until the client's GPU
//! finished drawing it, then goes to Live with the buffer's number and
//! the commit's, its plane only the first time (in a [`FromFloor::Frame`]).
//! Each commit holds the buffer until Live gives it back
//! ([`ToFloor::Release`]: up to that commit, for that window);
//! `wl_buffer.release` is sent once no commit holds it, and a destroyed
//! buffer is forgotten. Asked to send a window again
//! ([`ToFloor::Resend`]), the Floor does not send a buffer Live gave back
//! (its client may be drawing into it): the window waits for its next
//! commit. A buffer the budget ([`DmabufLimits`]) has no room for waits in
//! the Floor and is sent once there is; Live is told
//! ([`FromFloor::NoRoom`]).
//!
//! Waiting for the client's GPU (D92): without explicit sync, until the
//! buffer's file polls readable (implicit sync). With the first
//! [`ToFloor::Dmabuf`] the Floor also opens Live's render node (the file
//! in `/dev/dri` of that number) and, if its kernel can wait on a syncobj
//! point with an eventfd, offers `linux-drm-syncobj-v1`; otherwise
//! clients keep implicit sync. A surface using it must set an acquire
//! and a release point with every buffer, and only then, and only with a
//! DMA-BUF (protocol errors otherwise: Smithay checks most, the Floor a
//! buffer without points). Its commit waits until the acquire point is
//! signalled; a client with 64 commits waiting is disconnected at the
//! next. The release point is kept with the commit (the oldest of a
//! buffer let go past 16) and signalled by the Floor when Live gives
//! that commit back; at once when the commit's buffer is not sent to
//! Live; when the client destroys the buffer (or disconnects); and when
//! a commit not applied yet is dropped because its surface or client went.
//! Nothing of a commit that drew a protocol error is shown. Smithay 0.7 never frees the handle of a timeline it imported,
//! so the render node is opened again (Smithay moves the live timelines
//! to the new file) when a client disconnects or after 32 imports, at
//! most once a second, and the old file closes with the last release point
//! made under it.
//!
//! Input between apps (desk spec slice N3): the clipboard
//! (`wl_data_device_manager`) and the primary selection
//! (`zwp_primary_selection_device_manager_v1`) follow the keyboard: only
//! the client with the keyboard focus is offered them, and only it may
//! set them. Clipboard tools have no window, so no keyboard: they read and
//! set both through `ext_data_control_manager_v1`. Pointer constraints (`zwp_pointer_constraints_v1`) and
//! relative motion (`zwp_relative_pointer_manager_v1`): a lock or a
//! confinement is made active while its window has both the pointer and
//! the keyboard and its region holds the pointer, and ends when either
//! goes (or the client destroys it); Live is told
//! ([`FromFloor::Pointer`]) so it can hold the real pointer, and sends
//! each move's relative motion with its place ([`ToFloor::PointerMotion`]),
//! or alone ([`ToFloor::RelativeMotion`]). While a lock is active the
//! client gets no absolute motion. Fullscreen: a window's
//! `set_fullscreen` and `unset_fullscreen` go to Live
//! ([`FromFloor::Fullscreen`]), which answers with a configure (with
//! `fullscreen` set, or not when it refuses); the client is always sent
//! one, even when nothing changed. A request made before the window is
//! mapped is told just after it opens.
//!
//! Layer-shell surfaces and their layer-parented XDG popups are supported
//! behind the explicit [`ServerOptions::layer_shell`] capability flag. Mapped
//! exclusive top/overlay layers temporarily own the keyboard, while an
//! on-demand layer may
//! be selected through the typed focus command; normal focus is restored when
//! the layer unmaps. The host can explicitly pause the protocol seat during a
//! VT handoff: focus and grabs are withdrawn without disconnecting clients,
//! and content waits at Live until it draws again. Production
//! hosts leave the global disabled until pause/resume and toolkit acceptance
//! are complete. Buffer transforms,
//! the cursor position hint of a lock, and text-input/IME protocols are not
//! served by default. Cross-client
//! drag and drop is delegated to Smithay's data-device state and grab
//! handlers; the current boundary traces its lifecycle but does not yet
//! render client drag icons. XDG popup surfaces
//! are configured, tracked under their parent toplevel, and included in the
//! same returned surface frame as its content.
//! The server validates popup-grab serials and ownership, installs Smithay's
//! pointer and keyboard popup grabs before mapping, and routes popup input
//! through the active grab until dismissal.

mod dmabuf_limits;
pub(crate) mod layer_geometry;
mod picture;
mod shm;
mod state;
mod surface_frame;
mod xwayland;

use std::os::unix::net::UnixStream;
use std::sync::{Arc, mpsc};
use std::thread::JoinHandle;
use std::time::Duration;

use smithay::reexports::calloop;

use crate::DmabufLayout;

pub use dmabuf_limits::{ASSUMED_GRAPHICS_MEMORY, DmabufLimits};
pub use picture::{Area, MAX_SIDE, Picture};
pub use surface_frame::{
    InvalidSurfaceFrame, SurfaceContent, SurfaceFrame, SurfaceLayout, SurfacePart, SurfacePartId,
};
pub use xwayland::{XwaylandDown, XwaylandExit, XwaylandPolicy};

/// Maximum shared-memory picture storage across all clients of one Floor.
///
/// A picture is at most `MAX_SIDE` squared pixels and four bytes per pixel;
/// this budget keeps several large windows possible without allowing an
/// untrusted client to exhaust the compositor's address space.
pub const MAX_SHM_BYTES: usize = 1 << 30;

/// Maximum shared-memory picture storage charged to one app.
pub const MAX_SHM_BYTES_PER_APP: usize = 512 << 20;

/// Maximum time a server worker may take to publish its startup result.
///
/// Startup includes creating the calloop/display state and, when listening,
/// creating the Wayland socket. A backend that cannot complete that work must
/// return an error to its caller instead of leaving the caller blocked forever.
const STARTUP_TIMEOUT: Duration = Duration::from_secs(10);

/// A toplevel window of a client, numbered by the server from 1. A window
/// that is unmapped and mapped again keeps its number.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct WindowId(pub u64);

/// One window whose content contributed to a physical output frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PresentedWindow {
    /// The Floor window.
    pub window: WindowId,
    /// The server-issued content generation shown for this window.
    ///
    /// This is the identity captured at the client commit boundary. It is
    /// not a best-effort "latest window" marker: the session host must echo
    /// the generation that was included in the physical output submission.
    pub generation: u64,
    /// Whether the client buffer reached the scanout plane without being
    /// sampled by Live's compositor.
    pub zero_copy: bool,
}

/// Why Live ended an exact content generation without showing it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PresentationDiscardReason {
    /// A newer submission replaced the one carrying this generation.
    Replaced,
    /// The output refused or released the submission.
    OutputEnded,
    /// A screen epoch or session pause invalidated the submission.
    Reset,
    /// The frame could not be submitted or rendered.
    Dropped,
    /// The host is tearing down.
    Teardown,
}

/// A client connection, numbered by the server from 1.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ClientKey(pub u64);

/// The protocol layer of an unframed layer-shell surface.
///
/// This is deliberately independent from Smithay's protocol enum so the
/// Floor/Live boundary does not expose protocol implementation types.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum LayerSurfaceKind {
    /// A wallpaper or background surface.
    Background,
    /// A surface below regular application windows.
    Bottom,
    /// A surface above regular application windows.
    Top,
    /// A surface above all normal client surfaces.
    Overlay,
}

/// What a window says it shows (`wp_content_type_v1`): a hint, never a
/// promise. Variable refresh goes on at once for a game or a video and
/// never for a photo; a window that says nothing is judged by its frames.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ContentKind {
    /// Nothing said.
    #[default]
    None,
    /// Still pictures: shown without being resampled or flickering.
    Photo,
    /// A video: frames at a steady rate, smoothness over latency.
    Video,
    /// A game: frames as fast as it can, latency first.
    Game,
}

/// Where the menus of a window are to be looked for. The Floor passes on what
/// it knows and never looks itself: it speaks Wayland only.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MenuPlace {
    /// Where its app said (`org_kde_kwin_appmenu`), in the app's own words.
    Address {
        /// A name on the session bus (`:1.42`, `org.mozilla.firefox`).
        service: String,
        /// The path of an object there that speaks `com.canonical.dbusmenu`.
        path: String,
    },
    /// Its app said nothing: with the menus this process has registered for
    /// the desktop, if it has.
    Process(u32),
    /// An X11 window: with the menus registered for its number.
    X11 {
        /// The number.
        window: u32,
        /// The process that may register them, if it is known.
        process: Option<u32>,
    },
}

/// What the memory apps make the Floor and Live hold is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AppMemory {
    /// GPU buffers, in graphics memory.
    Graphics,
    /// The pictures of shared-memory buffers, in system memory.
    Shared,
}

/// What the server tells Live.
#[derive(Debug)]
pub enum FromFloor {
    /// A toplevel showed its first picture (it is mapped). `size` is its
    /// window geometry in logical pixels, without any frame; `min` and
    /// `max` are its size limits (0 means none).
    Opened {
        /// The window.
        window: WindowId,
        /// Its client.
        client: ClientKey,
        /// Its title (may be empty).
        title: String,
        /// Its application id (may be empty).
        app_id: String,
        /// Its size.
        size: (u32, u32),
        /// Smallest size it accepts.
        min: (u32, u32),
        /// Largest size it accepts.
        max: (u32, u32),
        /// The first shown window of an app that shares its client with
        /// others (an X11 app: XWayland is one client for all of them).
        /// The desktop takes it as that app's launch, as it takes a
        /// client's first window; always false for a Wayland client's.
        new_app: bool,
    },
    /// There is no room for a window's new buffer, in the budget for GPU
    /// buffers ([`DmabufLimits`]) or for shared-memory pictures
    /// ([`MAX_SHM_BYTES`]): the window keeps the picture it had, or is not
    /// open yet if it had none, until there is. Said once while an app goes
    /// on being refused, whatever it commits, with the first window refused.
    NoRoom {
        /// Which memory is full.
        memory: AppMemory,
        /// The window (Live may not know it yet).
        window: WindowId,
        /// Its title (may be empty).
        title: String,
        /// Its application id, or an X11 window's class (may be empty).
        app_id: String,
        /// The app's own share is full, so only its own windows make room;
        /// otherwise all apps' together is.
        of_app: bool,
    },
    /// A mapped window has a new title.
    Retitled {
        /// The window.
        window: WindowId,
        /// The title.
        title: String,
    },
    /// A mapped window has a new application id.
    AppId {
        /// The window.
        window: WindowId,
        /// The id.
        app_id: String,
    },
    /// What a mapped window says it shows (`wp_content_type_v1`), when
    /// that changes; a window that says nothing is [`ContentKind::None`]
    /// and is not announced. Live's variable refresh follows it.
    Content {
        /// The window.
        window: WindowId,
        /// What it shows.
        kind: ContentKind,
    },
    /// Where the menus of an open window are to be looked for: told as it
    /// opens, if anything is known, and when that changes.
    Menu {
        /// The window.
        window: WindowId,
        /// The place, or nowhere any more.
        menu: Option<MenuPlace>,
    },
    /// A window's content: a complete surface-tree snapshot. A window that
    /// is one surface sends a root-only frame; this is the only content
    /// message. Shared-memory pictures are lent until Live gives them back
    /// ([`ToFloor::SurfaceFrameDone`]); GPU
    /// buffers are held until [`ToFloor::Release`] or the frame's return.
    Frame {
        /// The toplevel window.
        window: WindowId,
        /// The immutable tree snapshot.
        frame: SurfaceFrame,
    },
    /// The client destroyed GPU buffer `id`: no other commit will name
    /// it. What Live made of it may go once nothing shows it.
    Forget(u64),
    /// A window asks for the person's attention (`xdg_activation`).
    Attention(WindowId),
    /// A window asks to fill the output without a frame
    /// (`xdg_toplevel.set_fullscreen`), or to stop (`unset_fullscreen`).
    /// Live answers with a [`ToFloor::Configure`], with `fullscreen` set
    /// or not, whether it agrees or not.
    Fullscreen {
        /// The window.
        window: WindowId,
        /// Whether it wants to be fullscreen.
        fullscreen: bool,
    },
    /// A window asks to be put away (`xdg_toplevel.set_minimized`, an X11
    /// window's change to iconic), or an X11 one to be shown again. Live does
    /// it or not, and says how it is with [`ToFloor::Minimized`].
    Minimized {
        /// The window.
        window: WindowId,
        /// Whether it is to be put away.
        minimized: bool,
    },
    /// A pointer constraint of a window became active (the window has the
    /// pointer and the keyboard), or the active one ended. While one is
    /// active Live holds the real pointer for it and sends relative
    /// motion ([`ToFloor::RelativeMotion`]).
    Pointer {
        /// The window whose constraint it is.
        window: WindowId,
        /// What holds the pointer now.
        constraint: Constraint,
    },
    /// An X11 window asks for another size (logical pixels, without a
    /// frame): Live may grant it with a [`ToFloor::Configure`]. It was
    /// already told it keeps the size it has (ICCCM), so a refusal needs
    /// no answer.
    AskSize {
        /// The window.
        window: WindowId,
        /// The size it would like.
        size: (u32, u32),
    },
    /// An X11 override-redirect window (a menu, a tooltip, a dropdown, a
    /// drag image) to show without a frame, above every window, at
    /// (`x`, `y`) of the output (logical pixels, X11's root coordinates).
    /// Told when its first picture is sent and whenever it moves or
    /// changes size; its pictures come as a window's do, and it goes with
    /// [`FromFloor::Closed`]. Live does not give it the keyboard; the
    /// pointer over it goes to it ([`ToFloor::PointerMotion`]).
    Overlay {
        /// The window.
        window: WindowId,
        /// Its client (XWayland).
        client: ClientKey,
        /// Its left edge on the output.
        x: i32,
        /// Its top edge on the output.
        y: i32,
        /// Its size.
        size: (u32, u32),
    },
    /// A menu, tooltip or dropdown of a Wayland client (`xdg_popup`) to show
    /// without a frame above every window, whole, also past the edge of the
    /// window it belongs to; it is kept on the output as its client allows.
    /// Told when its first picture is sent and whenever its place or size
    /// changes; its pictures come as a window's do, and it goes with
    /// [`FromFloor::Closed`]. The pointer over it goes to it
    /// ([`ToFloor::PointerMotion`]); the Floor gives it the keyboard.
    Popup {
        /// The popup.
        window: WindowId,
        /// Its client.
        client: ClientKey,
        /// The window or layer surface it belongs to, however many menus
        /// lead to it.
        over: WindowId,
        /// Its left edge in the visible rectangle of `over`.
        x: i32,
        /// Its top edge there.
        y: i32,
        /// Its size, logical pixels.
        size: (u32, u32),
    },
    /// A mapped `zwlr_layer_surface_v1`, placed by Floor's output
    /// arrangement and rendered by Live without a desktop frame. The
    /// surface's content uses the same generation and release ledger as a
    /// toplevel; this message carries only its role-neutral placement.
    Layer {
        /// The surface's stable Floor identity.
        window: WindowId,
        /// Its Wayland client.
        client: ClientKey,
        /// Its compositor layer.
        layer: LayerSurfaceKind,
        /// Its left edge on the output.
        x: i32,
        /// Its top edge on the output.
        y: i32,
        /// Its configured logical size.
        size: (u32, u32),
    },
    /// A mapped input-method popup, placed at the focused text-input
    /// surface's committed caret rectangle. It is a detached, topmost
    /// surface: Live renders it without creating a desktop window and never
    /// gives it keyboard or pointer focus.
    InputMethodPopup {
        /// The popup surface's stable Floor identity.
        window: WindowId,
        /// Its input-method client.
        client: ClientKey,
        /// Its left edge on the output.
        x: i32,
        /// Its top edge on the output.
        y: i32,
        /// Its configured logical size.
        size: (u32, u32),
    },
    /// A client-owned drag icon, placed at the pointer with the committed
    /// `wl_surface.offset` applied as the protocol-defined displacement.
    /// The icon is visual-only: it never receives focus or pointer input.
    DndIcon {
        /// The icon surface's stable Floor identity.
        window: WindowId,
        /// The client that created the drag icon.
        client: ClientKey,
        /// Its left edge on the output.
        x: i32,
        /// Its top edge on the output.
        y: i32,
        /// Its logical size.
        size: (u32, u32),
    },
    /// XWayland is ready ([`ToFloor::StartXwayland`]) on this display
    /// number (`DISPLAY=:N` for the programs Live starts), or there is
    /// none now: why, and whether a new one comes. Sent again at every
    /// change: a server that dies is started again (A78), on the same
    /// number when its files are gone, else on the next free one. Without
    /// it Live goes on without X11.
    Xwayland(Result<u32, XwaylandDown>),
    /// A window is gone: its client destroyed or unmapped it.
    Closed(WindowId),
    /// A client disconnected (or was disconnected); its windows were
    /// closed before.
    Disconnected(ClientKey),
    /// The server stopped and will send nothing more.
    Stopped(String),
    /// What the server holds, answering [`ToFloor::Inspect`] (the Debug
    /// mode): bounded by `livspeil_inspect`'s limits, client text escaped.
    Inspection(livspeil_inspect::Inspection),
}

/// A GPU buffer committed by a window.
#[derive(Debug)]
pub struct GpuBuffer {
    /// The buffer's number, the same each time it is committed while it
    /// lives.
    pub id: u64,
    /// The number of this commit of the buffer, from 1, larger with each
    /// commit of it (by any window). Sent again (after
    /// [`ToFloor::Resend`]) with the number of the commit it shows.
    pub commit: u64,
    /// Its DMA-BUF planes, the first time `id` is sent.
    ///
    /// RGB images contain one plane; a format such as NV12 carries the
    /// complete image descriptor here so Live can choose the matching import
    /// path without guessing from a single file descriptor.
    pub planes: Option<Vec<DmabufPlane>>,
    /// Its size in pixels.
    pub size: (u32, u32),
    /// The part that is the window (its geometry), in pixels.
    pub crop: Area,
    /// The window's size in logical pixels.
    pub logical: (u32, u32),
    /// Its alpha means nothing (an X format).
    pub opaque: bool,
}

/// The one plane of a DMA-BUF.
#[derive(Debug)]
pub struct DmabufPlane {
    /// A file of the plane's memory (the server's own copy).
    pub fd: std::os::fd::OwnedFd,
    /// DRM format (`fourcc`).
    pub format: u32,
    /// DRM format modifier.
    pub modifier: u64,
    /// Where the plane starts in the file.
    pub offset: u32,
    /// Bytes from one row to the next.
    pub stride: u32,
}

/// What a window's pointer constraint does to the pointer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Constraint {
    /// Locked in place (`zwp_locked_pointer_v1`): the client gets only
    /// relative motion, as for mouse look in a game.
    Locked,
    /// Kept inside the window (`zwp_confined_pointer_v1`): the client
    /// gets absolute and relative motion.
    Confined,
    /// Free again: the constraint ended.
    Released,
}

/// Which edges of a window touch a neighbour or the area's edge.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Edges {
    /// Left edge.
    pub left: bool,
    /// Right edge.
    pub right: bool,
    /// Top edge.
    pub top: bool,
    /// Bottom edge.
    pub bottom: bool,
}

impl Edges {
    /// All four.
    pub const ALL: Edges = Edges {
        left: true,
        right: true,
        top: true,
        bottom: true,
    };
}

/// Modifiers held with a key.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Mods {
    /// Shift.
    pub shift: bool,
    /// Control.
    pub ctrl: bool,
    /// Alt.
    pub alt: bool,
    /// Super (logo).
    pub logo: bool,
}

/// A move of the mouse by (`dx`, `dy`) logical pixels, as the device
/// reported it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RelativeMove {
    /// Across.
    pub dx: f64,
    /// Down.
    pub dy: f64,
    /// Before pointer acceleration, across and down, when known (else the
    /// same as `dx`, `dy`).
    pub unaccelerated: Option<(f64, f64)>,
}

/// What Live tells the server.
#[derive(Debug)]
pub enum ToFloor {
    /// Give a window this size (logical pixels, its content without
    /// Live's frame) and these states.
    Configure {
        /// The window.
        window: WindowId,
        /// Width and height.
        size: (u32, u32),
        /// It has the keyboard focus.
        activated: bool,
        /// It fills the workspace (`maximized`).
        maximized: bool,
        /// Edges that touch a neighbour (`tiled_*`).
        tiled: Edges,
        /// It is being resized by hand (`resizing`): more sizes follow
        /// quickly, until one without it.
        resizing: bool,
        /// It fills the output without a frame (`fullscreen`).
        fullscreen: bool,
    },
    /// Whether a window is put away. An X11 window is told
    /// (`_NET_WM_STATE_HIDDEN`): it may have asked for it and waits.
    Minimized {
        /// The window.
        window: WindowId,
        /// Whether it is.
        minimized: bool,
    },
    /// Ask a window's client to close it (`xdg_toplevel.close`).
    Close(WindowId),
    /// Give the keyboard to a window, or take it from one: a window that
    /// is not focused loses the keyboard only if it has it, so the order
    /// of two windows' messages does not matter.
    KeyboardFocus {
        /// The window.
        window: WindowId,
        /// Whether it has the focus now.
        focused: bool,
    },
    /// The pointer is at (`x`, `y`) in the window's content (logical
    /// pixels from its top-left corner; outside it during a press).
    PointerMotion {
        /// The window.
        window: WindowId,
        /// Across.
        x: f64,
        /// Down.
        y: f64,
        /// The move of the mouse that brought it there, if one did: the
        /// client hears both as one pointer frame.
        relative: Option<RelativeMove>,
    },
    /// The pointer's absolute logical position in the output. This is used
    /// for visual-only protocol surfaces such as client drag icons; it does
    /// not itself change pointer focus or deliver a client motion event.
    PointerPosition {
        /// Across the logical output.
        x: f64,
        /// Down the logical output.
        y: f64,
    },
    /// The pointer left every window. An active pointer constraint ends; a
    /// menu stays open (a press outside it closes it).
    PointerLeave,
    /// Every menu closes: the pointer pressed where no client window is
    /// (Live's own UI, the empty desktop), or Live took a key of its own.
    CloseMenus,
    /// The mouse moved and no window was told a place for it (the pointer
    /// is locked, or nested Live's host reports raw motion by itself):
    /// sent to the client with the pointer as relative motion alone. A move
    /// that also places the pointer goes with [`ToFloor::PointerMotion`].
    RelativeMotion(RelativeMove),
    /// A pointer button (evdev code, `0x110` is the left one).
    PointerButton {
        /// The button.
        button: u32,
        /// Pressed or released.
        pressed: bool,
    },
    /// Scrolling in logical pixels (positive is right and down), with
    /// wheel steps in 120ths when it came from a wheel.
    PointerAxis {
        /// Across.
        x: f64,
        /// Down.
        y: f64,
        /// Wheel steps across and down, in 120ths of a step.
        steps: Option<(i32, i32)>,
    },
    /// The modifiers held now. Live sends them before pointer input,
    /// so a click or a scroll is read with the modifiers held (one may
    /// have gone down while Live's window was not focused); the focused
    /// client is told only when they changed.
    Modifiers(Mods),
    /// A key (evdev code) pressed or released, with the modifiers held.
    /// A release of a key the focused client was not told about is
    /// dropped.
    Key {
        /// The evdev code.
        code: u32,
        /// Pressed or released.
        pressed: bool,
        /// The modifiers.
        mods: Mods,
    },
    /// Report what the server holds: answered with
    /// [`FromFloor::Inspection`] at once.
    Inspect,
    /// Live showed a complete surface-tree frame. Its owned content is
    /// returned by part identity; `Keep` parts carry no ownership.
    SurfaceFrameDone {
        /// The window.
        window: WindowId,
        /// The frame and its returned content.
        frame: SurfaceFrame,
    },
    /// A refresh of the output: once per frame Live put on the screen (at
    /// its vblank) or drew and kept (at once). It lists every window
    /// visible in that frame with the generation it shows; the Floor
    /// answers each one's frame callbacks, signals its FIFO barriers and
    /// completes the `wp_presentation` feedback of the generation shown
    /// (with the driver's monotonic timestamp, when there is one). Windows
    /// no refresh lists have their callbacks answered once a second. This
    /// is the only message that answers frame callbacks;
    /// [`ToFloor::SurfaceFrameDone`] only gives content back.
    Presented {
        /// Every window visible in the frame.
        windows: Vec<PresentedWindow>,
        /// Monotonic vblank time, when the backend supplied one.
        time: Option<Duration>,
        /// The driver's vblank sequence.
        sequence: u64,
        /// Refresh rate in millihertz, or zero when unknown.
        refresh_mhz: u32,
    },
    /// A refresh of the output that showed nothing new (Live drew and
    /// kept the screen, no flip to wait for): the Floor answers these
    /// windows' frame callbacks and signals their FIFO barriers and does
    /// nothing else. It never completes or discards `wp_presentation`
    /// feedback, so the feedback of a frame still in flight is untouched.
    Refreshed {
        /// Every window visible in the refresh.
        windows: Vec<WindowId>,
    },
    /// Live terminated one exact content generation without showing it.
    /// This only discards that queued callback batch; it cannot complete a
    /// later generation or answer frame callbacks.
    PresentationDiscarded {
        /// The exact Floor window and content generation.
        content: PresentedWindow,
        /// The terminal cause, bounded to a protocol reason.
        reason: PresentationDiscardReason,
    },
    /// Live lost pictures of the window (its textures were made again, or it
    /// was to keep one that it does not have): send them again whole, or its
    /// GPU buffer again with its plane. What cannot be sent again is not
    /// shown until its client draws it.
    Resend {
        /// The window.
        window: WindowId,
        /// The parts of it that Live has.
        has: Vec<SurfacePartId>,
    },
    /// What Live's GPU imports: `linux-dmabuf-v1` is offered with these
    /// layouts (DRM format and modifier) and this render node (`dev_t`)
    /// as the device clients should draw on. Sent again (after Live's
    /// device was made again), every GPU buffer's plane is sent again.
    /// Without it clients have only `wl_shm`.
    Dmabuf {
        /// The render node.
        render_node: u64,
        /// The layouts and the importing device's maximum dimensions.
        layouts: Vec<DmabufLayout>,
        /// The memory clients' buffers live in, in bytes, when the GPU
        /// says: the DMA-BUF budget follows it ([`DmabufLimits`]).
        memory: Option<u64>,
    },
    /// Live is done with commit `upto` of GPU buffer `id`, and with
    /// every earlier commit of it to the same window (nothing shows them
    /// and the GPU work that read them finished). Their release points
    /// (explicit sync) are signalled; once no commit of the buffer is
    /// held, `wl_buffer.release` is sent and the client may draw into it
    /// again.
    Release {
        /// The buffer.
        id: u64,
        /// The last commit of it Live is done with.
        upto: u64,
    },
    /// The output: its size in logical pixels and its scale (pixels per
    /// logical pixel, Live's). Clients are told the scale to draw at.
    Output {
        /// Width.
        width: i32,
        /// Height.
        height: i32,
        /// Scale.
        scale: f64,
    },
    /// The physical session is paused (for example during a VT handoff).
    /// Protocol clients stay connected, but the seat is withdrawn until
    /// [`Self::Resume`]. Content still comes: Live holds the latest frame
    /// of each window and draws it when the session resumes.
    Pause,
    /// The physical session resumed: the seat is given back.
    Resume,
    /// Where a window's content starts on the output (its top-left
    /// corner, logical pixels). An X11 window is moved there (X11 apps
    /// place their menus from it); a Wayland window does not need it.
    /// Live sends it before the [`ToFloor::Configure`] it goes with.
    Position {
        /// The window.
        window: WindowId,
        /// Across.
        x: i32,
        /// Down.
        y: i32,
    },
    /// Start XWayland, once (later ones are ignored): X11 programs then
    /// open windows as Wayland ones do, and the Floor keeps it running as
    /// [`ServerOptions::xwayland_policy`] says. Live is told its display
    /// number, or why there is none ([`FromFloor::Xwayland`]). Send it
    /// after [`ToFloor::Dmabuf`], so XWayland draws on the GPU.
    StartXwayland,
    /// Serve a client connected over `stream` (tests, or a launcher that
    /// made the socket pair itself).
    AddClient(UnixStream),
    /// Stop.
    Shutdown,
}

/// How to start the server.
#[derive(Clone, Copy, Debug)]
pub struct ServerOptions {
    /// The output's size in logical pixels.
    pub output: (i32, i32),
    /// Its scale: pixels per logical pixel.
    pub scale: f64,
    /// Listen on a socket in `XDG_RUNTIME_DIR` (`wayland-N`). Without it
    /// clients come only through [`ToFloor::AddClient`].
    pub listen: bool,
    /// Start a private XWayland server when Live requests it.
    pub xwayland: bool,
    /// When a dead XWayland is started again, and when it is given up.
    pub xwayland_policy: XwaylandPolicy,
    /// Enable the experimental `wp_presentation` path and accept physical
    /// vblank reports from the session host. Production hosts currently keep
    /// this disabled until retained-content and pause/resume paths carry
    /// exact output identity.
    pub presentation: bool,
    /// Advertise the experimental layer-shell path, including layer-parented
    /// XDG popups. Basic focus handling is implemented: exclusive top/overlay
    /// layers own the seat, and on-demand layers can be selected by Live.
    /// The session host withdraws the protocol seat during VT pause and
    /// draws the content that waited after resume. Production hosts keep this
    /// disabled until toolkit acceptance is complete.
    pub layer_shell: bool,
    /// Advertise the paired `zwp_text_input_v3` and
    /// `zwp_input_method_v2` globals. This remains opt-in until physical and
    /// real-IME acceptance is complete; default hosts leave it disabled.
    pub text_input: bool,
    /// How often windows that no refresh showed (hidden, or under a host
    /// that drew nothing) have their frame callbacks answered
    /// ([`UNREFRESHED_ANSWER`] by default). Tests make it long to see the
    /// refresh rule alone.
    pub unrefreshed_answer: Duration,
}

/// Hidden windows have their frame callbacks answered at most once a
/// second, as compositors throttle hidden surfaces.
pub const UNREFRESHED_ANSWER: Duration = Duration::from_secs(1);

impl Default for ServerOptions {
    fn default() -> Self {
        ServerOptions {
            output: (1280, 800),
            scale: 1.0,
            listen: true,
            xwayland: true,
            xwayland_policy: XwaylandPolicy::default(),
            presentation: false,
            layer_shell: false,
            text_input: false,
            unrefreshed_answer: UNREFRESHED_ANSWER,
        }
    }
}

/// Why the server did not start.
#[derive(Debug)]
pub struct ServerError(pub String);

/// Keep backend failures useful in logs and cross-thread messages without
/// letting a malformed or unexpectedly verbose driver error allocate an
/// unbounded diagnostic. This is a message boundary, not a replacement for
/// preserving structured error categories at the source.
const MAX_SERVER_DIAGNOSTIC_BYTES: usize = 512;

pub(crate) fn bounded_server_diagnostic(mut detail: String) -> String {
    if detail.len() <= MAX_SERVER_DIAGNOSTIC_BYTES {
        return detail;
    }
    let mut end = MAX_SERVER_DIAGNOSTIC_BYTES.saturating_sub('…'.len_utf8());
    while !detail.is_char_boundary(end) {
        end = end.saturating_sub(1);
    }
    detail.truncate(end);
    detail.push('…');
    detail
}

impl ServerError {
    pub(crate) fn new(detail: impl Into<String>) -> Self {
        Self(bounded_server_diagnostic(detail.into()))
    }
}

#[cfg(test)]
mod diagnostics_tests {
    use super::{MAX_SERVER_DIAGNOSTIC_BYTES, ServerError, bounded_server_diagnostic};

    #[test]
    fn server_diagnostics_are_bounded_at_utf8_boundaries() {
        let error = ServerError::new("界".repeat(MAX_SERVER_DIAGNOSTIC_BYTES));

        assert!(error.0.len() <= MAX_SERVER_DIAGNOSTIC_BYTES);
        assert!(error.0.ends_with('…'));
        assert!(error.0.is_char_boundary(error.0.len()));
    }

    #[test]
    fn short_server_diagnostics_are_preserved() {
        let detail = "DRM device unavailable";

        assert_eq!(bounded_server_diagnostic(detail.to_owned()), detail);
    }
}

impl std::fmt::Display for ServerError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ServerError {}

/// Sends messages to the server. Cheap to clone, usable from any thread;
/// a message to a server that stopped is dropped.
#[derive(Clone, Debug)]
pub struct FloorSender(calloop::channel::Sender<ToFloor>);

impl FloorSender {
    /// A sender with no server behind it, for tests of code that only
    /// reports to the Floor. Messages queue in the returned receiver, which
    /// must stay alive for sends to succeed.
    #[cfg(any(test, feature = "testing"))]
    #[must_use]
    pub fn detached() -> (Self, calloop::channel::Channel<ToFloor>) {
        let (sender, receiver) = calloop::channel::channel();
        (Self(sender), receiver)
    }

    /// Send `message`.
    pub fn send(&self, message: ToFloor) {
        let _ = self.0.send(message);
    }

    /// Send a message and preserve channel failure for session error handling.
    pub fn try_send(&self, message: ToFloor) -> Result<(), String> {
        self.0.send(message).map_err(|error| error.to_string())
    }
}

/// Where the server's messages go: a channel, and a call that wakes the
/// receiver.
#[derive(Clone)]
pub(crate) struct Outbox {
    tx: mpsc::Sender<FromFloor>,
    wake: Arc<dyn Fn() + Send + Sync>,
}

impl Outbox {
    pub(crate) fn send(&self, message: FromFloor) {
        if self.tx.send(message).is_ok() {
            (self.wake)();
        }
    }
}

impl std::fmt::Debug for Outbox {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Outbox")
    }
}

/// The running server. Dropping it stops the server and waits for its
/// thread.
#[derive(Debug)]
pub struct Server {
    sender: FloorSender,
    socket: Option<String>,
    thread: Option<JoinHandle<()>>,
}

impl Server {
    /// Start the server on a thread of its own. Its messages arrive on the
    /// returned receiver; `wake` is called after each one is sent, from
    /// the server's thread.
    ///
    /// # Errors
    /// When the thread, the event loop or the socket cannot be made.
    pub fn start(
        options: ServerOptions,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> Result<(Server, mpsc::Receiver<FromFloor>), ServerError> {
        let (tx, rx) = mpsc::channel();
        let outbox = Outbox {
            tx,
            wake: Arc::new(wake),
        };
        let (sender, channel) = calloop::channel::channel::<ToFloor>();
        let (ready_tx, ready_rx) = mpsc::sync_channel(1);
        let thread = std::thread::Builder::new()
            .name("livspeil-floor".to_owned())
            .spawn(move || state::run(options, outbox, channel, &ready_tx))
            .map_err(|e| ServerError::new(format!("server thread: {e}")))?;
        let socket = match ready_rx.recv_timeout(STARTUP_TIMEOUT) {
            Ok(Ok(socket)) => socket,
            Ok(Err(e)) => {
                let _ = thread.join();
                return Err(e);
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                let _ = sender.send(ToFloor::Shutdown);
                return Err(ServerError::new(format!(
                    "the server did not start within {STARTUP_TIMEOUT:?}"
                )));
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                let _ = thread.join();
                return Err(ServerError::new("the server stopped while starting"));
            }
        };
        Ok((
            Server {
                sender: FloorSender(sender),
                socket,
                thread: Some(thread),
            },
            rx,
        ))
    }

    /// The socket's name for `WAYLAND_DISPLAY` (`wayland-N`), when it
    /// listens.
    #[must_use]
    pub fn socket_name(&self) -> Option<&str> {
        self.socket.as_deref()
    }

    /// A sender for messages to the server.
    #[must_use]
    pub fn sender(&self) -> FloorSender {
        self.sender.clone()
    }

    /// Send `message`.
    pub fn send(&self, message: ToFloor) {
        self.sender.send(message);
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.sender.send(ToFloor::Shutdown);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}
