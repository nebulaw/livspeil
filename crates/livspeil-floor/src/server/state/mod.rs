// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The server's state, its protocol handlers and its loop.

mod budget;
mod clients;
mod compositor;
mod content;
mod content_kind;
mod frames;
mod gpu;
mod handlers;
mod input;
mod inspect;
mod live;
#[cfg(test)]
mod output_tests;
mod pictures;
#[cfg(test)]
mod pointer_tests;
mod pool_files;
mod popups;
#[cfg(test)]
mod removal_tests;
mod room;
mod shell;
mod x11;
#[cfg(test)]
mod x11_budget_tests;
#[cfg(test)]
mod xwayland_tests;

use budget::{Budget, Charge, NoRoom, Payer};
use content::*;
use frames::*;
use gpu::*;
use pictures::{Lendings, StoredPicture};
use pool_files::PoolFiles;
pub(crate) use pool_files::{PoolFile, PoolsFull};
use popups::*;
use room::{Episodes, Waiting, WaitingCount};

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap, HashSet, hash_map::Entry};
use std::fs::{File, OpenOptions};
use std::os::fd::OwnedFd;
use std::os::unix::fs::{FileTypeExt, MetadataExt};
use std::os::unix::net::UnixStream;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;
use std::sync::mpsc::SyncSender;
use std::time::{Duration, Instant};

use smithay::{
    backend::allocator::{Buffer as _, Format as DrmFormat, Fourcc, Modifier, dmabuf::Dmabuf},
    backend::drm::DrmDeviceFd,
    backend::input::{Axis, AxisSource, ButtonState, KeyState},
    delegate_compositor, delegate_content_type, delegate_data_device, delegate_dmabuf,
    delegate_fifo, delegate_fractional_scale, delegate_input_method_manager, delegate_layer_shell,
    delegate_output, delegate_pointer_constraints, delegate_presentation,
    delegate_primary_selection, delegate_relative_pointer, delegate_seat,
    delegate_text_input_manager, delegate_viewporter, delegate_xdg_activation,
    delegate_xdg_decoration, delegate_xdg_shell, delegate_xwayland_shell,
    desktop::{
        PopupGrab, PopupKeyboardGrab, PopupKind, PopupManager, PopupPointerGrab,
        PopupUngrabStrategy,
    },
    input::{
        Seat, SeatHandler, SeatState,
        keyboard::{KeyboardTarget, Keycode, XkbConfig},
        pointer::{
            AxisFrame, ButtonEvent, CursorImageStatus, Focus as PointerGrabFocus, MotionEvent,
            PointerHandle, RelativeMotionEvent,
        },
    },
    output::{Mode as OutputMode, Output, PhysicalProperties, Scale, Subpixel},
    reexports::{
        calloop::{
            EventLoop, Interest, LoopHandle, LoopSignal, Mode as PollMode, PostAction,
            RegistrationToken,
            channel::{Channel, Event as ChannelEvent},
            generic::Generic,
            timer::{TimeoutAction, Timer},
        },
        wayland_protocols::{
            wp::linux_drm_syncobj::v1::server::{
                wp_linux_drm_syncobj_manager_v1::{self, WpLinuxDrmSyncobjManagerV1},
                wp_linux_drm_syncobj_surface_v1::{
                    Error as SyncobjError, WpLinuxDrmSyncobjSurfaceV1,
                },
                wp_linux_drm_syncobj_timeline_v1::WpLinuxDrmSyncobjTimelineV1,
            },
            xdg::{
                decoration::zv1::server::zxdg_toplevel_decoration_v1::Mode as DecorationMode,
                shell::server::{xdg_positioner, xdg_toplevel::State as ToplevelState},
            },
        },
        wayland_server::{
            Client, DataInit, Dispatch, Display, DisplayHandle, Resource,
            backend::{ClientData, ClientId, DisconnectReason, ObjectId, protocol::ProtocolError},
            protocol::{
                wl_buffer::WlBuffer,
                wl_callback::WlCallback,
                wl_data_source::WlDataSource,
                wl_output::{self, WlOutput},
                wl_seat::WlSeat,
                wl_surface::{self, WlSurface},
            },
        },
    },
    utils::{DeviceFd, IsAlive, Logical, Rectangle, Serial, SerialCounter, Transform},
    wayland::{
        buffer::BufferHandler,
        compositor::{
            BufferAssignment, CompositorClientState, CompositorHandler, CompositorState, Damage,
            SubsurfaceCachedState, SurfaceAttributes, SurfaceData, TraversalAction, add_blocker,
            add_destruction_hook, add_pre_commit_hook, get_children, get_parent,
            is_sync_subsurface, send_surface_state, with_states, with_surface_tree_upward,
        },
        content_type::ContentTypeState,
        dmabuf::{
            DmabufFeedbackBuilder, DmabufGlobal, DmabufHandler, DmabufState, ImportNotifier,
            get_dmabuf,
        },
        drm_syncobj::{
            DrmSyncPoint, DrmSyncobjCachedState, DrmSyncobjGlobalData, DrmSyncobjHandler,
            DrmSyncobjState, DrmSyncobjSurfaceData, DrmSyncobjTimelineData,
            supports_syncobj_eventfd,
        },
        fifo::{FifoBarrierCachedState, FifoManagerState},
        fractional_scale::{
            FractionalScaleHandler, FractionalScaleManagerState, with_fractional_scale,
        },
        input_method::{
            InputMethodHandler, InputMethodManagerState, PopupSurface as InputMethodPopupSurface,
        },
        output::{OutputHandler, OutputManagerState},
        pointer_constraints::{
            PointerConstraint, PointerConstraintsHandler, PointerConstraintsState,
            with_pointer_constraint,
        },
        presentation::{
            PresentationFeedbackCachedState, PresentationFeedbackCallback, PresentationState,
            Refresh,
        },
        relative_pointer::RelativePointerManagerState,
        seat::WaylandFocus,
        selection::{
            SelectionHandler,
            data_device::{
                ClientDndGrabHandler, DataDeviceHandler, DataDeviceState, ServerDndGrabHandler,
                set_data_device_focus,
            },
            ext_data_control::{DataControlHandler, DataControlState},
            primary_selection::{
                PrimarySelectionHandler, PrimarySelectionState, set_primary_focus,
            },
        },
        shell::wlr_layer::{
            KeyboardInteractivity, Layer as WlrLayer, LayerSurface as WlrLayerSurface,
            LayerSurfaceCachedState, LayerSurfaceData, WlrLayerShellHandler, WlrLayerShellState,
        },
        shell::xdg::{
            Configure, PopupSurface, PositionerState, SurfaceCachedState, ToplevelSurface,
            XdgPopupSurfaceData, XdgShellHandler, XdgShellState, XdgToplevelSurfaceData,
            decoration::{XdgDecorationHandler, XdgDecorationState},
        },
        text_input::TextInputManagerState,
        viewporter::{ViewportCachedState, ViewporterState},
        xdg_activation::{
            XdgActivationHandler, XdgActivationState, XdgActivationToken, XdgActivationTokenData,
        },
        xwayland_shell::XWaylandShellState,
    },
    xwayland::X11Surface,
};

use crate::{DmabufLayout, listener::Listener};

use x11::{Focus, Keeper, Unpaired, opened_x11};

use super::layer_geometry::LayerArrangement;
use super::picture::{Area, Crop, Picture, crop_of};
use super::shm::{self, ReadError};
use super::{
    ClientKey, Constraint, ContentKind, DmabufLimits, DmabufPlane, Edges, FromFloor, GpuBuffer,
    LayerSurfaceKind, MAX_SHM_BYTES, MAX_SHM_BYTES_PER_CLIENT, Mods, Outbox,
    PresentationDiscardReason, PresentedWindow, RelativeMove, ServerError, ServerOptions,
    SurfaceContent, SurfaceFrame, SurfaceLayout, SurfacePart, SurfacePartId, ToFloor, WindowId,
};

/// Frame callbacks a surface may keep waiting; older ones are answered at
/// once, so a client that asks every commit cannot grow the list forever.
const MAX_CALLBACKS: usize = 16;

/// Maximum callbacks retained for one complete surface snapshot. Remaining
/// callbacks stay on their surface for the next snapshot, keeping deferred
/// callback ownership bounded even for a wide tree.
const MAX_SURFACE_FRAME_CALLBACKS: usize = 256;

fn drain_up_to<T>(items: &mut Vec<T>, limit: usize) -> std::vec::Drain<'_, T> {
    let count = limit.min(items.len());
    items.drain(..count)
}

/// Keep physical-presentation feedback bounded if a client queues feedback
/// faster than the output can display its frames.
const MAX_PRESENTATION_BATCHES: usize = 64;

/// How long a window's newer state waits for its client to answer the
/// last configure (ack it and commit) before it is sent anyway.
const ANSWER_WAIT: Duration = Duration::from_millis(100);

/// Maximum number of commits of one GPU buffer admitted to Live at once.
/// New commits wait in the Floor ledger when this limit is reached; an older
/// commit is never released merely to make room for a newer one.
const MAX_HELD: usize = 16;

/// Maximum number of subsurfaces and popups included in one scene snapshot.
/// The protocol state remains owned by Smithay; this bounds work and detached
/// snapshot memory when an untrusted client creates an unusually wide tree.
const MAX_SURFACE_TREE_NODES: usize = 4096;

/// Smithay's ordered tree helper is recursive. Keep its call depth well below
/// the thread stack limit; unusually deep client trees fail closed before the
/// helper is entered, while ordinary wide trees still use Smithay's stacking
/// sentinel semantics.
const MAX_SURFACE_TREE_DEPTH: usize = 256;

/// Keep client-controlled MIME diagnostics useful without allowing a client
/// to turn one DnD request into an unbounded allocation or log record.
const MAX_DND_MIME_BYTES: usize = 128;

fn bounded_dnd_mime(mime: &str) -> String {
    if mime.len() <= MAX_DND_MIME_BYTES {
        return mime.to_owned();
    }
    let mut end = MAX_DND_MIME_BYTES.saturating_sub('…'.len_utf8());
    while !mime.is_char_boundary(end) {
        end = end.saturating_sub(1);
    }
    format!("{}…", &mime[..end])
}

/// Commits of one client waiting on an acquire point. Each costs an
/// eventfd and a source in the loop, so a client that sets points it
/// never signals is cut off past this many.
const MAX_WAITS: usize = 64;

/// Timelines imported since the render node was last opened again that
/// make it opened again (see [`Syncobj`]), and the least time between
/// two openings.
const REOPEN_IMPORTS: u64 = 32;
const REOPEN_GAP: Duration = Duration::from_secs(1);

/// Explicit sync: the `linux-drm-syncobj-v1` global and Live's render
/// node, through which Smithay imports timelines and waits on them.
///
/// Smithay 0.7 never frees the handle of a timeline it imported (only
/// closing the device file does), and GPU clients import timelines as
/// they go (a swapchain made again on each resize). So the render node
/// is opened again when a client disconnects (once any timeline was
/// imported),
/// or after [`REOPEN_IMPORTS`] imports, at most once per [`REOPEN_GAP`]:
/// Smithay imports the timelines still alive on the new file
/// (`update_device`), and the old file, with every handle on it, is
/// closed once no commit made with it waits or has its release point to
/// come.
#[derive(Debug)]
struct Syncobj {
    state: DrmSyncobjState,
    /// The render node opened now, and its number (`dev_t`).
    device: DrmDeviceFd,
    dev: u64,
    /// Which opening it is, from 0.
    generation: u64,
    /// Earlier openings, by generation, kept while a commit of theirs
    /// waits or its release point is kept (a timeline whose object the
    /// client destroyed keeps the device it was imported on).
    old: Vec<(u64, DrmDeviceFd)>,
    /// Timelines imported since the last opening, and since the start.
    imports: u64,
    any: bool,
    /// The clients that imported a timeline, logged once each; the dead
    /// ones go when any client does.
    users: HashSet<ClientId>,
    /// It is to be opened again.
    due: bool,
    /// When it was last opened.
    opened: Instant,
    /// A timer will open it again.
    timer: bool,
}

/// A commit's release point (explicit sync), from its commit until it is
/// signalled. Whatever keeps one is counted in
/// [`ServerState::prune_devices`], or the opening it needs may be closed
/// and the point never signalled.
#[derive(Debug)]
struct Release {
    point: DrmSyncPoint,
    /// The render node opening the commit was made under.
    generation: u64,
}

/// A commit of a GPU buffer sent to Live and not given back yet.
#[derive(Debug)]
struct Held {
    /// Its number among the buffer's commits.
    commit: u64,
    /// The window it was committed to.
    window: WindowId,
    /// Its release point (explicit sync).
    release: Option<Release>,
}

/// A GPU buffer, by number, while it lives.
#[derive(Debug)]
struct GpuState {
    buffer: WlBuffer,
    /// A conservative byte estimate of the imported allocation, charged to
    /// its client while the buffer lives.
    charge: Charge,
    /// The number of its last commit (from 1).
    commits: u64,
    /// Its commits Live has not given back.
    held: Vec<Held>,
    /// Live gave back every commit and the client was told
    /// (`wl_buffer.release`); cleared by its next commit.
    released: bool,
}

/// A commit waiting on an acquire point.
#[derive(Debug)]
struct Wait {
    client: ClientKey,
    surface: ObjectId,
    /// The source that wakes it.
    token: RegistrationToken,
    /// Its release point, signalled if the commit is dropped.
    release: Option<Release>,
    /// The render node opening it was made under.
    generation: u64,
}

/// Serials of input and focus events.
static SERIALS: SerialCounter = SerialCounter::new();

/// What the server keeps of each client.
#[derive(Debug)]
pub(crate) struct ClientState {
    compositor: CompositorClientState,
    key: ClientKey,
    /// Clients gone, told to Live once their windows are (after the loop
    /// has cleaned their objects up).
    gone: Gone,
}

/// Clients that disconnected, waiting to be told.
type Gone = Arc<std::sync::Mutex<Vec<ClientKey>>>;
type SurfaceTreeSignature = Vec<(SurfacePartId, (i32, i32))>;

impl ClientData for ClientState {
    fn initialized(&self, _client: ClientId) {}

    fn disconnected(&self, _client: ClientId, _reason: DisconnectReason) {
        if let Ok(mut gone) = self.gone.lock() {
            gone.push(self.key);
        }
    }
}

/// The content lifetime state of one surface in a window tree.
///
/// The root currently uses this ledger directly; child surfaces will use the
/// same state once complete tree frames are emitted. Keeping the states
/// identical prevents SHM and DMA-BUF release rules from diverging between
/// roots and subsurfaces.
#[derive(Debug, Default)]
struct PartState {
    /// The newest shared-memory picture owned by the Floor.
    picture: Option<StoredPicture>,
    /// The lending whose return this part waits for. The lending itself is
    /// filed in [`Lendings`]: one this part stopped waiting for is settled
    /// there all the same.
    lent: Option<u64>,
    /// A newer SHM buffer waiting while Live owns the previous picture.
    held: Option<(WlBuffer, Area)>,
    /// The next picture must be read from the buffer in full.
    whole: bool,
    /// The server-issued generation of the content sent to Live.
    generation: u64,
    /// The last DMA-BUF commit for this surface.
    gpu: Option<(WlBuffer, u64)>,
    /// `gpu` has not been handed to Live: no hold covers it, so only the
    /// Floor can give it back ([`PartState::take_unsent_gpu`]).
    gpu_unsent: bool,
    /// Where this surface's visible geometry starts in its own surface,
    /// logical pixels. Complete-frame offsets are normalized against the
    /// root's value before crossing to Live.
    offset: (i32, i32),
    /// The last committed buffer/view dimensions. This lets a state-only
    /// commit recompute viewport metadata without taking buffer ownership.
    view: Option<View>,
    /// Release point belonging to the current GPU commit until it is put in
    /// a complete frame's global hold ledger.
    gpu_release: Option<Release>,
    /// The newest DMA-BUF commit, while the budget has no room for it; the
    /// part shows what it had.
    waiting: Option<Waiting>,
    /// A new commit must be transferred instead of retained by `Keep`.
    dirty: bool,
    /// Live has received at least one frame for this part.
    presented: bool,
    /// (Roots only.) Live holds this root's current content as a tree part:
    /// it was sent in a tree frame and no root-only frame has replaced it
    /// since. Content shown root-only is not a tree part, so the next tree
    /// frame must carry it.
    tree_presented: bool,
}

/// A DMA-BUF commit the Floor accepted but never handed to Live.
#[derive(Debug)]
struct UnsentGpu {
    buffer: WlBuffer,
    release: Option<Release>,
}

impl PartState {
    /// Store a new DMA-BUF commit in place of all the part showed or kept
    /// waiting, handing back the commit it replaces if Live never received
    /// that one. A picture Live still has is older than this commit: the next
    /// one is read whole, not into it.
    #[must_use]
    fn set_gpu(
        &mut self,
        buffer: WlBuffer,
        commit: u64,
        release: Option<Release>,
    ) -> Option<UnsentGpu> {
        let replaced = self.take_unsent_gpu();
        if let Some((older, _)) = self.held.take() {
            older.release();
        }
        self.picture = None;
        self.whole = true;
        self.gpu = Some((buffer, commit));
        self.gpu_release = release;
        self.gpu_unsent = true;
        self.dirty = true;
        replaced
    }

    /// Take the picture the next buffer, shown as `view`, may be read into.
    /// One of another size, or no longer what the surface showed, is dropped
    /// before another is made.
    fn take_kept(&mut self, view: View) -> Option<StoredPicture> {
        let whole = std::mem::take(&mut self.whole);
        self.picture.take().filter(|StoredPicture { picture, .. }| {
            !whole && (picture.width, picture.height) == (view.crop.width, view.crop.height)
        })
    }

    /// The current DMA-BUF commit was put in Live's hold ledger.
    fn gpu_sent(&mut self) {
        self.gpu_unsent = false;
        self.dirty = false;
        self.presented = true;
    }

    /// Take the current DMA-BUF commit if Live never received it. A commit
    /// Live holds stays: the ledger gives it back.
    #[must_use]
    fn take_unsent_gpu(&mut self) -> Option<UnsentGpu> {
        let release = self.gpu_release.take();
        if !std::mem::take(&mut self.gpu_unsent) {
            signal(release);
            return None;
        }
        match self.gpu.take() {
            Some((buffer, _)) => Some(UnsentGpu { buffer, release }),
            None => {
                signal(release);
                None
            }
        }
    }

    /// Forget the DMA-BUF content (the surface now shows shared memory or
    /// nothing), handing back the commit if Live never received it.
    #[must_use]
    fn clear_gpu(&mut self) -> Option<UnsentGpu> {
        let unsent = self.take_unsent_gpu();
        self.gpu = None;
        unsent
    }

    /// Whether the next frame may keep Live's copy of this part instead of
    /// sending content: `alone` is a root-only tree, where a returned
    /// picture or a held commit is still Live's current content.
    fn keeps(&self, alone: bool, root: bool) -> bool {
        if self.dirty {
            return false;
        }
        if !root {
            return self.presented;
        }
        if alone {
            self.presented || self.picture.is_some() || self.gpu.is_some()
        } else {
            self.presented && self.tree_presented
        }
    }

    /// Whether it keeps a commit of `buffer` that Live has not received:
    /// to be sent, or waiting for room.
    fn has_unsent(&self, buffer: &WlBuffer) -> bool {
        let to_send = self.gpu.as_ref().filter(|_| self.gpu_unsent);
        to_send.is_some_and(|(unsent, _)| unsent.id() == buffer.id())
            || self.waiting.as_ref().is_some_and(|w| w.is_of(buffer))
    }

    /// The release points it keeps.
    fn releases(&self) -> impl Iterator<Item = &Release> {
        let waiting = self.waiting.iter().filter_map(Waiting::release);
        self.gpu_release.iter().chain(waiting)
    }

    /// Drop content that cannot remain visible after unmapping, handing back
    /// the DMA-BUF commits Live never received.
    fn unmap(&mut self) -> impl Iterator<Item = UnsentGpu> + use<> {
        let waiting = self.waiting.take().map(Waiting::into_unsent);
        let unsent = self.clear_gpu().into_iter().chain(waiting);
        self.offset = (0, 0);
        self.view = None;
        if let Some((buffer, _)) = self.held.take() {
            buffer.release();
        }
        self.picture = None;
        self.lent = None;
        self.generation = 0;
        self.whole = true;
        self.dirty = false;
        self.presented = false;
        self.tree_presented = false;
        unsent
    }
}

/// What a window is to its client.
#[derive(Debug, Clone)]
enum Shell {
    /// An `xdg_toplevel`.
    Xdg(ToplevelSurface),
    /// An X11 window, through XWayland.
    X11(X11Surface),
    /// A `zwlr_layer_surface_v1` shell surface, rendered without a desk
    /// frame and placed by the output layer transaction.
    Layer(WlrLayerSurface),
    /// An input-method candidate popup. It is tracked as a detached root so
    /// it can reuse the normal content and release ledger without becoming a
    /// desktop window or a pointer target.
    InputMethod(InputMethodPopupSurface),
    /// A client drag icon. It is a detached visual surface with no focus or
    /// input role in Livspeil's scene.
    DndIcon(WlSurface),
}

#[derive(Debug, Clone)]
struct LayerWindow {
    layer: WlrLayer,
    namespace: String,
    geometry: Option<Rectangle<i32, Logical>>,
    /// Initial unconfigured surfaces participate in the first transaction;
    /// after an unmap, they stop reserving work area until remapped.
    active: bool,
}

/// A toplevel window: an `xdg_toplevel`, or an X11 window (a framed one,
/// or an override-redirect one shown as an overlay).
#[derive(Debug)]
struct Window {
    id: WindowId,
    client: ClientKey,
    shell: Shell,
    /// Its surface: an `xdg_toplevel`'s from the start, an X11 window's
    /// once XWayland associated one (it goes when the window is
    /// unmapped).
    surface: Option<WlSurface>,
    /// An X11 override-redirect, input-method, or drag-icon surface, shown
    /// without a frame above the windows through its detached message.
    overlay: bool,
    /// Layer-shell metadata. Layer surfaces intentionally bypass the desk
    /// window model but reuse this Window's content ownership ledger.
    layer: Option<LayerWindow>,
    /// Where an X11 window's content is on the output (Live's
    /// [`ToFloor::Position`], or the window's own place before).
    position: (i32, i32),
    /// The committed `wl_surface.offset` displacement of a drag icon from
    /// the pointer. It is ignored for all other shell classes.
    dnd_offset: (i32, i32),
    /// It has a picture and Live was told it is open.
    mapped: bool,
    /// Where its window geometry starts in its surface, logical pixels.
    offset: (i32, i32),
    /// Content lifetime state for the root surface. Subsurfaces use the
    /// same ledger shape when tree frames are enabled.
    content: PartState,
    /// Content lifetime state for mapped child surfaces, keyed by their
    /// stable server-owned identity.
    child_content: HashMap<SurfacePartId, PartState>,
    /// XDG popups belonging to this toplevel, in creation order. Popups are
    /// not subsurfaces, so they must be added explicitly to the frame tree.
    popups: Vec<Popup>,
    /// The configure sent and not answered yet, and when.
    configured: Option<(Serial, Instant)>,
    /// The size last sent.
    sent_size: Option<(i32, i32)>,
    /// The last configure the client acked.
    acked: Option<Serial>,
    /// A newer state waits for the answer.
    waiting: bool,
    /// A timer will send it if the answer is late.
    timer: bool,
    /// The next configure goes even if nothing changed: the client asked
    /// for a state (fullscreen) and must be answered.
    force: bool,
    /// What it asked for fullscreen before it was mapped, told to Live
    /// once it is.
    wants_fullscreen: Option<bool>,
    /// What it says it shows, as Live was last told.
    content_kind: ContentKind,
    /// Live was told that it has no room for its GPU buffer, since it last
    /// closed ([`ServerState::tell_of_closed_windows`]).
    no_room_told: bool,
}

impl Window {
    fn new(id: WindowId, client: ClientKey, shell: Shell) -> Self {
        let surface = match &shell {
            Shell::Xdg(t) => Some(t.wl_surface().clone()),
            Shell::X11(_) => None,
            Shell::Layer(layer) => Some(layer.wl_surface().clone()),
            Shell::InputMethod(popup) => Some(popup.wl_surface().clone()),
            Shell::DndIcon(surface) => Some(surface.clone()),
        };
        Window {
            id,
            client,
            shell,
            surface,
            overlay: false,
            layer: None,
            position: (0, 0),
            dnd_offset: (0, 0),
            mapped: false,
            offset: (0, 0),
            content: PartState::default(),
            child_content: HashMap::new(),
            popups: Vec::new(),
            configured: None,
            sent_size: None,
            acked: None,
            waiting: false,
            timer: false,
            force: false,
            wants_fullscreen: None,
            content_kind: ContentKind::None,
            no_room_told: false,
        }
    }

    fn new_layer(
        id: WindowId,
        client: ClientKey,
        surface: WlrLayerSurface,
        layer: WlrLayer,
        namespace: String,
    ) -> Self {
        let wl_surface = surface.wl_surface().clone();
        let mut window = Self::new(id, client, Shell::Layer(surface));
        window.surface = Some(wl_surface);
        window.layer = Some(LayerWindow {
            layer,
            namespace,
            geometry: None,
            active: true,
        });
        window
    }

    fn new_input_method(id: WindowId, client: ClientKey, popup: InputMethodPopupSurface) -> Self {
        let mut window = Self::new(id, client, Shell::InputMethod(popup));
        window.overlay = true;
        window
    }

    fn new_dnd_icon(
        id: WindowId,
        client: ClientKey,
        surface: WlSurface,
        position: (i32, i32),
    ) -> Self {
        let mut window = Self::new(id, client, Shell::DndIcon(surface));
        window.overlay = true;
        window.position = position;
        window
    }

    /// Its `xdg_toplevel`, if it is one.
    fn toplevel(&self) -> Option<&ToplevelSurface> {
        match &self.shell {
            Shell::Xdg(t) => Some(t),
            Shell::X11(_) | Shell::Layer(_) | Shell::InputMethod(_) | Shell::DndIcon(_) => None,
        }
    }

    /// Its X11 window, if it is one.
    fn x11(&self) -> Option<&X11Surface> {
        match &self.shell {
            Shell::X11(x) => Some(x),
            Shell::Xdg(_) | Shell::Layer(_) | Shell::InputMethod(_) | Shell::DndIcon(_) => None,
        }
    }

    /// Whether `surface` is its surface.
    fn is(&self, surface: &WlSurface) -> bool {
        self.surface.as_ref() == Some(surface)
    }

    /// What each of its surfaces shows, the root's first.
    fn parts(&self) -> impl Iterator<Item = &PartState> {
        std::iter::once(&self.content).chain(self.child_content.values())
    }

    /// As [`Window::parts`], to change.
    fn parts_mut(&mut self) -> impl Iterator<Item = &mut PartState> {
        std::iter::once(&mut self.content).chain(self.child_content.values_mut())
    }

    /// Forget its picture and buffers (it was unmapped): the next picture
    /// is read whole. Returns whether Live was told it is open, and the
    /// DMA-BUF commits to give back ([`ServerState::give_back_unsent`]).
    #[must_use]
    fn unmap(&mut self) -> (bool, Vec<UnsentGpu>) {
        let mut unsent: Vec<UnsentGpu> = self.content.unmap().collect();
        for (_, mut part) in self.child_content.drain() {
            unsent.extend(part.unmap());
        }
        // Its menus' content went with the rest.
        for popup in &mut self.popups {
            popup.mapped = false;
        }
        self.no_room_told = false;
        (std::mem::take(&mut self.mapped), unsent)
    }
}

#[derive(Debug, Clone)]
struct Popup {
    surface: PopupSurface,
    /// The client's positioner state, retained so the popup can be
    /// reconstrained when its parent or the output moves.
    positioner: PositionerState,
    /// Where its window geometry is relative to its parent's window
    /// geometry (the positioner's placement), logical pixels.
    relative: (i32, i32),
    /// Where its window geometry is in the toplevel's visible rectangle
    /// (the toplevel's window geometry), logical pixels: the sum of
    /// `relative` up the popup chain. Its surface starts earlier by its own
    /// geometry offset ([`popup_surface_origin`]).
    offset: (i32, i32),
    /// Configured popup extent in logical coordinates, used for hit-testing.
    size: (i32, i32),
    /// It committed since its configure: it is in its window's tree, so
    /// its frame callbacks are answered and its subsurfaces collected, even
    /// before its first buffer (a menu that waits for a callback to draw).
    committed: bool,
    /// It has a buffer (the protocol's mapped): it is drawn and takes the
    /// pointer, and a grab it asks for now is refused (xdg_popup.grab must
    /// come before the popup is mapped).
    mapped: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PopupParent {
    Root,
    Popup(usize),
    Missing,
}

/// The server's state.
pub(crate) struct ServerState {
    dh: DisplayHandle,
    start: Instant,
    compositor: CompositorState,
    xdg_shell: XdgShellState,
    layer_shell: WlrLayerShellState,
    /// Kept alive: it owns the decoration global.
    _decoration: XdgDecorationState,
    activation: XdgActivationState,
    data_device: DataDeviceState,
    primary_selection: PrimarySelectionState,
    data_control: DataControlState,
    seat_state: SeatState<ServerState>,
    seat: Seat<ServerState>,
    output: Output,
    /// Kept alive: it owns the `zxdg_output_manager_v1` global.
    _output_manager: OutputManagerState,
    /// Live's scale: pixels per logical pixel.
    scale: f64,
    /// The logical output extent used by popup constraint calculations.
    output_size: (i32, i32),
    /// Whether the physical session has withdrawn the protocol seat.
    /// Clients remain connected while content and input are drained at the
    /// boundary; resume asks the clients to submit fresh content.
    paused: bool,
    /// Kept alive: they own their globals.
    _fractional: FractionalScaleManagerState,
    _viewporter: ViewporterState,
    _fifo: FifoManagerState,
    _content_type: ContentTypeState,
    /// The paired text-input/IME globals, created only for an explicitly
    /// opted-in host. Smithay keeps their protocol state on the seat.
    _text_input: Option<TextInputManagerState>,
    _input_method: Option<InputMethodManagerState>,
    _presentation: Option<PresentationState>,
    _constraints: PointerConstraintsState,
    _relative: RelativePointerManagerState,
    /// The pointer constraint active now, as Live was told.
    constraint: Option<(WindowId, Constraint)>,
    /// The focus requested by Live before layer-shell's exclusive policy is
    /// applied. Keeping the request separate from the effective seat focus
    /// lets a temporary lock screen/panel take the keyboard without losing
    /// the desktop's focus when it unmaps.
    desired_keyboard_focus: Option<WindowId>,
    /// The popup currently owning an `xdg_popup.grab`, if any. Popup grabs
    /// are resolved at this server boundary because Live supplies pointer
    /// coordinates in the parent window's coordinate space.
    popup_manager: PopupManager,
    popup_grab: Option<PopupGrab<ServerState>>,
    /// The serial and client of the last pointer press, for validating an
    /// `xdg_popup.grab` request without trusting an arbitrary client serial.
    last_pointer_press: Option<(Serial, ClientKey)>,
    /// The latest absolute logical pointer position supplied by Live. This
    /// is kept independently from Smithay's client-local pointer location so
    /// a detached drag icon can follow the pointer over empty desktop space.
    pointer_position: (i32, i32),
    /// The last place the seat took for the pointer, so that a still
    /// pointer sends no motion.
    pointer_place: Option<input::PointerPlace>,
    /// Tell the seat every place, repeated or not: what the rule of
    /// `place_pointer` is measured against.
    #[cfg(test)]
    tells_every_place: bool,
    /// The source of the active client drag, when it supplied one. Its
    /// liveness is checked at the event-loop boundary because Smithay's
    /// generic DnD callback does not expose source-destruction cancellation.
    dnd_source: Option<WlDataSource>,
    /// Room for reading rows that are not packed, kept between reads.
    scratch: Vec<u8>,
    /// Shared-memory pictures, kept by the Floor or lent to Live, charged
    /// to their clients (XWayland for every X11 app).
    shm: Budget,
    /// Imported DMA-BUF objects, estimated conservatively, charged to
    /// [`ServerState::payer`].
    gpu_budget: Budget,
    /// The apps whose GPU buffers are being refused for want of room.
    refusals: Episodes,
    /// How many buffers wait for room ([`Waiting`]).
    waiting: WaitingCount,
    /// The `wl_shm` pool files each client holds (A75).
    shm_pools: PoolFiles,
    /// The shared-memory pictures Live has.
    lendings: Lendings,
    dmabuf: DmabufState,
    /// The `linux-dmabuf-v1` global, once Live said what it imports.
    dmabuf_global: Option<DmabufGlobal>,
    /// The layouts Live imports and their per-layout size limits.
    layouts: HashMap<(u32, u64), (u8, u32, u32)>,
    /// GPU buffers by number, while they live, and their numbers.
    gpu: HashMap<u64, GpuState>,
    gpu_ids: HashMap<ObjectId, u64>,
    /// Numbers whose plane Live was sent.
    gpu_sent: HashSet<u64>,
    next_gpu: u64,
    /// Explicit sync, when Live's render node can wait on a point with an
    /// eventfd.
    syncobj: Option<Syncobj>,
    /// Making it was tried (once, with the first `ToFloor::Dmabuf`).
    syncobj_tried: bool,
    /// Commits waiting on an acquire point, by number; removed when they
    /// are woken, or their surface or client goes.
    waits: HashMap<u64, Wait>,
    next_wait: u64,
    /// The render node opening of the wait being applied now.
    applying: Option<u64>,
    /// XWayland's life: whether it runs, its process and window manager
    /// while it does, and when a dead one starts again.
    xwayland: Keeper,
    /// Kept alive: it owns the `xwayland_shell_v1` global (only XWayland
    /// sees it).
    xwayland_shell: XWaylandShellState,
    /// Buffers of XWayland surfaces committed before their X11 window
    /// was known, by surface.
    unpaired: HashMap<ObjectId, Unpaired>,
    handle: LoopHandle<'static, Data>,
    windows: Vec<Window>,
    next_window: u64,
    next_client: u64,
    gone: Gone,
    out: Outbox,
    signal: LoopSignal,
    /// Stable identities for Wayland surfaces that may become frame parts.
    /// Object ids are only unique within a client, so these are allocated
    /// by the server instead of being derived from `WlSurface::id()`.
    surface_parts: HashMap<ObjectId, SurfacePartId>,
    /// Handles retained for deferred synchronized-child commits. Traversal
    /// is intentionally avoided from the compositor commit callback.
    surfaces: HashMap<ObjectId, WlSurface>,
    next_surface_part: u64,
    next_surface_frame: u64,
    /// Windows whose SHM root commit will be emitted as a complete tree frame
    /// after the compositor dispatch releases Smithay's surface locks.
    pending_surface_frames: HashSet<WindowId>,
    /// Last visible tree shape. This catches subsurface position and sibling
    /// order requests, which change tree layout without a surface commit.
    surface_tree_signatures: HashMap<WindowId, SurfaceTreeSignature>,
    /// Frame callbacks captured when a complete tree snapshot is emitted,
    /// by generation. They are answered at the next refresh that shows the
    /// window ([`ServerState::refreshed`]), or within
    /// `ServerOptions::unrefreshed_answer` when none does.
    surface_frame_callbacks: BTreeMap<(WindowId, u64), Vec<WlCallback>>,
    /// Windows a refresh showed since the last unrefreshed-answer tick.
    refreshed_since_tick: HashSet<WindowId>,
    /// Physical presentation callbacks captured with emitted content, keyed
    /// by the exact content generation. A later output report supersedes
    /// older generations for the same window, but never a future one.
    presentation_callbacks: HashMap<WindowId, BTreeMap<u64, Vec<PresentationFeedbackCallback>>>,
}

impl std::fmt::Debug for ServerState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ServerState")
            .field("windows", &self.windows)
            .finish_non_exhaustive()
    }
}

/// What the loop owns.
struct Data {
    state: ServerState,
    display: Display<ServerState>,
}

impl Data {
    /// After each turn of the loop: what the turn left to send or tidy.
    fn settle(&mut self) {
        // First: a burial dispatches clients, and what that dispatch
        // answers leaves with this turn's flush.
        self.settle_xwayland();
        if let Err(e) = self.display.flush_clients() {
            tracing::debug!("floor server: flush: {e}");
        }
        self.state.settle_popup_grab();
        self.state.flush_surface_frames();
        self.state.prune_input_method_popups();
        self.state.prune_dnd_icons();
        self.state.tell_gone();
        // Last of what frees room: a client gone gave its own back.
        if self.state.show_what_fits() {
            self.state.flush_surface_frames();
        }
        // A client may have destroyed its constraint.
        self.state.update_constraint();
        self.state.reopen_if_due();
        self.state.prune_devices();
    }
}

/// Run the server until it is told to stop; report how it started on
/// `ready` and why it stopped on `out`.
pub(crate) fn run(
    options: ServerOptions,
    out: Outbox,
    channel: Channel<ToFloor>,
    ready: &SyncSender<Result<Option<String>, ServerError>>,
) {
    let stopped = out.clone();
    let result = catch_unwind(AssertUnwindSafe(|| serve(options, out, channel, ready)));
    let why = match result {
        Ok(Ok(())) => "the server stopped".to_owned(),
        Ok(Err(e)) => {
            let _ = ready.try_send(Err(ServerError::new(e.0.clone())));
            e.0
        }
        Err(_) => "the server failed".to_owned(),
    };
    let why = ServerError::new(why).0;
    tracing::info!(reason = %why, "floor server stopped");
    stopped.send(FromFloor::Stopped(why));
}

fn fail(what: &str, e: impl std::fmt::Display) -> ServerError {
    ServerError::new(format!("{what}: {e}"))
}

fn serve(
    options: ServerOptions,
    out: Outbox,
    channel: Channel<ToFloor>,
    ready: &SyncSender<Result<Option<String>, ServerError>>,
) -> Result<(), ServerError> {
    let (mut event_loop, mut data, socket) = open(options, out, channel)?;
    let _ = ready.send(Ok(socket));
    event_loop
        .run(None, &mut data, Data::settle)
        .map_err(|e| fail("event loop", e))
}

/// The server before its first turn: its loop, what the loop owns, and the
/// socket's name when it listens.
type Opened = (EventLoop<'static, Data>, Data, Option<String>);

fn open(
    options: ServerOptions,
    out: Outbox,
    channel: Channel<ToFloor>,
) -> Result<Opened, ServerError> {
    let event_loop: EventLoop<'static, Data> =
        EventLoop::try_new().map_err(|e| fail("event loop", e))?;
    let mut display: Display<ServerState> = Display::new().map_err(|e| fail("display", e))?;
    let dh = display.handle();
    let handle = event_loop.handle();
    let state = ServerState::new(&dh, &options, out, event_loop.get_signal(), handle.clone());

    let socket = if options.listen {
        let socket = Listener::bind().map_err(|e| fail("wayland socket", e))?;
        let name = socket.name();
        socket
            .insert(&handle, |stream, data: &mut Data| {
                data.state.add_client(stream);
            })
            .map_err(|e| fail("socket source", e))?;
        Some(name)
    } else {
        None
    };

    // The display's poll fd wakes the loop when clients send requests.
    let poll_fd = display
        .backend()
        .poll_fd()
        .try_clone_to_owned()
        .map_err(|e| fail("poll fd", e))?;
    handle
        .insert_source(
            Generic::new(poll_fd, Interest::READ, PollMode::Level),
            |_, _, data: &mut Data| {
                if let Err(e) = data.display.dispatch_clients(&mut data.state) {
                    tracing::warn!("floor server: dispatch: {e}");
                }
                Ok(PostAction::Continue)
            },
        )
        .map_err(|e| fail("display source", e))?;
    // The refresh tick; the 10 ms floor keeps a zero option
    // from spinning the loop.
    let tick = options
        .unrefreshed_answer
        .max(std::time::Duration::from_millis(10));
    handle
        .insert_source(Timer::from_duration(tick), move |_, (), data: &mut Data| {
            data.state.refresh_tick();
            TimeoutAction::ToDuration(tick)
        })
        .map_err(|e| fail("refresh tick", e))?;
    handle
        .insert_source(channel, |event, (), data: &mut Data| match event {
            ChannelEvent::Msg(message) => data.state.handle(message),
            ChannelEvent::Closed => data.state.signal.stop(),
        })
        .map_err(|e| fail("message source", e))?;

    Ok((event_loop, Data { state, display }, socket))
}

/// Resolve a surface's root without allowing an untrusted parent chain to
/// turn a single request into unbounded work. The protocol commit path has a
/// smaller recursion ceiling; this larger bound is for iterative ownership,
/// popup and activation lookups that remain safe on the heap.
fn root_of(surface: &WlSurface) -> Option<WlSurface> {
    let mut root = surface.clone();
    for _ in 0..=MAX_SURFACE_TREE_NODES {
        let Some(parent) = get_parent(&root) else {
            return Some(root);
        };
        root = parent;
    }
    None
}

/// Read the current window-geometry origin without looking at buffer state.
/// Geometry is double-buffered by Wayland and can change on a commit that
/// attaches no new buffer, so the persistent part ledger must refresh it
/// independently of content ownership.
fn geometry_offset(surface: &WlSurface) -> (i32, i32) {
    with_states(surface, |states| {
        states
            .cached_state
            .get::<SurfaceCachedState>()
            .current()
            .geometry
            .map_or((0, 0), |geometry| (geometry.loc.x, geometry.loc.y))
    })
}

/// The committed displacement of a drag icon's buffer from the pointer. The
/// core Wayland protocol defines this through `wl_surface.offset`; it is not
/// an explicit `start_drag` hotspot argument.
fn dnd_buffer_offset(surface: &WlSurface) -> (i32, i32) {
    with_states(surface, |states| {
        states
            .cached_state
            .get::<SurfaceAttributes>()
            .current()
            .buffer_delta
            .map_or((0, 0), |offset| (offset.x, offset.y))
    })
}

/// Place a drag icon without allowing a hostile `wl_surface.offset` to wrap
/// the icon to an unrelated output coordinate.
fn dnd_icon_position(pointer: (i32, i32), offset: (i32, i32)) -> Option<(i32, i32)> {
    checked_point_add(pointer, offset)
}

/// Add two logical coordinates without allowing client-controlled geometry
/// to wrap into another part of the output.
fn checked_point_add(a: (i32, i32), b: (i32, i32)) -> Option<(i32, i32)> {
    Some((a.0.checked_add(b.0)?, a.1.checked_add(b.1)?))
}

/// Subtract two logical coordinates without allowing client-controlled
/// geometry to wrap into another part of the output.
fn checked_point_sub(a: (i32, i32), b: (i32, i32)) -> Option<(i32, i32)> {
    Some((a.0.checked_sub(b.0)?, a.1.checked_sub(b.1)?))
}

/// How a buffer of a surface is shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct View {
    /// The part of the buffer that is the window, in buffer pixels.
    crop: Crop,
    /// Its size in logical pixels.
    logical: (u32, u32),
    /// Where the window starts in the surface, logical pixels.
    offset: (i32, i32),
    /// Its alpha is ignored.
    opaque: bool,
    /// The attached buffer dimensions, retained for state-only view changes.
    buffer_size: (i32, i32),
}

impl ServerState {}

delegate_compositor!(ServerState);
delegate_fifo!(ServerState);
delegate_presentation!(ServerState);

delegate_seat!(ServerState);

delegate_input_method_manager!(ServerState);
delegate_text_input_manager!(ServerState);

delegate_data_device!(ServerState);

delegate_primary_selection!(ServerState);

smithay::delegate_ext_data_control!(ServerState);

delegate_output!(ServerState);

delegate_layer_shell!(ServerState);

delegate_xdg_shell!(ServerState);

delegate_fractional_scale!(ServerState);

delegate_dmabuf!(ServerState);

// Smithay's `delegate_drm_syncobj!`, but the manager's requests pass
// here first, to count the timelines imported (see `Syncobj`).
smithay::reexports::wayland_server::delegate_global_dispatch!(ServerState: [
    WpLinuxDrmSyncobjManagerV1: DrmSyncobjGlobalData
] => DrmSyncobjState);
smithay::reexports::wayland_server::delegate_dispatch!(ServerState: [
    WpLinuxDrmSyncobjSurfaceV1: DrmSyncobjSurfaceData
] => DrmSyncobjState);
smithay::reexports::wayland_server::delegate_dispatch!(ServerState: [
    WpLinuxDrmSyncobjTimelineV1: DrmSyncobjTimelineData
] => DrmSyncobjState);

delegate_viewporter!(ServerState);
delegate_content_type!(ServerState);

delegate_pointer_constraints!(ServerState);
delegate_relative_pointer!(ServerState);

delegate_xdg_decoration!(ServerState);

delegate_xdg_activation!(ServerState);
delegate_xwayland_shell!(ServerState);
