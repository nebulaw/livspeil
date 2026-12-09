// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The server's state, its protocol handlers and its loop.

mod x11;

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap, HashSet};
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
    delegate_compositor, delegate_data_device, delegate_dmabuf, delegate_fifo,
    delegate_fractional_scale, delegate_input_method_manager, delegate_layer_shell,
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
        socket::ListeningSocketSource,
        text_input::TextInputManagerState,
        viewporter::{ViewportCachedState, ViewporterState},
        xdg_activation::{
            XdgActivationHandler, XdgActivationState, XdgActivationToken, XdgActivationTokenData,
        },
        xwayland_shell::XWaylandShellState,
    },
    xwayland::X11Surface,
};

use crate::DmabufLayout;

use x11::{Focus, Unpaired, Xwayland, opened_x11};

use super::layer_geometry::LayerArrangement;
use super::picture::{Area, Crop, Picture, crop_of};
use super::shm::{self, ReadError};
use super::{
    ClientKey, Constraint, DmabufPlane, Edges, FromFloor, GpuBuffer, LayerSurfaceKind,
    MAX_DMABUF_BYTES, MAX_DMABUF_BYTES_PER_CLIENT, MAX_SHM_BYTES, MAX_SHM_BYTES_PER_CLIENT, Mods,
    Outbox, PresentedWindow, ServerError, ServerOptions, SurfaceContent, SurfaceFrame,
    SurfaceLayout, SurfacePart, SurfacePartId, ToFloor, WindowId,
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
/// closed once no commit made with it waits or is held.
#[derive(Debug)]
struct Syncobj {
    state: DrmSyncobjState,
    /// The render node opened now, and its number (`dev_t`).
    device: DrmDeviceFd,
    dev: u64,
    /// Which opening it is, from 0.
    generation: u64,
    /// Earlier openings, by generation, kept while a commit of theirs
    /// waits or is held (a timeline whose object the client destroyed
    /// keeps the device it was imported on).
    old: Vec<(u64, DrmDeviceFd)>,
    /// Timelines imported since the last opening, and since the start.
    imports: u64,
    any: bool,
    /// It is to be opened again.
    due: bool,
    /// When it was last opened.
    opened: Instant,
    /// A timer will open it again.
    timer: bool,
}

/// A commit of a GPU buffer sent to Live and not given back yet.
#[derive(Debug)]
struct Held {
    /// Its number among the buffer's commits.
    commit: u64,
    /// The window it was committed to.
    window: WindowId,
    /// Its release point (explicit sync).
    release: Option<DrmSyncPoint>,
    /// The render node opening it was made under.
    generation: u64,
}

/// A GPU buffer, by number, while it lives.
#[derive(Debug)]
struct GpuState {
    buffer: WlBuffer,
    client: ClientKey,
    /// A conservative byte estimate of the imported client allocation.
    bytes: usize,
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
    release: Option<DrmSyncPoint>,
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

#[derive(Clone, Copy, Debug)]
struct LentPicture {
    client: ClientKey,
    window: WindowId,
    part: SurfacePartId,
    bytes: usize,
}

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
    picture: Option<Picture>,
    /// The lending currently owned by Live.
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
    gpu_release: Option<DrmSyncPoint>,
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

/// What unmapping a surface gave up: picture bytes to return to the
/// client's budget, and DMA-BUF commits that never reached Live.
#[derive(Debug, Default)]
struct Dropped {
    bytes: usize,
    unsent: Vec<UnsentGpu>,
}

impl Dropped {
    fn add(&mut self, other: Dropped) {
        self.bytes = self.bytes.saturating_add(other.bytes);
        self.unsent.extend(other.unsent);
    }
}

/// A DMA-BUF commit the Floor accepted but never handed to Live.
#[derive(Debug)]
struct UnsentGpu {
    buffer: WlBuffer,
    release: Option<DrmSyncPoint>,
}

impl PartState {
    /// Store a new DMA-BUF commit, handing back the commit it replaces if
    /// Live never received that one.
    #[must_use]
    fn set_gpu(
        &mut self,
        buffer: WlBuffer,
        commit: u64,
        release: Option<DrmSyncPoint>,
    ) -> Option<UnsentGpu> {
        let replaced = self.take_unsent_gpu();
        self.gpu = Some((buffer, commit));
        self.gpu_release = release;
        self.gpu_unsent = true;
        self.dirty = true;
        replaced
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

    /// Drop content that cannot remain visible after unmapping.
    fn unmap(&mut self) -> Dropped {
        let unsent = self.clear_gpu();
        self.offset = (0, 0);
        self.view = None;
        if let Some((buffer, _)) = self.held.take() {
            buffer.release();
        }
        let bytes = self
            .picture
            .take()
            .map_or(0, |picture| picture.pixels.len());
        self.lent = None;
        self.generation = 0;
        self.whole = true;
        self.dirty = false;
        self.presented = false;
        self.tree_presented = false;
        Dropped {
            bytes,
            unsent: unsent.into_iter().collect(),
        }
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

    /// Forget its picture and buffers (it was unmapped): the next picture
    /// is read whole. Returns whether Live was told it is open, and what
    /// the server must settle ([`ServerState::settle_dropped`]).
    fn unmap(&mut self) -> (bool, Dropped) {
        let mut dropped = self.content.unmap();
        for (_, mut part) in self.child_content.drain() {
            dropped.add(part.unmap());
        }
        (std::mem::take(&mut self.mapped), dropped)
    }

    fn retained_picture_bytes(&self) -> usize {
        self.content
            .picture
            .as_ref()
            .map_or(0, |picture| picture.pixels.len())
            .saturating_add(
                self.child_content
                    .values()
                    .filter_map(|part| part.picture.as_ref())
                    .map(|picture| picture.pixels.len())
                    .sum(),
            )
    }
}

#[derive(Debug, Clone)]
struct Popup {
    surface: PopupSurface,
    /// The client's positioner state, retained so the popup can be
    /// reconstrained when its parent or the output moves.
    positioner: PositionerState,
    /// Popup origin in its parent's logical coordinates.
    relative: (i32, i32),
    /// Popup origin in the toplevel surface's logical coordinates.
    offset: (i32, i32),
    /// Configured popup extent in logical coordinates, used for hit-testing.
    size: (i32, i32),
    /// Whether the popup has committed a buffer and is currently mapped.
    mapped: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PopupParent {
    Root,
    Popup(usize),
    Missing,
}

/// Resolve popup origins from parent-relative positioners without trusting a
/// client-controlled popup graph to be acyclic or shallow. A malformed graph
/// is rejected as a whole so a child can never be rendered at an origin that
/// depends on an unresolved or stale parent.
fn resolve_popup_offsets(
    parents: &[PopupParent],
    relative: &[(i32, i32)],
) -> Option<Vec<(i32, i32)>> {
    if parents.len() != relative.len() {
        return None;
    }
    let mut offsets = vec![(0, 0); parents.len()];
    let mut resolved = vec![false; parents.len()];
    for (index, parent) in parents.iter().enumerate() {
        if matches!(parent, PopupParent::Root) {
            offsets[index] = relative[index];
            resolved[index] = true;
        }
    }
    for _ in 0..parents.len() {
        let mut progress = false;
        for (index, parent) in parents.iter().enumerate() {
            if resolved[index] {
                continue;
            }
            let PopupParent::Popup(parent_index) = parent else {
                continue;
            };
            if !resolved.get(*parent_index).copied().unwrap_or(false) {
                continue;
            }
            offsets[index] = (
                offsets[*parent_index].0.saturating_add(relative[index].0),
                offsets[*parent_index].1.saturating_add(relative[index].1),
            );
            resolved[index] = true;
            progress = true;
        }
        if !progress {
            break;
        }
    }
    resolved.into_iter().all(|done| done).then_some(offsets)
}

/// Return whether `popup` is below `ancestor` in a bounded popup-parent
/// graph. `None` means the graph is malformed (a missing parent or cycle),
/// so callers can fail closed instead of deleting unrelated popups.
fn popup_descends_from(parents: &[PopupParent], popup: usize, ancestor: usize) -> Option<bool> {
    if popup >= parents.len() || ancestor >= parents.len() {
        return None;
    }
    let mut visited = vec![false; parents.len()];
    let mut current = popup;
    loop {
        if current == ancestor {
            return Some(true);
        }
        if visited[current] {
            return None;
        }
        visited[current] = true;
        let PopupParent::Popup(parent) = parents[current] else {
            return Some(false);
        };
        current = parent;
        if current >= parents.len() {
            return None;
        }
    }
}

/// Derive popup-parent indexes from the current surface objects. Parent
/// indexes are intentionally resolved from the live Smithay relationships at
/// each boundary: popup reparenting is not a valid xdg-shell operation, and
/// stale/malformed state is rejected by the bounded resolver.
fn popup_parents(root: Option<&WlSurface>, popups: &[Popup]) -> Vec<PopupParent> {
    popups
        .iter()
        .map(|popup| {
            let parent = popup.surface.get_parent_surface();
            match parent {
                Some(parent) if root.is_some_and(|surface| surface == &parent) => PopupParent::Root,
                Some(parent) => popups
                    .iter()
                    .position(|candidate| candidate.surface.wl_surface() == &parent)
                    .map_or(PopupParent::Missing, PopupParent::Popup),
                None => PopupParent::Missing,
            }
        })
        .collect()
}

/// Apply the capability and resource part of the DMA-BUF admission policy
/// without needing a protocol object. Keeping this predicate pure makes the
/// untrusted boundary easy to exercise with malformed plane counts, layouts
/// and dimensions.
fn dmabuf_layout_admitted(
    layouts: &HashMap<(u32, u64), (u8, u32, u32)>,
    planes: usize,
    format: u32,
    modifier: u64,
    width: i32,
    height: i32,
) -> bool {
    layouts
        .get(&(format, modifier))
        .is_some_and(|&(plane_count, max_width, max_height)| {
            let layout = DmabufLayout {
                format,
                modifier,
                plane_count,
                max_width,
                max_height,
            };
            layout.supports_planes(planes) && layout.supports_size(width, height)
        })
        && (1..=super::MAX_SIDE).contains(&width)
        && (1..=super::MAX_SIDE).contains(&height)
}

/// Calculate popup geometry without allowing client-controlled positioner
/// values to overflow signed coordinates. Smithay's geometry helper follows
/// the protocol rules but intentionally assumes its inputs are safe; this
/// server boundary must validate them before calling it.
fn checked_popup_geometry(positioner: &PositionerState) -> Option<Rectangle<i32, Logical>> {
    let anchor_x = if matches!(
        positioner.anchor_edges,
        xdg_positioner::Anchor::Left
            | xdg_positioner::Anchor::TopLeft
            | xdg_positioner::Anchor::BottomLeft
    ) {
        positioner.anchor_rect.loc.x
    } else if matches!(
        positioner.anchor_edges,
        xdg_positioner::Anchor::Right
            | xdg_positioner::Anchor::TopRight
            | xdg_positioner::Anchor::BottomRight
    ) {
        positioner
            .anchor_rect
            .loc
            .x
            .checked_add(positioner.anchor_rect.size.w)?
    } else {
        positioner
            .anchor_rect
            .loc
            .x
            .checked_add(positioner.anchor_rect.size.w / 2)?
    };
    let anchor_y = if matches!(
        positioner.anchor_edges,
        xdg_positioner::Anchor::Top
            | xdg_positioner::Anchor::TopLeft
            | xdg_positioner::Anchor::TopRight
    ) {
        positioner.anchor_rect.loc.y
    } else if matches!(
        positioner.anchor_edges,
        xdg_positioner::Anchor::Bottom
            | xdg_positioner::Anchor::BottomLeft
            | xdg_positioner::Anchor::BottomRight
    ) {
        positioner
            .anchor_rect
            .loc
            .y
            .checked_add(positioner.anchor_rect.size.h)?
    } else {
        positioner
            .anchor_rect
            .loc
            .y
            .checked_add(positioner.anchor_rect.size.h / 2)?
    };
    let mut x = positioner.offset.x.checked_add(anchor_x)?;
    let mut y = positioner.offset.y.checked_add(anchor_y)?;
    let width = positioner.rect_size.w;
    let height = positioner.rect_size.h;
    if width < 1 || height < 1 {
        return None;
    }
    if matches!(
        positioner.gravity,
        xdg_positioner::Gravity::Left
            | xdg_positioner::Gravity::TopLeft
            | xdg_positioner::Gravity::BottomLeft
    ) {
        x = x.checked_sub(width)?;
    } else if !matches!(
        positioner.gravity,
        xdg_positioner::Gravity::Right
            | xdg_positioner::Gravity::TopRight
            | xdg_positioner::Gravity::BottomRight
    ) {
        x = x.checked_sub(width / 2)?;
    }
    if matches!(
        positioner.gravity,
        xdg_positioner::Gravity::Top
            | xdg_positioner::Gravity::TopLeft
            | xdg_positioner::Gravity::TopRight
    ) {
        y = y.checked_sub(height)?;
    } else if !matches!(
        positioner.gravity,
        xdg_positioner::Gravity::Bottom
            | xdg_positioner::Gravity::BottomLeft
            | xdg_positioner::Gravity::BottomRight
    ) {
        y = y.checked_sub(height / 2)?;
    }
    let right = x.checked_add(width)?;
    let bottom = y.checked_add(height)?;
    (right >= x && bottom >= y).then(|| Rectangle::new((x, y).into(), (width, height).into()))
}

/// Apply the client's requested popup constraint adjustments against the
/// output rectangle. The target is expressed in the popup parent's logical
/// coordinate space, as required by `xdg_positioner`.
fn constrained_popup_geometry(
    positioner: PositionerState,
    target: Rectangle<i32, Logical>,
) -> Option<Rectangle<i32, Logical>> {
    // Validate all client-controlled arithmetic before entering Smithay's
    // convenience implementation. Its normal-input contract is sound, but
    // this boundary must fail closed for hostile i32 values.
    checked_popup_geometry(&positioner)?;
    let geometry = positioner.get_unconstrained_geometry(target);
    let right = geometry.loc.x.checked_add(geometry.size.w)?;
    let bottom = geometry.loc.y.checked_add(geometry.size.h)?;
    (geometry.size.w >= 1
        && geometry.size.h >= 1
        && right >= geometry.loc.x
        && bottom >= geometry.loc.y)
        .then_some(geometry)
}

#[derive(Debug, Default)]
struct ShmBudget {
    total: usize,
    by_client: HashMap<ClientKey, usize>,
}

#[derive(Debug, Default)]
struct GpuBudget {
    total: usize,
    by_client: HashMap<ClientKey, usize>,
}

impl GpuBudget {
    fn reserve(&mut self, client: ClientKey, bytes: usize) -> bool {
        let client_total = self.by_client.get(&client).copied().unwrap_or(0);
        let fits = bytes <= MAX_DMABUF_BYTES.saturating_sub(self.total)
            && bytes <= MAX_DMABUF_BYTES_PER_CLIENT.saturating_sub(client_total);
        if !fits {
            return false;
        }
        self.total += bytes;
        self.by_client.insert(client, client_total + bytes);
        true
    }

    fn release(&mut self, client: ClientKey, bytes: usize) {
        self.total = self.total.saturating_sub(bytes);
        let Some(client_total) = self.by_client.get_mut(&client) else {
            return;
        };
        *client_total = client_total.saturating_sub(bytes);
        if *client_total == 0 {
            self.by_client.remove(&client);
        }
    }
}

impl ShmBudget {
    fn reserve(&mut self, client: ClientKey, bytes: usize) -> bool {
        let client_total = self.by_client.get(&client).copied().unwrap_or(0);
        let fits = bytes <= MAX_SHM_BYTES.saturating_sub(self.total)
            && bytes <= MAX_SHM_BYTES_PER_CLIENT.saturating_sub(client_total);
        if !fits {
            return false;
        }
        self.total += bytes;
        self.by_client.insert(client, client_total + bytes);
        true
    }

    fn release(&mut self, client: ClientKey, bytes: usize) {
        self.total = self.total.saturating_sub(bytes);
        let Some(client_total) = self.by_client.get_mut(&client) else {
            return;
        };
        *client_total = client_total.saturating_sub(bytes);
        if *client_total == 0 {
            self.by_client.remove(&client);
        }
    }
}

#[cfg(test)]
mod shm_budget_tests {
    use super::{ClientKey, MAX_SHM_BYTES_PER_CLIENT, ShmBudget};

    #[test]
    fn storage_is_bounded_fairly_and_reusable() {
        let first = ClientKey(1);
        let second = ClientKey(2);
        let mut budget = ShmBudget::default();

        assert!(budget.reserve(first, MAX_SHM_BYTES_PER_CLIENT));
        assert!(!budget.reserve(first, 1), "one client cannot monopolize it");
        assert!(budget.reserve(second, MAX_SHM_BYTES_PER_CLIENT));
        assert!(!budget.reserve(ClientKey(3), 1), "global cap is enforced");

        budget.release(first, MAX_SHM_BYTES_PER_CLIENT);
        assert!(budget.reserve(ClientKey(3), 1));
        assert_eq!(budget.total, MAX_SHM_BYTES_PER_CLIENT + 1);
    }
}

#[cfg(test)]
mod gpu_budget_tests {
    use super::{
        ClientKey, Fourcc, GpuBudget, MAX_DMABUF_BYTES_PER_CLIENT, dmabuf_layout_admitted,
    };
    use crate::server::MAX_SIDE;
    use std::collections::HashMap;

    #[test]
    fn imported_storage_is_bounded_fairly_and_reusable() {
        let first = ClientKey(1);
        let second = ClientKey(2);
        let mut budget = GpuBudget::default();

        assert!(budget.reserve(first, MAX_DMABUF_BYTES_PER_CLIENT));
        assert!(!budget.reserve(first, 1), "one client cannot monopolize it");
        assert!(budget.reserve(second, MAX_DMABUF_BYTES_PER_CLIENT));
        assert!(!budget.reserve(ClientKey(3), 1), "global cap is enforced");

        budget.release(first, MAX_DMABUF_BYTES_PER_CLIENT);
        assert!(budget.reserve(ClientKey(3), 1));
        assert_eq!(budget.total, MAX_DMABUF_BYTES_PER_CLIENT + 1);
    }

    #[test]
    fn admission_rejects_unadvertised_planes_layouts_and_dimensions() {
        let layouts = HashMap::from([((Fourcc::Xrgb8888 as u32, 0), (1, 1920, 1080))]);
        assert!(dmabuf_layout_admitted(
            &layouts,
            1,
            Fourcc::Xrgb8888 as u32,
            0,
            640,
            480
        ));
        assert!(!dmabuf_layout_admitted(
            &layouts,
            2,
            Fourcc::Xrgb8888 as u32,
            0,
            640,
            480
        ));

        let multiplane = HashMap::from([((Fourcc::Nv12 as u32, 0), (2, 1920, 1080))]);
        assert!(dmabuf_layout_admitted(
            &multiplane,
            2,
            Fourcc::Nv12 as u32,
            0,
            640,
            480
        ));
        assert!(!dmabuf_layout_admitted(
            &multiplane,
            1,
            Fourcc::Nv12 as u32,
            0,
            640,
            480
        ));
        assert!(!dmabuf_layout_admitted(
            &layouts,
            1,
            Fourcc::Argb8888 as u32,
            0,
            640,
            480
        ));
        assert!(!dmabuf_layout_admitted(
            &layouts,
            1,
            Fourcc::Xrgb8888 as u32,
            0,
            0,
            480
        ));
        assert!(!dmabuf_layout_admitted(
            &layouts,
            1,
            Fourcc::Xrgb8888 as u32,
            0,
            -1,
            480
        ));
        assert!(!dmabuf_layout_admitted(
            &layouts,
            1,
            Fourcc::Xrgb8888 as u32,
            0,
            1921,
            1080
        ));
        assert!(!dmabuf_layout_admitted(
            &layouts,
            1,
            Fourcc::Xrgb8888 as u32,
            0,
            1920,
            1081
        ));
        assert!(!dmabuf_layout_admitted(
            &layouts,
            1,
            Fourcc::Xrgb8888 as u32,
            0,
            MAX_SIDE.saturating_add(1),
            480
        ));
    }
}

#[cfg(test)]
mod popup_geometry_tests {
    use super::{
        PopupParent, PositionerState, checked_point_add, checked_popup_geometry,
        constrained_popup_geometry, dnd_icon_position, popup_descends_from, resolve_popup_offsets,
    };
    use smithay::{
        reexports::wayland_protocols::xdg::shell::server::xdg_positioner, utils::Rectangle,
    };

    #[test]
    fn positioner_arithmetic_is_checked_before_smithay_geometry() {
        let mut positioner = PositionerState {
            rect_size: (32, 24).into(),
            anchor_rect: smithay::utils::Rectangle::new((i32::MAX - 4, 10).into(), (16, 16).into()),
            anchor_edges: xdg_positioner::Anchor::Right,
            gravity: xdg_positioner::Gravity::Bottom,
            ..PositionerState::default()
        };
        assert!(checked_popup_geometry(&positioner).is_none());

        positioner.anchor_rect =
            smithay::utils::Rectangle::new((10, i32::MIN + 4).into(), (16, 16).into());
        positioner.anchor_edges = xdg_positioner::Anchor::Bottom;
        positioner.gravity = xdg_positioner::Gravity::Top;
        assert!(checked_popup_geometry(&positioner).is_none());
    }

    #[test]
    fn positioner_geometry_matches_smithay_for_normal_values() {
        let positioner = PositionerState {
            rect_size: (80, 40).into(),
            anchor_rect: smithay::utils::Rectangle::new((10, 20).into(), (1, 1).into()),
            anchor_edges: xdg_positioner::Anchor::TopLeft,
            gravity: xdg_positioner::Gravity::BottomRight,
            offset: (3, 4).into(),
            ..PositionerState::default()
        };
        assert_eq!(
            checked_popup_geometry(&positioner),
            Some(positioner.get_geometry())
        );
    }

    #[test]
    fn popup_constraints_flip_before_the_output_edge() {
        let positioner = PositionerState {
            rect_size: (100, 40).into(),
            anchor_rect: Rectangle::new((180, 10).into(), (1, 1).into()),
            anchor_edges: xdg_positioner::Anchor::Right,
            gravity: xdg_positioner::Gravity::Right,
            constraint_adjustment: xdg_positioner::ConstraintAdjustment::FlipX,
            ..PositionerState::default()
        };
        let target = Rectangle::new((0, 0).into(), (200, 100).into());

        assert_eq!(
            constrained_popup_geometry(positioner, target),
            Some(Rectangle::new((80, -10).into(), (100, 40).into()))
        );
    }

    #[test]
    fn popup_constraints_slide_when_flip_is_not_requested() {
        let positioner = PositionerState {
            rect_size: (100, 40).into(),
            anchor_rect: Rectangle::new((180, 10).into(), (1, 1).into()),
            anchor_edges: xdg_positioner::Anchor::Right,
            gravity: xdg_positioner::Gravity::Right,
            constraint_adjustment: xdg_positioner::ConstraintAdjustment::SlideX,
            ..PositionerState::default()
        };
        let target = Rectangle::new((0, 0).into(), (200, 100).into());

        assert_eq!(
            constrained_popup_geometry(positioner, target),
            Some(Rectangle::new((100, -10).into(), (100, 40).into()))
        );
    }

    #[test]
    fn nested_popup_offsets_follow_parent_repositioning() {
        let parents = [
            PopupParent::Root,
            PopupParent::Popup(0),
            PopupParent::Popup(1),
        ];
        let relative = [(100, 40), (12, 8), (-3, 5)];

        assert_eq!(
            resolve_popup_offsets(&parents, &relative),
            Some(vec![(100, 40), (112, 48), (109, 53)])
        );
    }

    #[test]
    fn malformed_popup_parent_graph_fails_closed() {
        let cycle = [PopupParent::Popup(1), PopupParent::Popup(0)];
        assert!(resolve_popup_offsets(&cycle, &[(1, 2), (3, 4)]).is_none());

        let missing = [PopupParent::Missing];
        assert!(resolve_popup_offsets(&missing, &[(1, 2)]).is_none());
    }

    #[test]
    fn popup_offset_arithmetic_saturates_at_coordinate_limits() {
        let parents = [PopupParent::Root, PopupParent::Popup(0)];
        let relative = [(i32::MAX, i32::MIN), (1, -1)];
        assert_eq!(
            resolve_popup_offsets(&parents, &relative),
            Some(vec![(i32::MAX, i32::MIN), (i32::MAX, i32::MIN)])
        );
    }

    #[test]
    fn popup_subtree_lookup_fails_closed_for_malformed_graphs() {
        let parents = [
            PopupParent::Root,
            PopupParent::Popup(0),
            PopupParent::Popup(1),
        ];
        assert_eq!(popup_descends_from(&parents, 2, 0), Some(true));
        assert_eq!(popup_descends_from(&parents, 0, 2), Some(false));

        let cycle = [
            PopupParent::Popup(1),
            PopupParent::Popup(0),
            PopupParent::Root,
        ];
        assert_eq!(popup_descends_from(&cycle, 0, 1), Some(true));
        assert_eq!(popup_descends_from(&cycle, 0, 0), Some(true));
        assert_eq!(popup_descends_from(&cycle, 0, 2), None);
    }

    #[test]
    fn input_method_origin_arithmetic_fails_closed_on_overflow() {
        assert_eq!(checked_point_add((12, -4), (8, 9)), Some((20, 5)));
        assert_eq!(checked_point_add((i32::MAX, 0), (1, 0)), None);
        assert_eq!(checked_point_add((0, i32::MIN), (0, -1)), None);
    }

    #[test]
    fn dnd_icon_position_uses_checked_pointer_offset_arithmetic() {
        assert_eq!(dnd_icon_position((320, 240), (-12, -8)), Some((308, 232)));
        assert_eq!(
            dnd_icon_position((i32::MAX, 0), (1, 0)),
            None,
            "a hostile offset must not wrap the icon to the opposite edge"
        );
    }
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
    /// The source of the active client drag, when it supplied one. Its
    /// liveness is checked at the event-loop boundary because Smithay's
    /// generic DnD callback does not expose source-destruction cancellation.
    dnd_source: Option<WlDataSource>,
    /// Room for reading rows that are not packed, kept between reads.
    scratch: Vec<u8>,
    /// The last lending's number.
    next_lend: u64,
    /// SHM picture storage retained by Floor or lent to Live.
    shm: ShmBudget,
    /// Conservative byte accounting for imported DMA-BUF objects.
    gpu_budget: GpuBudget,
    /// SHM pictures currently owned by Live, keyed by server-issued lend.
    lent_pictures: HashMap<u64, LentPicture>,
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
    /// XWayland, once Live asked for it and it could start.
    xwayland: Option<Xwayland>,
    /// Starting it was tried (once).
    xwayland_tried: bool,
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
    /// Frame callbacks captured when a complete tree snapshot is emitted.
    /// They are answered with that snapshot, not with callbacks added while
    /// Live is still consuming it.
    surface_frame_callbacks: HashMap<(WindowId, u64), Vec<WlCallback>>,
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
    let mut event_loop: EventLoop<'static, Data> =
        EventLoop::try_new().map_err(|e| fail("event loop", e))?;
    let mut display: Display<ServerState> = Display::new().map_err(|e| fail("display", e))?;
    let dh = display.handle();
    let handle = event_loop.handle();
    let state = ServerState::new(&dh, &options, out, event_loop.get_signal(), handle.clone());

    let socket = if options.listen {
        let socket = ListeningSocketSource::new_auto().map_err(|e| fail("wayland socket", e))?;
        let name = socket.socket_name().to_string_lossy().into_owned();
        handle
            .insert_source(socket, |stream, (), data: &mut Data| {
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
    handle
        .insert_source(channel, |event, (), data: &mut Data| match event {
            ChannelEvent::Msg(message) => data.state.handle(message),
            ChannelEvent::Closed => data.state.signal.stop(),
        })
        .map_err(|e| fail("message source", e))?;

    let mut data = Data { state, display };
    let _ = ready.send(Ok(socket));
    event_loop
        .run(None, &mut data, |data| {
            if let Err(e) = data.display.flush_clients() {
                tracing::debug!("floor server: flush: {e}");
            }
            data.state.popup_manager.cleanup();
            data.state.flush_surface_frames();
            data.state.prune_input_method_popups();
            data.state.prune_dnd_icons();
            data.state.tell_gone();
            // A client may have destroyed its constraint.
            data.state.update_constraint();
            data.state.reopen_if_due();
            data.state.prune_devices();
        })
        .map_err(|e| fail("event loop", e))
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

/// Snapshot the current painter-order tree and accumulate each surface's
/// location in root-surface logical coordinates. Called only outside commit
/// callbacks, after dispatch has released Smithay's tree locks. Smithay's
/// ordered traversal includes the parent sentinel, so children placed below
/// the parent remain below it in the detached frame.
fn tree_exceeds_snapshot_budget(surface: &WlSurface) -> Option<(usize, usize)> {
    // `with_surface_tree_upward` preserves the parent sentinel's stacking
    // position, but its implementation recursively descends the client tree.
    // Walk the public child lists iteratively first so an untrusted client
    // cannot turn that convenience helper into a stack overflow.
    let mut pending = vec![(surface.clone(), 0usize)];
    let mut seen = 0usize;
    while let Some((surface, depth)) = pending.pop() {
        if seen >= MAX_SURFACE_TREE_NODES {
            return Some((seen.saturating_add(1), depth));
        }
        if depth > MAX_SURFACE_TREE_DEPTH {
            return Some((seen, depth));
        }
        seen += 1;
        let children = get_children(&surface);
        if depth == MAX_SURFACE_TREE_DEPTH && !children.is_empty() {
            return Some((seen, depth.saturating_add(1)));
        }
        if seen
            .saturating_add(pending.len())
            .saturating_add(children.len())
            > MAX_SURFACE_TREE_NODES
        {
            return Some((
                seen.saturating_add(pending.len())
                    .saturating_add(children.len()),
                depth,
            ));
        }
        pending.extend(children.into_iter().rev().map(|child| (child, depth + 1)));
    }
    None
}

/// Visit a surface tree without entering Smithay's recursive traversal
/// helpers. The return value is false when the bounded walk could not visit
/// the whole tree.
fn walk_surface_tree_bounded(root: &WlSurface, mut visit: impl FnMut(&WlSurface)) -> bool {
    let mut pending = vec![root.clone()];
    let mut seen = 0usize;
    while let Some(surface) = pending.pop() {
        if seen >= MAX_SURFACE_TREE_NODES {
            return false;
        }
        seen += 1;
        visit(&surface);
        let children = get_children(&surface);
        if seen
            .saturating_add(pending.len())
            .saturating_add(children.len())
            > MAX_SURFACE_TREE_NODES
        {
            return false;
        }
        pending.extend(children.into_iter().rev());
    }
    true
}

/// Return whether Smithay's recursive effective-sync lookup would exceed the
/// safe parent-chain depth. Keep this check separate from the snapshot walk:
/// commits consult effective sync before a frame can be scheduled.
fn surface_parent_chain_exceeds_depth(surface: &WlSurface) -> bool {
    let mut current = surface.clone();
    let mut depth = 0usize;
    while let Some(parent) = get_parent(&current) {
        depth += 1;
        if depth > MAX_SURFACE_TREE_DEPTH {
            return true;
        }
        current = parent;
    }
    false
}

fn collect_surface_tree(
    surface: &WlSurface,
    offset: (i32, i32),
    tree: &mut Vec<(WlSurface, (i32, i32))>,
) {
    if let Some((nodes, depth)) = tree_exceeds_snapshot_budget(surface) {
        tracing::warn!(
            limit = MAX_SURFACE_TREE_NODES,
            depth_limit = MAX_SURFACE_TREE_DEPTH,
            observed_nodes = nodes,
            observed_depth = depth,
            "floor: surface tree snapshot rejected before recursive traversal"
        );
        // Keep the root visible and preserve the root's ownership path. The
        // oversized descendants remain client-owned and are not lent into an
        // incomplete frame.
        tree.push((surface.clone(), offset));
        return;
    }
    let mut ordered = Vec::new();
    let seen = std::cell::Cell::new(0usize);
    let truncated = std::cell::Cell::new(false);
    with_surface_tree_upward(
        surface,
        (),
        |_surface, _states, _| {
            if seen.get() >= MAX_SURFACE_TREE_NODES {
                truncated.set(true);
                TraversalAction::Break
            } else {
                TraversalAction::DoChildren(())
            }
        },
        |surface, _states, _| {
            if seen.get() < MAX_SURFACE_TREE_NODES {
                ordered.push(surface.clone());
                seen.set(seen.get() + 1);
            } else {
                truncated.set(true);
            }
        },
        |_surface, _states, _| true,
    );
    let root_id = surface.id();
    let mut offset_chain_truncated = false;
    for surface in ordered {
        // Painter order is not topology order: a child placed below its
        // parent may be visited first. Resolve coordinates from the parent
        // chain instead of relying on an earlier traversal callback having
        // populated a cache entry for the parent.
        let mut chain = Vec::new();
        let mut current = surface.clone();
        let mut depth = 0;
        while current.id() != root_id && depth < MAX_SURFACE_TREE_NODES {
            let Some(parent) = get_parent(&current) else {
                break;
            };
            let location = with_states(&current, |states| {
                states
                    .cached_state
                    .get::<SubsurfaceCachedState>()
                    .current()
                    .location
            });
            chain.push(location);
            current = parent;
            depth += 1;
        }
        if current.id() != root_id && depth == MAX_SURFACE_TREE_NODES {
            offset_chain_truncated = true;
        }
        let at = chain.iter().rev().fold(offset, |at, location| {
            (
                at.0.saturating_add(location.x),
                at.1.saturating_add(location.y),
            )
        });
        tree.push((surface, at));
    }
    if truncated.get() {
        tracing::warn!(
            limit = MAX_SURFACE_TREE_NODES,
            "floor: surface tree snapshot truncated"
        );
    }
    if offset_chain_truncated {
        tracing::warn!(
            limit = MAX_SURFACE_TREE_NODES,
            "floor: surface offset chain truncated"
        );
    }
}

/// Add the XDG popups owned by a toplevel to its frame snapshot. Popups are
/// separate shell roles rather than subsurfaces, so Smithay's surface-tree
/// traversal intentionally does not visit them.
fn collect_popups(window: &Window, tree: &mut Vec<(WlSurface, (i32, i32))>) {
    let room = MAX_SURFACE_TREE_NODES.saturating_sub(tree.len());
    let mut mapped = window
        .popups
        .iter()
        .filter(|popup| popup.surface.alive() && popup.mapped);
    tree.extend(
        mapped
            .by_ref()
            .take(room)
            .map(|popup| (popup.surface.wl_surface().clone(), popup.offset)),
    );
    if mapped.next().is_some() {
        tracing::warn!(
            limit = MAX_SURFACE_TREE_NODES,
            "floor: popup snapshot truncated"
        );
    }
}

/// The buffer a surface's last commit attached, taken so it is handled
/// once, and the damage of the commits since, in buffer pixels (all of
/// the buffer when the client gave none, or gave it in surface pixels
/// through a viewport). The damage is taken every time: it piles up
/// otherwise.
fn take_commit(surface: &WlSurface) -> (Option<BufferAssignment>, Area) {
    with_states(surface, commit_of)
}

/// [`take_commit`], from a surface's states.
fn commit_of(states: &SurfaceData) -> (Option<BufferAssignment>, Area) {
    {
        let viewport = states
            .cached_state
            .get::<ViewportCachedState>()
            .current()
            .size()
            .is_some();
        let mut attributes = states.cached_state.get::<SurfaceAttributes>();
        let current = attributes.current();
        // Keep the frame callbacks bounded.
        let extra = current.frame_callbacks.len().saturating_sub(MAX_CALLBACKS);
        for callback in current.frame_callbacks.drain(..extra) {
            callback.done(0);
        }
        let scale = i64::from(current.buffer_scale.clamp(1, 8));
        let damage = std::mem::take(&mut current.damage);
        let all = Area::whole(u32::MAX, u32::MAX);
        let area = if damage.is_empty() {
            all
        } else {
            damage.iter().fold(Area::EMPTY, |area, d| {
                let (x, y, w, h) = match d {
                    Damage::Buffer(r) => (
                        i64::from(r.loc.x),
                        i64::from(r.loc.y),
                        i64::from(r.size.w),
                        i64::from(r.size.h),
                    ),
                    Damage::Surface(_) if viewport => return all,
                    Damage::Surface(r) => (
                        i64::from(r.loc.x) * scale,
                        i64::from(r.loc.y) * scale,
                        i64::from(r.size.w) * scale,
                        i64::from(r.size.h) * scale,
                    ),
                };
                area.union(Area::clipped(x, y, w, h, u32::MAX, u32::MAX))
            })
        };
        (current.buffer.take(), area)
    }
}

/// The release point of the commit a surface's states last applied,
/// taken so it is handled once (and so Smithay does not signal it when
/// the next commit with points is applied, or the surface is destroyed).
fn release_of(states: &SurfaceData) -> Option<DrmSyncPoint> {
    let mut cached = states.cached_state.get::<DrmSyncobjCachedState>();
    let current = cached.current();
    current.acquire_point = None;
    current.release_point.take()
}

/// Signal `point`: the client may use its buffer again.
fn signal(point: Option<DrmSyncPoint>) {
    if let Some(point) = point
        && let Err(e) = point.signal()
    {
        tracing::debug!("floor server: cannot signal a release point: {e}");
    }
}

/// Open the device file of `dev` (a `dev_t`) in `/dev/dri` to read and
/// write.
fn open_device(dev: u64) -> std::io::Result<File> {
    for entry in std::fs::read_dir("/dev/dri")? {
        let Ok(entry) = entry else {
            continue;
        };
        let path = entry.path();
        let Ok(meta) = std::fs::metadata(&path) else {
            continue;
        };
        if !meta.file_type().is_char_device() || meta.rdev() != dev {
            continue;
        }
        let file = OpenOptions::new().read(true).write(true).open(&path)?;
        // The same device still (not replaced since it was looked at).
        let meta = file.metadata()?;
        if meta.file_type().is_char_device() && meta.rdev() == dev {
            return Ok(file);
        }
    }
    Err(std::io::Error::new(
        std::io::ErrorKind::NotFound,
        "no device in /dev/dri has that number",
    ))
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

impl View {
    fn layout(self) -> SurfaceLayout {
        SurfaceLayout {
            crop: Area {
                x: self.crop.x,
                y: self.crop.y,
                width: self.crop.width,
                height: self.crop.height,
            },
            logical: self.logical,
            opaque: self.opaque,
        }
    }
}

fn fallback_layout() -> SurfaceLayout {
    SurfaceLayout {
        crop: Area::EMPTY,
        logical: (1, 1),
        opaque: false,
    }
}

fn layout_of(content: &PartState) -> SurfaceLayout {
    content.view.map_or_else(fallback_layout, View::layout)
}

/// How `buffer`, committed on `surface`, is shown: its buffer scale and
/// viewport (`wp_viewporter`: a source rectangle, a destination size) make
/// the surface's logical size; the window geometry, in logical pixels,
/// is the part shown.
fn view_of(surface: &WlSurface, buffer: &WlBuffer) -> Option<View> {
    let layout = shm::layout(buffer)?;
    view_at(surface, (layout.width, layout.height), layout.opaque())
}

/// How a `size` buffer committed on `surface` is shown (see [`view_of`]).
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn view_at(surface: &WlSurface, size: (i32, i32), opaque: bool) -> Option<View> {
    let (geometry, scale, viewport) = with_states(surface, |states| {
        let geometry = states
            .cached_state
            .get::<SurfaceCachedState>()
            .current()
            .geometry;
        let scale = states
            .cached_state
            .get::<SurfaceAttributes>()
            .current()
            .buffer_scale;
        let viewport = *states.cached_state.get::<ViewportCachedState>().current();
        (geometry, scale.clamp(1, 8), viewport)
    });
    let s = f64::from(scale);
    let (bw, bh) = (f64::from(size.0), f64::from(size.1));
    // The source, in buffer pixels.
    let (sx, sy, sw, sh) = match viewport.src {
        Some(r) => (r.loc.x * s, r.loc.y * s, r.size.w * s, r.size.h * s),
        None => (0.0, 0.0, bw, bh),
    };
    // The surface, in logical pixels.
    let (lw, lh) = match (viewport.dst, viewport.src) {
        (Some(d), _) => (f64::from(d.w), f64::from(d.h)),
        (None, Some(r)) => (r.size.w, r.size.h),
        (None, None) => (bw / s, bh / s),
    };
    let ok = |v: f64| v.is_finite() && v > 0.0;
    if !(ok(lw) && ok(lh) && ok(sw) && ok(sh)) {
        return None;
    }
    // Buffer pixels per logical pixel.
    let (rx, ry) = (sw / lw, sh / lh);
    let (gx, gy, gw, gh) = match geometry {
        Some(g) => (
            f64::from(g.loc.x),
            f64::from(g.loc.y),
            f64::from(g.size.w),
            f64::from(g.size.h),
        ),
        None => (0.0, 0.0, lw, lh),
    };
    let px = |v: f64| v.round().clamp(-1e9, 1e9) as i32;
    let crop = crop_of(
        size,
        Some((px(sx + gx * rx), px(sy + gy * ry), px(gw * rx), px(gh * ry))),
    )?;
    let logical = |v: u32, r: f64| ((f64::from(v) / r).round() as u32).max(1);
    Some(View {
        crop,
        logical: (logical(crop.width, rx), logical(crop.height, ry)),
        offset: (px(gx), px(gy)),
        opaque,
        buffer_size: size,
    })
}

fn set(states: &mut smithay::wayland::shell::xdg::ToplevelStateSet, s: ToplevelState, on: bool) {
    if on {
        states.set(s);
    } else {
        states.unset(s);
    }
}

fn clamp_size(v: u32) -> i32 {
    i32::try_from(v.clamp(1, 32_768)).unwrap_or(1)
}

/// Return callback generations that cannot still be presented once an output
/// reports `shown`. A report for generation B supersedes A, but never a
/// generation queued after B; this is the ordering rule that prevents a
/// delayed A/B submission from acknowledging B for A.
fn superseded_presentation_generations<T>(batches: &BTreeMap<u64, T>, shown: u64) -> Vec<u64> {
    batches
        .range(..=shown)
        .map(|(&generation, _)| generation)
        .collect()
}

/// Add callbacks to a content generation without losing callbacks already
/// captured for a resend of that generation. Returns the batch evicted by the
/// bounded ledger, if any.
fn insert_presentation_batch<T>(
    batches: &mut BTreeMap<u64, Vec<T>>,
    generation: u64,
    callbacks: Vec<T>,
    limit: usize,
) -> Option<Vec<T>> {
    if limit == 0 {
        return Some(callbacks);
    }
    if let Some(existing) = batches.get_mut(&generation) {
        existing.extend(callbacks);
        return None;
    }
    let evicted = (batches.len() >= limit)
        .then(|| batches.pop_first().map(|(_, callbacks)| callbacks))
        .flatten();
    batches.insert(generation, callbacks);
    evicted
}

impl ServerState {
    fn new(
        dh: &DisplayHandle,
        options: &ServerOptions,
        out: Outbox,
        signal: LoopSignal,
        handle: LoopHandle<'static, Data>,
    ) -> Self {
        let mut seat_state = SeatState::new();
        let mut seat = seat_state.new_wl_seat(dh, "livspeil");
        // The keymap comes from the XKB_DEFAULT_* environment, else xkb's
        // default (us).
        if let Err(e) = seat.add_keyboard(XkbConfig::default(), 600, 25) {
            tracing::error!("floor server: keyboard unavailable: {e}");
        }
        seat.add_pointer();

        let output = Output::new(
            "livspeil-0".into(),
            PhysicalProperties {
                size: (0, 0).into(),
                subpixel: Subpixel::Unknown,
                make: "Livspeil".into(),
                model: "Live".into(),
            },
        );
        let output_manager = OutputManagerState::new_with_xdg_output::<ServerState>(dh);
        let layer_shell = WlrLayerShellState::new::<ServerState>(dh);
        if !options.layer_shell {
            dh.disable_global::<ServerState>(layer_shell.shell_global());
        }
        output.create_global::<ServerState>(dh);
        let mut state = ServerState {
            dh: dh.clone(),
            start: Instant::now(),
            compositor: CompositorState::new::<ServerState>(dh),
            xdg_shell: XdgShellState::new::<ServerState>(dh),
            layer_shell,
            _decoration: XdgDecorationState::new::<ServerState>(dh),
            activation: XdgActivationState::new::<ServerState>(dh),
            data_device: DataDeviceState::new::<ServerState>(dh),
            primary_selection: PrimarySelectionState::new::<ServerState>(dh),
            seat_state,
            seat,
            output,
            _output_manager: output_manager,
            scale: 1.0,
            output_size: (1, 1),
            paused: false,
            _fractional: FractionalScaleManagerState::new::<ServerState>(dh),
            _viewporter: ViewporterState::new::<ServerState>(dh),
            _fifo: FifoManagerState::new::<ServerState>(dh),
            _text_input: options
                .text_input
                .then(|| TextInputManagerState::new::<ServerState>(dh)),
            _input_method: options
                .text_input
                .then(|| InputMethodManagerState::new::<ServerState, _>(dh, |_client| true)),
            _presentation: options
                .presentation
                .then(|| PresentationState::new::<ServerState>(dh, 1)),
            _constraints: PointerConstraintsState::new::<ServerState>(dh),
            _relative: RelativePointerManagerState::new::<ServerState>(dh),
            constraint: None,
            desired_keyboard_focus: None,
            popup_manager: PopupManager::default(),
            popup_grab: None,
            last_pointer_press: None,
            pointer_position: (0, 0),
            dnd_source: None,
            scratch: Vec::new(),
            next_lend: 0,
            shm: ShmBudget::default(),
            gpu_budget: GpuBudget::default(),
            lent_pictures: HashMap::new(),
            dmabuf: DmabufState::new(),
            dmabuf_global: None,
            layouts: HashMap::new(),
            gpu: HashMap::new(),
            gpu_ids: HashMap::new(),
            gpu_sent: HashSet::new(),
            next_gpu: 0,
            syncobj: None,
            syncobj_tried: false,
            waits: HashMap::new(),
            next_wait: 0,
            applying: None,
            xwayland: None,
            xwayland_tried: false,
            xwayland_shell: XWaylandShellState::new::<ServerState>(dh),
            unpaired: HashMap::new(),
            handle,
            windows: Vec::new(),
            next_window: 1,
            next_client: 1,
            gone: Gone::default(),
            out,
            signal,
            surface_parts: HashMap::new(),
            surfaces: HashMap::new(),
            next_surface_part: 1,
            next_surface_frame: 1,
            pending_surface_frames: HashSet::new(),
            surface_tree_signatures: HashMap::new(),
            surface_frame_callbacks: HashMap::new(),
            presentation_callbacks: HashMap::new(),
        };
        // Our own wl_shm (see `shm`), version 1.
        dh.create_global::<ServerState, smithay::reexports::wayland_server::protocol::wl_shm::WlShm, ()>(1, ());
        state.set_output(options.output.0, options.output.1, options.scale);
        state
    }

    fn time(&self) -> u32 {
        u32::try_from(self.start.elapsed().as_millis() % u128::from(u32::MAX)).unwrap_or(0)
    }

    fn allocate_picture(&mut self, client: ClientKey, width: u32, height: u32) -> Option<Picture> {
        let bytes = (width as usize)
            .checked_mul(height as usize)?
            .checked_mul(4)?;
        if !self.shm.reserve(client, bytes) {
            return None;
        }
        match Picture::try_new(width, height) {
            Ok(picture) => Some(picture),
            Err(_) => {
                self.shm.release(client, bytes);
                None
            }
        }
    }

    fn release_picture(&mut self, client: ClientKey, bytes: usize) {
        self.shm.release(client, bytes);
    }

    fn remember_lent_picture(
        &mut self,
        lend: u64,
        client: ClientKey,
        window: WindowId,
        part: SurfacePartId,
        bytes: usize,
    ) {
        self.lent_pictures.insert(
            lend,
            LentPicture {
                client,
                window,
                part,
                bytes,
            },
        );
    }

    fn accept_lent_picture(&mut self, lend: u64, window: WindowId, part: SurfacePartId) -> bool {
        self.lent_pictures
            .get(&lend)
            .is_some_and(|lent| lent.window == window && lent.part == part)
            && self.lent_pictures.remove(&lend).is_some()
    }

    fn release_lent_picture(&mut self, lend: u64, window: WindowId, part: SurfacePartId) {
        let Some(lent) = self.lent_pictures.get(&lend).copied() else {
            return;
        };
        if lent.window == window && lent.part == part {
            self.lent_pictures.remove(&lend);
            self.release_picture(lent.client, lent.bytes);
        }
    }

    fn release_lent_picture_for_window(&mut self, lend: u64, window: WindowId) {
        let Some(lent) = self.lent_pictures.get(&lend).copied() else {
            return;
        };
        if lent.window == window {
            self.lent_pictures.remove(&lend);
            self.release_picture(lent.client, lent.bytes);
        }
    }

    fn release_retained_pictures(&mut self, client: ClientKey, bytes: usize) {
        self.release_picture(client, bytes);
    }

    /// The output is `width` by `height` logical pixels at `scale`.
    #[allow(clippy::cast_possible_truncation)]
    fn set_output(&mut self, width: i32, height: i32, scale: f64) {
        self.output_size = (width.clamp(1, 32_768), height.clamp(1, 32_768));
        let scale = if scale.is_finite() {
            scale.clamp(0.25, 8.0)
        } else {
            1.0
        };
        // A mode is in pixels.
        let px = |v: i32| (f64::from(v.clamp(1, 32_768)) * scale).round() as i32;
        let mode = OutputMode {
            size: (px(width), px(height)).into(),
            refresh: 60_000,
        };
        self.output.change_current_state(
            Some(mode),
            Some(Transform::Normal),
            Some(Scale::Fractional(scale)),
            Some((0, 0).into()),
        );
        self.output.set_preferred(mode);
        if (scale - self.scale).abs() > f64::EPSILON {
            self.scale = scale;
            // X11 windows draw at XWayland's scale (1).
            let surfaces: Vec<WlSurface> = self
                .windows
                .iter()
                .filter_map(|w| w.toplevel().map(|t| t.wl_surface().clone()))
                .collect();
            for surface in &surfaces {
                self.send_scale(surface);
            }
        }
        self.arrange_layers();
        let popup_windows: Vec<usize> = self
            .windows
            .iter()
            .enumerate()
            .filter_map(|(index, window)| (!window.popups.is_empty()).then_some(index))
            .collect();
        for index in popup_windows {
            self.reconstrain_popups(index);
        }
        self.reposition_input_method_popups();
    }

    /// Tell `surface` the scale to draw at: the integer one it may use
    /// (`wl_surface.preferred_buffer_scale`) and the exact one
    /// (`wp_fractional_scale_v1`), drawn with a viewport.
    #[allow(clippy::cast_possible_truncation)]
    fn send_scale(&self, surface: &WlSurface) {
        let scale = self.scale;
        with_states(surface, |states| {
            send_surface_state(surface, states, scale.ceil() as i32, Transform::Normal);
            with_fractional_scale(states, |fs| fs.set_preferred_scale(scale));
        });
    }

    fn add_client(&mut self, stream: UnixStream) {
        let key = ClientKey(self.next_client);
        self.next_client += 1;
        let data = Arc::new(ClientState {
            compositor: CompositorClientState::default(),
            key,
            gone: self.gone.clone(),
        });
        if let Err(e) = self.dh.insert_client(stream, data) {
            tracing::warn!("floor server: client refused: {e}");
        }
    }

    /// Tell Live of clients that disconnected; their windows were closed
    /// while their objects were cleaned up.
    fn tell_gone(&mut self) {
        let gone = match self.gone.lock() {
            Ok(mut gone) => std::mem::take(&mut *gone),
            Err(_) => return,
        };
        if !gone.is_empty()
            && let Some(syncobj) = self.syncobj.as_mut()
            && syncobj.any
        {
            // Its timelines' handles go with the file they are on.
            syncobj.due = true;
        }
        for key in gone {
            // Commits of its that wait on an acquire point never will:
            // their sources go (its timelines may never be signalled).
            self.drop_waits(|w| w.client == key);
            // A window whose destruction was not reported still closes.
            let ids: Vec<WindowId> = self
                .windows
                .iter()
                .filter(|w| w.client == key)
                .map(|w| w.id)
                .collect();
            let retained = self
                .windows
                .iter()
                .filter(|w| w.client == key)
                .map(Window::retained_picture_bytes)
                .sum();
            self.release_retained_pictures(key, retained);
            self.release_gpu_client(key);
            self.windows.retain(|w| w.client != key);
            for id in ids {
                self.forget_surface_frame_state(id);
                self.out.send(FromFloor::Closed(id));
            }
            self.out.send(FromFloor::Disconnected(key));
        }
    }

    /// Drop imported DMA-BUF bookkeeping when a client disappears before its
    /// buffer-destroy requests are dispatched. The server-owned GPU state is
    /// not allowed to keep a dead client's byte budget or explicit-sync
    /// release points alive indefinitely.
    fn release_gpu_client(&mut self, client: ClientKey) {
        let ids: Vec<u64> = self
            .gpu
            .iter()
            .filter_map(|(&id, gpu)| (gpu.client == client).then_some(id))
            .collect();
        for id in ids {
            let Some(gpu) = self.gpu.remove(&id) else {
                continue;
            };
            let GpuState {
                client,
                bytes,
                held,
                ..
            } = gpu;
            for held in held {
                signal(held.release);
            }
            self.gpu_budget.release(client, bytes);
            self.gpu_ids.retain(|_, mapped| *mapped != id);
            self.gpu_sent.remove(&id);
            self.out.send(FromFloor::Forget(id));
        }
    }

    /// Forget deferred surface-frame bookkeeping after a window is gone.
    ///
    /// Surface destruction normally removes the corresponding compositor
    /// objects first, but the frame ledgers are server-owned and keyed by
    /// `WindowId`. Clearing both sets here keeps client churn from retaining
    /// one signature or pending id per historical window.
    fn forget_surface_frame_state(&mut self, window: WindowId) {
        self.pending_surface_frames.remove(&window);
        self.surface_tree_signatures.remove(&window);
        self.surface_frame_callbacks
            .retain(|(callback_window, _), _| *callback_window != window);
        if let Some(batches) = self.presentation_callbacks.remove(&window) {
            for (_, callbacks) in batches {
                for callback in callbacks {
                    callback.discarded();
                }
            }
        }
    }

    fn client_key(&self, surface: &WlSurface) -> Option<ClientKey> {
        let client = self.dh.get_client(surface.id()).ok()?;
        client
            .get_data::<ClientState>()
            .map(|c| c.key)
            .or_else(|| x11::xwayland_key(&client))
    }

    /// Whether `surface`'s client was cut off (a protocol error) and is
    /// waiting to be cleaned up.
    fn cut_off(&self, surface: &WlSurface) -> bool {
        let Some(key) = self.client_key(surface) else {
            return true;
        };
        self.gone.lock().is_ok_and(|gone| gone.contains(&key))
    }

    fn index_of(&self, surface: &WlSurface) -> Option<usize> {
        self.windows.iter().position(|w| w.is(surface))
    }

    /// Return the stable identity of `surface`, allocating it once if this
    /// is the first time the compositor has seen the surface.
    fn surface_part_id(&mut self, surface: &WlSurface) -> SurfacePartId {
        let object = surface.id();
        if let Some(&id) = self.surface_parts.get(&object) {
            return id;
        }
        let id = SurfacePartId(self.next_surface_part);
        self.next_surface_part = self.next_surface_part.saturating_add(1).max(1);
        self.surface_parts.insert(object, id);
        id
    }

    fn ensure_child_part(&mut self, index: usize, surface: &WlSurface) -> SurfacePartId {
        let part = self.surface_part_id(surface);
        self.windows[index].child_content.entry(part).or_default();
        part
    }

    fn set_popup_mapped(&mut self, surface: &WlSurface, mapped: bool) {
        for window in &mut self.windows {
            if let Some(popup) = window
                .popups
                .iter_mut()
                .find(|popup| popup.surface.wl_surface() == surface)
            {
                popup.mapped = mapped;
                return;
            }
        }
    }

    fn window(&self, id: WindowId) -> Option<&Window> {
        self.windows.iter().find(|w| w.id == id)
    }

    /// Carry out a message from Live.
    fn handle(&mut self, message: ToFloor) {
        match message {
            ToFloor::Configure {
                window,
                size,
                activated,
                maximized,
                tiled,
                resizing,
                fullscreen,
            } => self.configure(
                window,
                size,
                (activated, maximized, resizing, fullscreen),
                tiled,
            ),
            ToFloor::Resend(window) => self.resend(window),
            ToFloor::Dmabuf {
                render_node,
                layouts,
            } => self.offer_dmabuf(render_node, layouts),
            ToFloor::Release { id, upto } => self.release_gpu(id, upto),
            ToFloor::Close(window) => match self.window(window).map(|w| &w.shell) {
                Some(Shell::Xdg(t)) => t.send_close(),
                // WM_DELETE_WINDOW, or destroyed when it does not take it.
                Some(Shell::X11(x)) => {
                    if let Err(e) = x.close() {
                        tracing::debug!("floor server: cannot close an X11 window: {e}");
                    }
                }
                Some(Shell::Layer(layer)) => layer.send_close(),
                Some(Shell::InputMethod(_)) | Some(Shell::DndIcon(_)) => {}
                None => {}
            },
            ToFloor::Position { window, x, y } => self.position(window, x, y),
            ToFloor::StartXwayland => self.start_xwayland(),
            ToFloor::KeyboardFocus { window, focused } => self.keyboard_focus(window, focused),
            ToFloor::PointerMotion { window, x, y } => self.pointer_motion(window, x, y),
            ToFloor::PointerPosition { x, y } => self.pointer_position(x, y),
            ToFloor::PointerLeave => self.pointer_leave(),
            ToFloor::RelativeMotion {
                dx,
                dy,
                unaccelerated,
            } => self.relative_motion(dx, dy, unaccelerated),
            ToFloor::PointerButton { button, pressed } => self.pointer_button(button, pressed),
            ToFloor::PointerAxis { x, y, steps } => self.pointer_axis(x, y, steps),
            ToFloor::Key {
                code,
                pressed,
                mods,
            } => self.key(code, pressed, mods),
            ToFloor::Modifiers(mods) => self.modifiers(mods),
            ToFloor::FrameDone { window, picture } => self.frame_done(window, picture),
            ToFloor::SurfaceFrameDone { window, frame } => self.frame_done_surface(window, frame),
            ToFloor::Presented {
                windows,
                time,
                sequence,
                refresh_mhz,
            } => self.presented(windows, time, sequence, refresh_mhz),
            ToFloor::Output {
                width,
                height,
                scale,
            } => self.set_output(width, height, scale),
            ToFloor::Pause => self.pause(),
            ToFloor::Resume => self.resume(),
            ToFloor::AddClient(stream) => self.add_client(stream),
            ToFloor::Shutdown => {
                self.shutdown_clients();
                self.signal.stop();
            }
        }
    }

    /// Disconnect protocol clients before stopping the event loop.
    ///
    /// A client can retain protocol objects after its socket is no longer
    /// readable. XWayland is especially sensitive to that distinction: its
    /// X11 WM connection and Wayland client must both be released before the
    /// X server process can honor `-terminate`. The server owns this
    /// boundary, so shutdown must not rely on Rust field-drop order alone.
    fn shutdown_clients(&mut self) {
        // Input grabs retain cloned surface handles independently of the
        // window list. Clear them before releasing X11 resources so a
        // focused or grabbed X11 window cannot keep its connection alive.
        self.dismiss_popup_grab();
        let serial = SERIALS.next_serial();
        if let Some(keyboard) = self.seat.get_keyboard()
            && keyboard.current_focus().is_some()
        {
            keyboard.set_focus(self, None, serial);
        }
        if let Some(pointer) = self.seat.get_pointer()
            && pointer.current_focus().is_some()
        {
            pointer.unset_grab(self, serial, self.time());
            let event = MotionEvent {
                location: pointer.current_location(),
                serial,
                time: self.time(),
            };
            pointer.motion(self, None, &event);
            pointer.frame(self);
        }

        let backend = self.dh.backend_handle();
        // Smithay's XWayland client data owns the child process and consumes
        // that child on disconnect. Do not also kill this client through the
        // generic path: the explicit private-process shutdown below is its
        // single lifetime boundary, avoiding a second disconnect callback
        // racing the first child take.
        let xwayland_client = self.xwayland.as_ref().map(Xwayland::client_id);
        let mut clients = Vec::new();
        backend.with_all_clients(|client| clients.push(client));
        for client in clients {
            if xwayland_client.as_ref() == Some(&client) {
                continue;
            }
            backend.kill_client(client, DisconnectReason::ConnectionClosed);
        }
        // X11Surface keeps a reference to the WM's X11 connection. Release
        // those windows before dropping XWayland itself, otherwise its
        // `-terminate` child can remain alive after the Wayland server has
        // already joined.
        self.windows.clear();
        self.unpaired.clear();
        // Drop the WM connection and XWayland's client handle while the
        // event loop is still alive. This makes private XWayland teardown
        // deterministic for repeated nested sessions and test probes.
        let display = self.xwayland.as_ref().map(|x| x.display);
        self.xwayland.take();
        if let Some(display) = display {
            x11::stop_private_xwayland(display);
        }
    }

    fn configure(
        &mut self,
        window: WindowId,
        size: (u32, u32),
        (activated, maximized, resizing, fullscreen): (bool, bool, bool, bool),
        tiled: Edges,
    ) {
        let Some(w) = self.window(window) else {
            return;
        };
        let toplevel = match &w.shell {
            Shell::Xdg(t) => t.clone(),
            Shell::X11(_) => {
                return self.configure_x11(window, size, (activated, maximized, fullscreen));
            }
            Shell::Layer(_) | Shell::InputMethod(_) | Shell::DndIcon(_) => return,
        };
        toplevel.with_pending_state(|s| {
            s.size = Some((clamp_size(size.0), clamp_size(size.1)).into());
            set(&mut s.states, ToplevelState::Activated, activated);
            set(&mut s.states, ToplevelState::Maximized, maximized);
            set(&mut s.states, ToplevelState::Fullscreen, fullscreen);
            set(&mut s.states, ToplevelState::Resizing, resizing);
            set(&mut s.states, ToplevelState::TiledLeft, tiled.left);
            set(&mut s.states, ToplevelState::TiledRight, tiled.right);
            set(&mut s.states, ToplevelState::TiledTop, tiled.top);
            set(&mut s.states, ToplevelState::TiledBottom, tiled.bottom);
        });
        if let Some(index) = self.windows.iter().position(|w| w.id == window) {
            self.send_configure(index);
        }
    }

    /// Send window `index` its pending state. A new size waits while the
    /// client has not answered the last configure (acked it and
    /// committed), [`ANSWER_WAIT`] at most: a client is never asked for
    /// sizes faster than it draws them, and always gets the last one.
    /// Other changes (focus, states) go at once.
    fn send_configure(&mut self, index: usize) {
        let w = &mut self.windows[index];
        let Some(toplevel) = w.toplevel().cloned() else {
            return;
        };
        if !toplevel.is_initial_configure_sent() {
            // The first goes when the client first commits.
            return;
        }
        let size = toplevel.with_pending_state(|s| s.size.map(|s| (s.w, s.h)));
        let resized = size.is_some() && size != w.sent_size;
        if resized && let Some((_, at)) = w.configured {
            let waited = at.elapsed();
            if waited < ANSWER_WAIT {
                w.waiting = true;
                if !w.timer {
                    w.timer = true;
                    let id = w.id;
                    let timer = Timer::from_duration(ANSWER_WAIT - waited);
                    let set = self.handle.insert_source(timer, move |_, (), data| {
                        data.state.answer_late(id);
                        TimeoutAction::Drop
                    });
                    if set.is_err() {
                        // No timer: it goes at once.
                        let w = &mut self.windows[index];
                        w.timer = false;
                        w.configured = None;
                        return self.send_configure(index);
                    }
                }
                return;
            }
        }
        let w = &mut self.windows[index];
        w.waiting = false;
        let sent = if std::mem::take(&mut w.force) {
            Some(toplevel.send_configure())
        } else {
            toplevel.send_pending_configure()
        };
        if let Some(serial) = sent {
            w.configured = Some((serial, Instant::now()));
            w.sent_size = size;
        }
    }

    /// The answer of window `id`'s client is late: send what waits.
    fn answer_late(&mut self, id: WindowId) {
        let Some(index) = self.windows.iter().position(|w| w.id == id) else {
            return;
        };
        let w = &mut self.windows[index];
        w.timer = false;
        if w.waiting {
            if w.configured
                .is_some_and(|(_, at)| at.elapsed() >= ANSWER_WAIT)
            {
                w.configured = None;
            }
            self.send_configure(index);
        }
    }

    /// The layer-shell surface that has an unconditional keyboard claim.
    ///
    /// The protocol only defines that claim for the upper two layers. Pick
    /// the newest matching surface deterministically when clients race to
    /// create more than one overlay (WindowId is monotonic).
    fn exclusive_layer(&self) -> Option<WindowId> {
        self.windows
            .iter()
            .filter(|window| {
                let Some(layer) = window.layer.as_ref() else {
                    return false;
                };
                if !window.mapped || !layer.active {
                    return false;
                }
                let Shell::Layer(surface) = &window.shell else {
                    return false;
                };
                matches!(layer.layer, WlrLayer::Top | WlrLayer::Overlay)
                    && Self::layer_cached_state(surface.wl_surface()).keyboard_interactivity
                        == KeyboardInteractivity::Exclusive
            })
            .max_by_key(|window| window.id)
            .map(|window| window.id)
    }

    /// Remove the pointer's current surface focus without changing Live's
    /// logical pointer position. This is the protocol-side half of a VT
    /// pause; the host can restore the logical cursor on resume without
    /// leaving a stale client hover or popup grab active.
    fn clear_pointer_focus(&mut self) {
        let Some(pointer) = self.seat.get_pointer() else {
            return;
        };
        let event = MotionEvent {
            location: pointer.current_location(),
            serial: SERIALS.next_serial(),
            time: self.time(),
        };
        pointer.motion(self, None, &event);
        pointer.frame(self);
    }

    /// Withdraw the protocol seat while the physical session is inactive.
    /// This is idempotent because libseat/DRM callbacks can report the same
    /// transition more than once during a VT handoff.
    fn pause(&mut self) {
        if self.paused {
            return;
        }
        self.paused = true;
        self.dismiss_popup_grab();
        if let Some(pointer) = self.seat.get_pointer()
            && pointer.is_grabbed()
        {
            // DnDGrab's unset hook emits the protocol cancellation boundary;
            // it also prevents a grab from surviving a VT withdrawal.
            pointer.unset_grab(self, SERIALS.next_serial(), self.time());
        }
        self.finish_dnd();
        self.last_pointer_press = None;
        self.clear_pointer_focus();
        self.update_keyboard_focus();
    }

    /// Restore effective focus and pointer-constraint eligibility after the
    /// host has resumed and requested fresh client content.
    fn resume(&mut self) {
        if !self.paused {
            return;
        }
        self.paused = false;
        self.update_keyboard_focus();
    }

    fn focus_for_window(&self, window: WindowId) -> Option<Focus> {
        let window = self.window(window).filter(|window| window.mapped)?;
        if window.overlay {
            // An X11 override-redirect surface is a pointer/menu overlay;
            // its X11 client manages any private grab itself.
            return None;
        }
        match &window.shell {
            Shell::Xdg(toplevel) => Some(Focus::Surface(toplevel.wl_surface().clone())),
            Shell::X11(x11) => Some(Focus::X11(x11.clone())),
            Shell::Layer(layer) => {
                let state = Self::layer_cached_state(layer.wl_surface());
                (state.keyboard_interactivity != KeyboardInteractivity::None)
                    .then(|| Focus::Surface(layer.wl_surface().clone()))
            }
            Shell::InputMethod(_) | Shell::DndIcon(_) => None,
        }
    }

    /// Reconcile Live's desired focus with layer-shell's effective focus.
    /// This is the single seat-focus transition point so a layer cannot
    /// accidentally leave a stale keyboard target behind after unmapping.
    fn update_keyboard_focus(&mut self) {
        let exclusive = self.exclusive_layer();
        if exclusive.is_some() && self.popup_grab.is_some() {
            // A lock screen/panel must not inherit an xdg_popup keyboard
            // grab from the regular desktop.
            self.dismiss_popup_grab();
        }
        let requested = (!self.paused).then(|| exclusive.or(self.desired_keyboard_focus));
        let target = requested
            .flatten()
            .and_then(|window| self.focus_for_window(window));
        let Some(keyboard) = self.seat.get_keyboard() else {
            return;
        };
        if keyboard.current_focus().as_ref() != target.as_ref() {
            keyboard.set_focus(self, target, SERIALS.next_serial());
        }
        self.update_constraint();
    }

    fn keyboard_focus(&mut self, window: WindowId, focused: bool) {
        let Some(candidate) = self.window(window) else {
            return;
        };
        if candidate.overlay {
            return;
        }
        if let Shell::Layer(layer) = &candidate.shell {
            let state = Self::layer_cached_state(layer.wl_surface());
            if state.keyboard_interactivity == KeyboardInteractivity::None {
                tracing::debug!(
                    ?window,
                    "floor: ignored keyboard focus request for non-interactive layer"
                );
                return;
            }
        }
        if focused {
            self.desired_keyboard_focus = Some(window);
        } else if self.desired_keyboard_focus == Some(window) {
            self.desired_keyboard_focus = None;
        }
        self.update_keyboard_focus();
    }

    /// The surface with the keyboard focus, if any.
    fn keyboard_surface(&self) -> Option<WlSurface> {
        let focus = self.seat.get_keyboard()?.current_focus()?;
        focus.wl_surface().map(std::borrow::Cow::into_owned)
    }

    /// Find a surface's current output origin in logical coordinates. The
    /// focused text-input surface may be the root, an XDG popup, or a
    /// subsurface; all three are resolved through the same server-owned
    /// geometry records before an IME popup is placed.
    fn surface_output_origin(&self, surface: &WlSurface) -> Option<(i32, i32)> {
        for window in &self.windows {
            if window.surface.as_ref() == Some(surface) {
                return Some(window.position);
            }
            if let Some(popup) = window
                .popups
                .iter()
                .find(|popup| popup.surface.wl_surface() == surface)
            {
                return checked_point_add(window.position, popup.offset);
            }
        }

        let root = root_of(surface)?;
        let window = self
            .windows
            .iter()
            .find(|window| window.surface.as_ref() == Some(&root))?;
        let mut chain = Vec::new();
        let mut current = surface.clone();
        while current.id() != root.id() {
            let parent = get_parent(&current)?;
            let location = with_states(&current, |states| {
                states
                    .cached_state
                    .get::<SubsurfaceCachedState>()
                    .current()
                    .location
            });
            chain.push(location);
            current = parent;
            if chain.len() > MAX_SURFACE_TREE_DEPTH {
                return None;
            }
        }
        chain
            .into_iter()
            .rev()
            .try_fold(window.position, |origin, location| {
                checked_point_add(origin, (location.x, location.y))
            })
    }

    /// Compute the output origin of an input-method popup from its current
    /// parent and caret rectangle. Checked arithmetic keeps malformed client
    /// coordinates from wrapping into an unrelated part of the output.
    fn input_method_popup_position(&self, popup: &InputMethodPopupSurface) -> Option<(i32, i32)> {
        let parent = popup.get_parent()?;
        let origin = self.surface_output_origin(&parent.surface)?;
        let local = popup.location();
        checked_point_add(origin, (local.x, local.y))
    }

    fn tell_input_method_popup(&mut self, index: usize, size: (u32, u32)) {
        let Some(window) = self.windows.get(index) else {
            return;
        };
        let Shell::InputMethod(popup) = &window.shell else {
            return;
        };
        let (x, y) = window.position;
        let size = window.content.view.map_or(size, |view| view.logical);
        self.out.send(FromFloor::InputMethodPopup {
            window: window.id,
            client: window.client,
            x,
            y,
            size,
        });
        tracing::trace!(
            window = ?window.id,
            client = ?window.client,
            surface = ?popup.wl_surface().id(),
            x,
            y,
            size = ?size,
            "floor: input-method popup placement"
        );
    }

    fn tell_dnd_icon(&mut self, index: usize, size: (u32, u32)) {
        let Some(window) = self.windows.get(index) else {
            return;
        };
        let Shell::DndIcon(surface) = &window.shell else {
            return;
        };
        let (x, y) = window.position;
        let size = window.content.view.map_or(size, |view| view.logical);
        self.out.send(FromFloor::DndIcon {
            window: window.id,
            client: window.client,
            x,
            y,
            size,
        });
        tracing::trace!(
            window = ?window.id,
            client = ?window.client,
            surface = ?surface.id(),
            x,
            y,
            size = ?size,
            offset = ?window.dnd_offset,
            "floor: drag icon placement"
        );
    }

    /// Remove a detached IME popup through one idempotent path. The same
    /// path is used for focus loss, disable, replacement, destruction and
    /// disconnect, so no content lease or Live overlay can survive one of
    /// those transitions.
    fn dismiss_input_method_popup(&mut self, popup: &InputMethodPopupSurface) {
        let Some(index) = self.windows.iter().position(
            |window| matches!(&window.shell, Shell::InputMethod(candidate) if candidate == popup),
        ) else {
            return;
        };
        let mut window = self.windows.remove(index);
        let id = window.id;
        let client = window.client;
        let lends = std::iter::once(window.content.lent)
            .chain(window.child_content.values().map(|content| content.lent))
            .flatten()
            .collect::<Vec<_>>();
        for lend in lends {
            self.release_lent_picture_for_window(lend, id);
        }
        let (mapped, dropped) = window.unmap();
        self.settle_dropped(client, dropped);
        if let Some(surface) = window.surface.as_ref() {
            self.output.leave(surface);
        }
        self.forget_surface_frame_state(id);
        if mapped {
            self.out.send(FromFloor::Closed(id));
        }
        tracing::debug!(?id, ?client, "floor: input-method popup dismissed");
    }

    /// Remove the active drag icon and release its retained content through
    /// the same ledger used by every other detached surface. This function is
    /// intentionally idempotent: drop, source loss, pause and destruction
    /// can race at the protocol boundary.
    fn dismiss_dnd_icon(&mut self) {
        let Some(index) = self
            .windows
            .iter()
            .position(|window| matches!(window.shell, Shell::DndIcon(_)))
        else {
            return;
        };
        let mut window = self.windows.remove(index);
        let id = window.id;
        let client = window.client;
        let lends = std::iter::once(window.content.lent)
            .chain(window.child_content.values().map(|content| content.lent))
            .flatten()
            .collect::<Vec<_>>();
        for lend in lends {
            self.release_lent_picture_for_window(lend, id);
        }
        let (mapped, dropped) = window.unmap();
        self.settle_dropped(client, dropped);
        if let Some(surface) = window.surface.as_ref() {
            self.output.leave(surface);
        }
        self.forget_surface_frame_state(id);
        if mapped {
            self.out.send(FromFloor::Closed(id));
        }
        tracing::debug!(?id, ?client, "floor: drag icon dismissed");
    }

    fn start_dnd_icon(&mut self, source: Option<WlDataSource>, icon: Option<WlSurface>) {
        self.dismiss_dnd_icon();
        self.dnd_source = source;
        let Some(icon) = icon else {
            return;
        };
        let Some(client) = self.client_key(&icon) else {
            tracing::warn!(surface = ?icon.id(), "floor: drag icon has no known client");
            return;
        };
        let id = WindowId(self.next_window);
        self.next_window = self.next_window.saturating_add(1).max(1);
        self.output.enter(&icon);
        self.send_scale(&icon);
        self.windows.push(Window::new_dnd_icon(
            id,
            client,
            icon,
            self.pointer_position,
        ));
        tracing::debug!(?id, ?client, "floor: drag icon admitted");
    }

    fn finish_dnd(&mut self) {
        self.dnd_source = None;
        self.dismiss_dnd_icon();
    }

    fn prune_dnd_icons(&mut self) {
        let source_dead = self
            .dnd_source
            .as_ref()
            .is_some_and(|source| !source.alive());
        let icon_dead = self
            .windows
            .iter()
            .any(|window| matches!(&window.shell, Shell::DndIcon(surface) if !surface.alive()));
        if source_dead || icon_dead {
            tracing::debug!(source_dead, icon_dead, "floor: drag icon lifecycle ended");
            self.finish_dnd();
        }
    }

    fn prune_input_method_popups(&mut self) {
        let stale = self
            .windows
            .iter()
            .filter_map(|window| match &window.shell {
                Shell::InputMethod(popup) if !popup.alive() => Some(popup.clone()),
                _ => None,
            })
            .collect::<Vec<_>>();
        for popup in stale {
            self.dismiss_input_method_popup(&popup);
        }
    }

    pub(super) fn reposition_input_method_popups(&mut self) {
        let updates = self
            .windows
            .iter()
            .enumerate()
            .filter_map(|(index, window)| {
                let Shell::InputMethod(popup) = &window.shell else {
                    return None;
                };
                Some((index, popup.clone(), window.mapped))
            })
            .collect::<Vec<_>>();
        for (index, popup, mapped) in updates {
            let Some(position) = self.input_method_popup_position(&popup) else {
                continue;
            };
            self.windows[index].position = position;
            if mapped {
                self.tell_input_method_popup(index, (1, 1));
            }
        }
    }

    /// Find a popup parent's origin on the output in logical coordinates.
    fn popup_parent_origin(&self, index: usize, parent: &WlSurface) -> Option<(i32, i32)> {
        let window = self.windows.get(index)?;
        let root = window.surface.as_ref()?;
        if root == parent {
            return Some(window.position);
        }
        let popup = window
            .popups
            .iter()
            .find(|popup| popup.surface.wl_surface() == parent)?;
        Some((
            window.position.0.saturating_add(popup.offset.0),
            window.position.1.saturating_add(popup.offset.1),
        ))
    }

    /// The output rectangle in a popup parent's logical coordinate space.
    fn popup_constraint_target(
        &self,
        index: usize,
        parent: &WlSurface,
    ) -> Option<Rectangle<i32, Logical>> {
        let origin = self.popup_parent_origin(index, parent)?;
        Some(Rectangle::new(
            (origin.0.saturating_neg(), origin.1.saturating_neg()).into(),
            self.output_size.into(),
        ))
    }

    fn popup_geometry(
        &self,
        index: usize,
        parent: &WlSurface,
        positioner: PositionerState,
    ) -> Option<Rectangle<i32, Logical>> {
        let target = self.popup_constraint_target(index, parent)?;
        constrained_popup_geometry(positioner, target)
    }

    /// Read the positioner captured by Smithay for a popup created through
    /// `zwlr_layer_surface_v1.get_popup`. That request reaches the layer
    /// handler directly, so it does not pass through the xdg-shell handler's
    /// `new_popup(surface, positioner)` callback.
    fn popup_positioner(surface: &PopupSurface) -> Option<PositionerState> {
        with_states(surface.wl_surface(), |states| {
            let data = states.data_map.get::<XdgPopupSurfaceData>()?;
            let attributes = data.lock().ok()?;
            attributes
                .server_pending
                .as_ref()
                .or(attributes.last_acked.as_ref())
                .or(Some(&attributes.current))
                .map(|state| state.positioner)
        })
    }

    /// Admit and configure one xdg popup, whether its parent is an XDG
    /// toplevel or a layer-shell surface. Keeping this path shared prevents
    /// layer popups from bypassing the bounded parent, geometry, ownership,
    /// and popup-manager checks used by ordinary desktop menus.
    fn track_popup(
        &mut self,
        index: usize,
        surface: PopupSurface,
        positioner: PositionerState,
    ) -> bool {
        let Some(root) = self.windows[index].surface.clone() else {
            surface.send_popup_done();
            return false;
        };
        let Some(parent) = surface.get_parent_surface() else {
            tracing::warn!("floor server: popup without a parent was dismissed");
            surface.send_popup_done();
            return false;
        };
        let parent_is_known = parent == root
            || self.windows[index]
                .popups
                .iter()
                .any(|popup| popup.surface.wl_surface() == &parent);
        if !parent_is_known {
            tracing::warn!("floor: popup parent is not a tracked surface");
            surface.send_popup_done();
            return false;
        }
        if self.windows[index].popups.len() >= MAX_SURFACE_TREE_NODES {
            tracing::warn!(
                window = ?self.windows[index].id,
                limit = MAX_SURFACE_TREE_NODES,
                "floor: popup admission limit reached"
            );
            surface.send_popup_done();
            return false;
        }
        let Some(geometry) = self.popup_geometry(index, &parent, positioner) else {
            tracing::warn!("floor server: rejected overflowing popup positioner");
            surface.send_popup_done();
            return false;
        };
        if let Err(error) = self
            .popup_manager
            .track_popup(PopupKind::Xdg(surface.clone()))
        {
            tracing::warn!(error = %error, "floor server: popup manager rejected popup");
            surface.send_popup_done();
            return false;
        }
        surface.with_pending_state(|state| {
            state.geometry = geometry;
            state.positioner = positioner;
        });
        self.windows[index].popups.push(Popup {
            surface: surface.clone(),
            positioner,
            relative: (geometry.loc.x, geometry.loc.y),
            offset: (0, 0),
            size: (geometry.size.w, geometry.size.h),
            mapped: false,
        });
        self.recompute_popup_offsets(index);
        if let Err(error) = surface.send_configure() {
            tracing::warn!(error = %error, "floor server: popup configure failed");
            self.windows[index]
                .popups
                .retain(|popup| popup.surface != surface);
            surface.send_popup_done();
            return false;
        }
        self.pending_surface_frames.insert(self.windows[index].id);
        tracing::debug!(
            window = ?self.windows[index].id,
            layer = self.windows[index].layer.is_some(),
            "floor server: popup tracked"
        );
        true
    }

    /// Recompute popup placement after the parent window or output moved.
    /// Geometry is updated in creation order so nested popups constrain
    /// against the already-updated origin of their parent.
    pub(super) fn reconstrain_popups(&mut self, index: usize) {
        let Some(window) = self.windows.get(index) else {
            return;
        };
        let updates: Vec<(usize, WlSurface, PositionerState)> = window
            .popups
            .iter()
            .enumerate()
            .filter_map(|(popup_index, popup)| {
                Some((
                    popup_index,
                    popup.surface.get_parent_surface()?,
                    popup.positioner,
                ))
            })
            .collect();
        for (popup_index, parent, positioner) in updates {
            let Some(geometry) = self.popup_geometry(index, &parent, positioner) else {
                tracing::warn!(
                    window = ?self.windows[index].id,
                    popup = ?self.windows[index].popups[popup_index].surface.wl_surface().id(),
                    "floor: popup could not be reconstrained"
                );
                continue;
            };
            let (changed, surface) = {
                let popup = &mut self.windows[index].popups[popup_index];
                let changed = popup.relative != (geometry.loc.x, geometry.loc.y)
                    || popup.size != (geometry.size.w, geometry.size.h);
                popup.relative = (geometry.loc.x, geometry.loc.y);
                popup.size = (geometry.size.w, geometry.size.h);
                popup.surface.with_pending_state(|state| {
                    state.geometry = geometry;
                    state.positioner = positioner;
                });
                (changed, popup.surface.clone())
            };
            if changed {
                self.pending_surface_frames.insert(self.windows[index].id);
            }
            if changed
                && positioner.reactive
                && let Err(error) = surface.send_configure()
            {
                tracing::debug!(error = %error, "floor: reactive popup configure failed");
            }
            // A nested popup constrains against this popup's new origin.
            self.recompute_popup_offsets(index);
        }
    }

    /// Recompute every popup's absolute origin from its positioner's
    /// parent-relative origin. Popup reposition requests can move an
    /// ancestor after descendants have already been configured; retaining
    /// absolute offsets would leave those descendants rendered and hit-tested
    /// at their old location.
    fn recompute_popup_offsets(&mut self, index: usize) {
        let Some(root) = self.windows[index].surface.clone() else {
            return;
        };
        let (parents, relative): (Vec<_>, Vec<_>) = {
            let popups = &self.windows[index].popups;
            popup_parents(Some(&root), popups)
                .into_iter()
                .zip(popups.iter().map(|popup| popup.relative))
                .unzip()
        };
        let Some(offsets) = resolve_popup_offsets(&parents, &relative) else {
            tracing::warn!(
                window = ?self.windows[index].id,
                popup_count = parents.len(),
                "floor: popup position graph could not be resolved"
            );
            return;
        };
        for (popup, offset) in self.windows[index].popups.iter_mut().zip(offsets) {
            popup.offset = offset;
        }
    }

    /// Pick the topmost mapped popup under a visible parent-window-local
    /// point, or the toplevel surface when no popup contains it.
    ///
    /// Live reports coordinates in the visible client rectangle. Wayland's
    /// `set_window_geometry` instead defines the root surface's protocol
    /// origin, and popup offsets are relative to that root surface. Translate
    /// both into the same visible coordinate space before hit-testing, then
    /// return the corresponding visible origin for Smithay's local-coordinate
    /// conversion.
    fn pointer_target(&self, window: WindowId, x: f64, y: f64) -> Option<(WlSurface, (i32, i32))> {
        let window = self.window(window).filter(|w| w.mapped)?;
        let root = window.surface.clone()?;
        let root_offset = window.content.offset;
        for popup in window
            .popups
            .iter()
            .rev()
            .filter(|popup| popup.surface.alive() && popup.mapped)
        {
            let visible_offset = checked_point_sub(popup.offset, root_offset)?;
            let local_x = x - f64::from(visible_offset.0);
            let local_y = y - f64::from(visible_offset.1);
            if local_x >= 0.0
                && local_y >= 0.0
                && local_x < f64::from(popup.size.0)
                && local_y < f64::from(popup.size.1)
            {
                return Some((popup.surface.wl_surface().clone(), visible_offset));
            }
        }
        let root_origin = checked_point_sub((0, 0), root_offset)?;
        Some((root, root_origin))
    }

    fn dismiss_popup_grab(&mut self) {
        let Some(mut grab) = self.popup_grab.take() else {
            return;
        };
        grab.ungrab(PopupUngrabStrategy::All);
        if let Some(pointer) = self.seat.get_pointer()
            && pointer.is_grabbed()
        {
            pointer.unset_grab(self, SERIALS.next_serial(), self.time());
        }
    }

    fn pointer_motion(&mut self, window: WindowId, x: f64, y: f64) {
        if self.paused {
            return;
        }
        let Some((surface, popup_offset)) = self.pointer_target(window, x, y) else {
            return;
        };
        let Some(pointer) = self.seat.get_pointer() else {
            return;
        };
        if !x.is_finite() || !y.is_finite() {
            return;
        }
        // A locked pointer stays where it is: its client hears only
        // relative motion.
        if matches!(self.constraint, Some((_, Constraint::Locked))) {
            return;
        }
        // Smithay subtracts the surface origin from the global event
        // location. The event is in the visible client rectangle; the
        // returned origin is translated from root-surface protocol geometry
        // into that same visible coordinate space.
        let origin = (f64::from(popup_offset.0), f64::from(popup_offset.1));
        let event = MotionEvent {
            location: (x, y).into(),
            serial: SERIALS.next_serial(),
            time: self.time(),
        };
        pointer.motion(self, Some((surface, origin.into())), &event);
        pointer.frame(self);
        self.update_constraint();
    }

    /// Update the absolute output position used by detached visual protocol
    /// surfaces. Client-local motion remains a separate path because it is
    /// the only path that changes pointer focus and sends Wayland motion
    /// events.
    fn pointer_position(&mut self, x: f64, y: f64) {
        if self.paused || !x.is_finite() || !y.is_finite() {
            return;
        }
        let coordinate = |value: f64| {
            value
                .round()
                .clamp(f64::from(i32::MIN), f64::from(i32::MAX)) as i32
        };
        self.pointer_position = (coordinate(x), coordinate(y));
        self.reposition_dnd_icons();
    }

    /// Move every active drag icon to the latest pointer position. There is
    /// normally one icon per seat, but iterating all retained icons makes
    /// teardown idempotent even when a client races a new drag with surface
    /// destruction.
    fn reposition_dnd_icons(&mut self) {
        let pointer = self.pointer_position;
        let updates = self
            .windows
            .iter()
            .enumerate()
            .filter_map(|(index, window)| {
                matches!(window.shell, Shell::DndIcon(_))
                    .then(|| {
                        dnd_icon_position(pointer, window.dnd_offset)
                            .map(|position| (index, position))
                    })
                    .flatten()
            })
            .collect::<Vec<_>>();
        for (index, position) in updates {
            if self.windows[index].position == position {
                continue;
            }
            self.windows[index].position = position;
            if self.windows[index].mapped {
                self.tell_dnd_icon(index, (1, 1));
            }
        }
    }

    /// Relative motion for the client with the pointer (see
    /// [`ToFloor::RelativeMotion`]).
    fn relative_motion(&mut self, dx: f64, dy: f64, unaccelerated: Option<(f64, f64)>) {
        if self.paused {
            return;
        }
        let (ux, uy) = unaccelerated.unwrap_or((dx, dy));
        if ![dx, dy, ux, uy].iter().all(|v| v.is_finite()) {
            return;
        }
        let Some(pointer) = self.seat.get_pointer() else {
            return;
        };
        let Some(surface) = pointer.current_focus() else {
            return;
        };
        let Some(offset) = self
            .windows
            .iter()
            .find(|w| w.is(&surface))
            .map(|w| w.offset)
        else {
            return;
        };
        let origin = (f64::from(-offset.0), f64::from(-offset.1));
        let utime = u64::try_from(self.start.elapsed().as_micros()).unwrap_or(u64::MAX);
        let event = RelativeMotionEvent {
            delta: (dx, dy).into(),
            delta_unaccel: (ux, uy).into(),
            utime,
        };
        pointer.relative_motion(self, Some((surface, origin.into())), &event);
        pointer.frame(self);
    }

    /// The constraint that should be active now: that of the window with
    /// both the pointer and the keyboard, if its region holds the pointer.
    fn wanted_constraint(&self, pointer: &PointerHandle<Self>) -> Option<(WindowId, Constraint)> {
        let surface = pointer.current_focus()?;
        if self.keyboard_surface().as_ref() != Some(&surface) {
            return None;
        }
        let w = self.windows.iter().find(|w| w.mapped && w.is(&surface))?;
        // Where the pointer is on the surface (its window geometry starts
        // at `offset`).
        let at = pointer.current_location();
        #[allow(clippy::cast_possible_truncation)]
        let local = (
            (at.x + f64::from(w.offset.0)).floor() as i32,
            (at.y + f64::from(w.offset.1)).floor() as i32,
        );
        let kind = with_pointer_constraint(&surface, pointer, |c| {
            let c = c?;
            if c.region().is_some_and(|r| !r.contains(local)) {
                return None;
            }
            Some(match &*c {
                PointerConstraint::Locked(_) => Constraint::Locked,
                PointerConstraint::Confined(_) => Constraint::Confined,
            })
        })?;
        Some((w.id, kind))
    }

    /// Make the right pointer constraint active (see
    /// [`Self::wanted_constraint`]) and end the one that no longer is,
    /// telling Live of each change.
    pub(crate) fn update_constraint(&mut self) {
        let Some(pointer) = self.seat.get_pointer() else {
            return;
        };
        let want = (!self.paused)
            .then(|| self.wanted_constraint(&pointer))
            .flatten();
        let surface_of = |state: &Self, id: WindowId| {
            state
                .window(id)
                .and_then(|w| w.surface.clone())
                .filter(Resource::is_alive)
        };
        if let Some((window, kind)) = self.constraint {
            let active = surface_of(self, window).is_some_and(|s| {
                with_pointer_constraint(&s, &pointer, |c| c.is_some_and(|c| c.is_active()))
            });
            if want == Some((window, kind)) && active {
                return;
            }
            if active && let Some(s) = surface_of(self, window) {
                with_pointer_constraint(&s, &pointer, |c| {
                    if let Some(c) = c {
                        c.deactivate();
                    }
                });
            }
            self.constraint = None;
            self.out.send(FromFloor::Pointer {
                window,
                constraint: Constraint::Released,
            });
        }
        let Some((window, kind)) = want else {
            return;
        };
        let Some(surface) = surface_of(self, window) else {
            return;
        };
        with_pointer_constraint(&surface, &pointer, |c| {
            if let Some(c) = c {
                c.activate();
            }
        });
        self.constraint = Some((window, kind));
        self.out.send(FromFloor::Pointer {
            window,
            constraint: kind,
        });
    }

    fn pointer_leave(&mut self) {
        self.dismiss_popup_grab();
        if self.paused {
            self.clear_pointer_focus();
            return;
        }
        let Some(pointer) = self.seat.get_pointer() else {
            return;
        };
        let event = MotionEvent {
            location: (0.0, 0.0).into(),
            serial: SERIALS.next_serial(),
            time: self.time(),
        };
        pointer.motion(self, None, &event);
        pointer.frame(self);
        self.update_constraint();
    }

    fn pointer_button(&mut self, button: u32, pressed: bool) {
        if self.paused {
            return;
        }
        let Some(pointer) = self.seat.get_pointer() else {
            return;
        };
        let serial = SERIALS.next_serial();
        if pressed
            && let Some(surface) = pointer.current_focus()
            && let Some(client) = self.client_key(&surface)
        {
            self.last_pointer_press = Some((serial, client));
        }
        let event = ButtonEvent {
            button,
            state: if pressed {
                ButtonState::Pressed
            } else {
                ButtonState::Released
            },
            serial,
            time: self.time(),
        };
        pointer.button(self, &event);
        pointer.frame(self);
    }

    fn pointer_axis(&mut self, x: f64, y: f64, steps: Option<(i32, i32)>) {
        if self.paused {
            return;
        }
        let Some(pointer) = self.seat.get_pointer() else {
            return;
        };
        if !x.is_finite() || !y.is_finite() {
            return;
        }
        let source = if steps.is_some() {
            AxisSource::Wheel
        } else {
            AxisSource::Finger
        };
        let mut frame = AxisFrame::new(self.time()).source(source);
        if x != 0.0 {
            frame = frame.value(Axis::Horizontal, x);
        }
        if y != 0.0 {
            frame = frame.value(Axis::Vertical, y);
        }
        if let Some((sx, sy)) = steps {
            if sx != 0 {
                frame = frame.v120(Axis::Horizontal, sx);
            }
            if sy != 0 {
                frame = frame.v120(Axis::Vertical, sy);
            }
        }
        pointer.axis(self, frame);
        pointer.frame(self);
    }

    fn key(&mut self, code: u32, pressed: bool, mods: Mods) {
        if self.paused {
            return;
        }
        let Some(keyboard) = self.seat.get_keyboard() else {
            return;
        };
        let Some(xkb) = code.checked_add(8) else {
            return;
        };
        let keycode = Keycode::from(xkb);
        if !pressed && !keyboard.pressed_keys().contains(&keycode) {
            // Its press went to Live, or to nobody.
            return;
        }
        // Modifier keys come through like any other key, so the client's
        // modifiers follow them. Live's modifiers with each key catch the
        // cases where they did not (one pressed or let go while Live's
        // window was not focused): the client hears them before the key,
        // so the key is read with them. (Smithay sends a key's own
        // modifier change after the key, which is right only for a
        // modifier key.)
        self.modifiers(mods);
        let key_state = if pressed {
            KeyState::Pressed
        } else {
            KeyState::Released
        };
        let ((), mods_changed) = keyboard.input_intercept(self, keycode, key_state, |_, _, _| ());
        let serial = SERIALS.next_serial();
        let time = self.time();
        keyboard.input_forward(self, keycode, key_state, serial, time, mods_changed);
    }

    /// Hold `mods` (locks are kept as they are) and tell the focused
    /// client if that changed them.
    fn modifiers(&mut self, mods: Mods) {
        if self.paused {
            return;
        }
        let Some(keyboard) = self.seat.get_keyboard() else {
            return;
        };
        let mut state = keyboard.modifier_state();
        state.shift = mods.shift;
        state.ctrl = mods.ctrl;
        state.alt = mods.alt;
        state.logo = mods.logo;
        if keyboard.set_modifier_state(state) != 0
            && let Some(focus) = keyboard.current_focus()
        {
            let seat = self.seat.clone();
            let now = keyboard.modifier_state();
            KeyboardTarget::modifiers(&focus, &seat, self, now, SERIALS.next_serial());
        }
    }

    /// Live showed `window` (the client may draw again), maybe giving
    /// its picture back: then a buffer kept meanwhile is read and sent. A
    /// picture of an older lending (the window was unmapped since) is
    /// dropped.
    fn frame_done(&mut self, window: WindowId, picture: Option<Picture>) {
        self.frame_done_with_callbacks(window, picture, None);
        if let Some(surface) = self
            .windows
            .iter()
            .find(|candidate| candidate.id == window)
            .and_then(|window| window.surface.clone())
        {
            self.signal_fifo(&surface);
        }
    }

    /// Complete a frame and answer either its captured callback generation or
    /// the legacy callback set for a root-only picture.
    fn frame_done_with_callbacks(
        &mut self,
        window: WindowId,
        picture: Option<Picture>,
        callbacks: Option<Vec<WlCallback>>,
    ) {
        let Some(index) = self.windows.iter().position(|w| w.id == window) else {
            return;
        };
        let root_part = self.windows[index]
            .surface
            .as_ref()
            .and_then(|surface| self.surface_parts.get(&surface.id()).copied());
        let mut held = None;
        if let Some(mut picture) = picture {
            if let Some(part) =
                root_part.filter(|_| self.windows[index].content.lent == Some(picture.lend))
            {
                self.accept_lent_picture(picture.lend, window, part);
                picture.changed = Area::EMPTY;
                let content = &mut self.windows[index].content;
                content.lent = None;
                content.picture = Some(picture);
                content.dirty = false;
                held = content.held.take();
            } else if let Some(part) = root_part {
                self.release_lent_picture(picture.lend, window, part);
            } else {
                self.release_lent_picture_for_window(picture.lend, window);
            }
        }
        if let Some((buffer, damage)) = held {
            self.show(index, &buffer, damage);
            buffer.release();
        }
        let Some(surface) = self.windows[index].surface.clone() else {
            return;
        };
        let time = self.time();
        if let Some(callbacks) = callbacks {
            for callback in callbacks {
                callback.done(time);
            }
            return;
        }
        if !walk_surface_tree_bounded(&surface, |surface| {
            with_states(surface, |states| {
                let mut attributes = states.cached_state.get::<SurfaceAttributes>();
                for callback in attributes.current().frame_callbacks.drain(..) {
                    callback.done(time);
                }
            });
        }) {
            tracing::warn!(
                limit = MAX_SURFACE_TREE_NODES,
                "floor: frame callback walk truncated"
            );
        }
    }

    /// Emit tree snapshots after client dispatch has released Smithay's
    /// surface-tree locks. The commit callback only records content and
    /// schedules this work; it must not traverse the tree itself.
    fn flush_surface_frames(&mut self) {
        for index in 0..self.windows.len() {
            if !self.windows[index].mapped {
                continue;
            }
            let window = self.windows[index].id;
            let signature = self.surface_tree_signature(index);
            match self
                .surface_tree_signatures
                .insert(window, signature.clone())
            {
                Some(previous) if previous != signature => {
                    self.pending_surface_frames.insert(window);
                }
                Some(_) | None => {}
            }
        }
        let pending = std::mem::take(&mut self.pending_surface_frames);
        for window in pending {
            if self.surface_frame_waits_on_child(window) {
                self.pending_surface_frames.insert(window);
                continue;
            }
            self.emit_surface_frame(window);
        }
    }

    /// A child has a newer SHM commit waiting for the frame that still owns
    /// its previous picture. Do not publish a duplicate snapshot until the
    /// older lending is returned and the replacement can be included.
    fn surface_frame_waits_on_child(&self, window: WindowId) -> bool {
        self.windows
            .iter()
            .find(|candidate| candidate.id == window)
            .is_some_and(|candidate| {
                candidate
                    .child_content
                    .values()
                    .any(|content| content.held.is_some())
            })
    }

    /// Move callbacks that existed when a tree snapshot is built into that
    /// snapshot's generation. Callbacks added after this point remain on the
    /// surface and cannot be answered by an earlier frame.
    fn take_surface_frame_callbacks(
        &mut self,
        tree: &[(WlSurface, (i32, i32))],
    ) -> Vec<WlCallback> {
        let mut callbacks = Vec::new();
        for (surface, _) in tree {
            let remaining = MAX_SURFACE_FRAME_CALLBACKS.saturating_sub(callbacks.len());
            if remaining == 0 {
                break;
            }
            with_states(surface, |states| {
                let mut attributes = states.cached_state.get::<SurfaceAttributes>();
                let count = attributes.current().frame_callbacks.len().min(remaining);
                callbacks.extend(attributes.current().frame_callbacks.drain(..count));
            });
        }
        if callbacks.len() == MAX_SURFACE_FRAME_CALLBACKS {
            tracing::warn!(
                limit = MAX_SURFACE_FRAME_CALLBACKS,
                "floor: surface frame callback snapshot truncated"
            );
        }
        callbacks
    }

    /// Return the currently visible part order and offsets without touching
    /// content ownership. Called only after dispatch has released Smithay's
    /// surface-tree locks.
    fn surface_tree_signature(&self, index: usize) -> SurfaceTreeSignature {
        let Some(root) = self.windows[index].surface.as_ref() else {
            return Vec::new();
        };
        let mut tree = Vec::new();
        collect_surface_tree(root, (0, 0), &mut tree);
        collect_popups(&self.windows[index], &mut tree);
        let root_offset = self.windows[index].content.offset;
        tree.into_iter()
            .filter_map(|(surface, offset)| {
                let part = self.surface_parts.get(&surface.id()).copied()?;
                let visible = surface == *root
                    || self.windows[index]
                        .child_content
                        .get(&part)
                        .is_some_and(|content| {
                            content.presented
                                || content.picture.is_some()
                                || content.gpu.is_some()
                                || content.dirty
                        });
                if !visible {
                    return None;
                }
                let content_offset = if surface == *root {
                    root_offset
                } else {
                    self.windows[index]
                        .child_content
                        .get(&part)
                        .map_or((0, 0), |content| content.offset)
                };
                let normalized = if surface == *root {
                    (0, 0)
                } else {
                    (
                        offset
                            .0
                            .saturating_add(content_offset.0)
                            .saturating_sub(root_offset.0),
                        offset
                            .1
                            .saturating_add(content_offset.1)
                            .saturating_sub(root_offset.1),
                    )
                };
                Some((part, normalized))
            })
            .collect()
    }

    fn emit_surface_frame(&mut self, window: WindowId) {
        let Some(index) = self.windows.iter().position(|w| w.id == window) else {
            return;
        };
        let Some(root) = self.windows[index].surface.clone() else {
            return;
        };
        let client = self.windows[index].client;
        let mut tree = Vec::new();
        collect_surface_tree(&root, (0, 0), &mut tree);
        collect_popups(&self.windows[index], &mut tree);
        let callback_tree = tree.clone();

        let root_id = self.surface_part_id(&root);
        if !self.surface_frame_has_capacity(index, &tree) {
            self.pending_surface_frames.insert(window);
            return;
        }
        let mut parts = Vec::with_capacity(tree.len());
        let order: HashMap<SurfacePartId, usize> = tree
            .iter()
            .enumerate()
            .map(|(index, (surface, _))| (self.surface_part_id(surface), index))
            .collect();
        let root_offset = self.windows[index].content.offset;
        let root_layout = layout_of(&self.windows[index].content);
        let root_keep = self.windows[index].content.keeps(tree.len() == 1, true);
        if root_keep {
            parts.push(SurfacePart {
                id: root_id,
                offset: (0, 0),
                layout: root_layout,
                content: SurfaceContent::Keep,
            });
        } else if let Some((buffer, commit)) = self.windows[index].content.gpu.clone() {
            let described = self
                .gpu_ids
                .get(&buffer.id())
                .copied()
                .and_then(|id| Some((id, self.gpu_buffer(&root, &buffer, id, commit)?.0)));
            let Some((id, gpu)) = described else {
                // The commit cannot be described to Live (its buffer is
                // gone or its view is invalid): give it back once, and keep
                // Live's previous root, if any, until the next commit.
                let unsent = self.windows[index].content.clear_gpu();
                self.drop_unsent_gpu(unsent, None);
                self.windows[index].content.dirty = false;
                if self.windows[index].content.presented {
                    self.pending_surface_frames.insert(window);
                }
                return;
            };
            let release = self.windows[index].content.gpu_release.take();
            self.hold(id, commit, window, release);
            self.windows[index].content.gpu_sent();
            parts.push(SurfacePart {
                id: root_id,
                offset: (0, 0),
                layout: root_layout,
                content: SurfaceContent::Buffer(gpu),
            });
        } else {
            let Some(mut root_picture) = self.windows[index].content.picture.take() else {
                // The root may still be lent through the legacy single-part
                // path while a child commit schedules the first tree frame.
                // Keep the request pending until Live returns that picture;
                // dropping it here would lose the child's update forever.
                self.pending_surface_frames.insert(window);
                return;
            };
            self.next_lend = self.next_lend.saturating_add(1).max(1);
            root_picture.lend = self.next_lend;
            self.windows[index].content.lent = Some(root_picture.lend);
            self.windows[index].content.dirty = false;
            self.windows[index].content.presented = true;
            self.remember_lent_picture(
                root_picture.lend,
                client,
                window,
                root_id,
                root_picture.pixels.len(),
            );
            parts.push(SurfacePart {
                id: root_id,
                offset: (0, 0),
                layout: root_layout,
                content: SurfaceContent::Picture(root_picture),
            });
        }

        for (surface, surface_offset) in tree
            .into_iter()
            .filter(|(surface, _)| surface.id() != root.id())
        {
            let part = self.surface_part_id(&surface);
            let content_offset = self.windows[index]
                .child_content
                .get(&part)
                .map_or((0, 0), |content| content.offset);
            let child_layout = self.windows[index]
                .child_content
                .get(&part)
                .map_or_else(fallback_layout, layout_of);
            let offset = (
                surface_offset
                    .0
                    .saturating_add(content_offset.0)
                    .saturating_sub(root_offset.0),
                surface_offset
                    .1
                    .saturating_add(content_offset.1)
                    .saturating_sub(root_offset.1),
            );
            let keep = self.windows[index]
                .child_content
                .get(&part)
                .is_some_and(|content| content.keeps(false, false));
            if keep {
                parts.push(SurfacePart {
                    id: part,
                    offset,
                    layout: child_layout,
                    content: SurfaceContent::Keep,
                });
                continue;
            }
            let (picture, gpu) = {
                let Some(content) = self.windows[index].child_content.get_mut(&part) else {
                    continue;
                };
                (content.picture.take(), content.gpu.clone())
            };
            if let Some(mut picture) = picture {
                self.next_lend = self.next_lend.saturating_add(1).max(1);
                picture.lend = self.next_lend;
                if let Some(content) = self.windows[index].child_content.get_mut(&part) {
                    content.lent = Some(picture.lend);
                    content.dirty = false;
                    content.presented = true;
                }
                self.remember_lent_picture(
                    picture.lend,
                    client,
                    window,
                    part,
                    picture.pixels.len(),
                );
                parts.push(SurfacePart {
                    id: part,
                    offset,
                    layout: child_layout,
                    content: SurfaceContent::Picture(picture),
                });
            } else if let Some((buffer, commit)) = gpu {
                let described =
                    self.gpu_ids.get(&buffer.id()).copied().and_then(|id| {
                        Some((id, self.gpu_buffer(&surface, &buffer, id, commit)?.0))
                    });
                let Some(content) = self.windows[index].child_content.get_mut(&part) else {
                    continue;
                };
                let Some((id, gpu)) = described else {
                    // As for the root: give the commit back once and keep
                    // what Live already shows of this part.
                    let unsent = content.clear_gpu();
                    content.dirty = false;
                    let presented = content.presented;
                    self.drop_unsent_gpu(unsent, None);
                    if presented {
                        parts.push(SurfacePart {
                            id: part,
                            offset,
                            layout: child_layout,
                            content: SurfaceContent::Keep,
                        });
                    }
                    continue;
                };
                let release = content.gpu_release.take();
                content.gpu_sent();
                self.hold(id, commit, window, release);
                parts.push(SurfacePart {
                    id: part,
                    offset,
                    layout: child_layout,
                    content: SurfaceContent::Buffer(gpu),
                });
            }
        }
        parts.sort_by_key(|part| order.get(&part.id).copied().unwrap_or(usize::MAX));
        // A root-only frame that kept the root leaves Live's tree copy of it
        // current; one with new root content makes the next tree carry it.
        let content = &mut self.windows[index].content;
        content.tree_presented = parts.len() > 1 || (root_keep && content.tree_presented);
        let generation = self.next_content_generation();
        let callbacks = self.take_surface_frame_callbacks(&callback_tree);
        let presentation = self.take_presentation_callbacks(&callback_tree);
        self.surface_frame_callbacks
            .insert((window, generation), callbacks);
        self.queue_presentation_callbacks(window, generation, presentation);
        self.out.send(FromFloor::Frame {
            window,
            frame: SurfaceFrame {
                generation,
                root: root_id,
                parts,
            },
        });
    }

    /// Send the content of a window that is one surface: a root-only
    /// complete frame, the one content message Live receives.
    fn send_root_frame(
        &mut self,
        window: WindowId,
        root: SurfacePartId,
        generation: u64,
        layout: SurfaceLayout,
        content: SurfaceContent,
    ) {
        if !matches!(content, SurfaceContent::Keep)
            && let Some(w) = self.windows.iter_mut().find(|w| w.id == window)
        {
            // Live's tree copy of the root is older than this content.
            w.content.tree_presented = false;
        }
        self.out.send(FromFloor::Frame {
            window,
            frame: SurfaceFrame {
                generation,
                root,
                parts: vec![SurfacePart {
                    id: root,
                    offset: (0, 0),
                    layout,
                    content,
                }],
            },
        });
    }

    /// Allocate one identity for every content snapshot crossing the
    /// Floor-to-Live boundary. The counter is shared by legacy pictures,
    /// DMA-BUF commits and complete surface-tree frames so a delayed output
    /// report can never collide with a newer content submission.
    fn next_content_generation(&mut self) -> u64 {
        let generation = self.next_surface_frame;
        self.next_surface_frame = self.next_surface_frame.saturating_add(1).max(1);
        generation
    }

    /// Check admission for every GPU commit that a complete frame would
    /// transfer to Live. The check is done before taking any picture or
    /// signaling any release, so a saturated buffer leaves the whole frame
    /// pending rather than producing a partially-owned snapshot.
    fn surface_frame_has_capacity(&self, index: usize, tree: &[(WlSurface, (i32, i32))]) -> bool {
        let mut needed = HashMap::<u64, usize>::new();
        let Some(root) = self.windows[index].surface.as_ref() else {
            return false;
        };
        let root_keep = self.windows[index].content.keeps(tree.len() == 1, true);
        // A buffer without a ledger needs no hold: emitting the frame gives
        // it back, so it is not counted.
        if !root_keep
            && let Some((buffer, _)) = self.windows[index].content.gpu.as_ref()
            && let Some(id) = self.gpu_ids.get(&buffer.id()).copied()
        {
            *needed.entry(id).or_default() += 1;
        }
        for (surface, _) in tree.iter().filter(|(surface, _)| surface.id() != root.id()) {
            let Some(part) = self.surface_parts.get(&surface.id()).copied() else {
                continue;
            };
            let keep = self.windows[index]
                .child_content
                .get(&part)
                .is_some_and(|content| content.keeps(false, false));
            if keep {
                continue;
            }
            let Some((buffer, _)) = self.windows[index]
                .child_content
                .get(&part)
                .and_then(|content| content.gpu.as_ref())
            else {
                continue;
            };
            let Some(id) = self.gpu_ids.get(&buffer.id()).copied() else {
                continue;
            };
            *needed.entry(id).or_default() += 1;
        }
        needed.into_iter().all(|(id, count)| {
            self.gpu
                .get(&id)
                .is_some_and(|gpu| gpu.held.len().saturating_add(count) <= MAX_HELD)
        })
    }

    /// Return a complete surface-tree frame. Each picture is accepted only
    /// by the part whose lending number produced it; DMA-BUF ownership goes
    /// through the existing commit-number release ledger. Validation is
    /// advisory here: even a malformed frame must still return any content
    /// it carries, or a client-side bug could strand server-owned buffers.
    fn frame_done_surface(&mut self, window: WindowId, frame: SurfaceFrame) {
        // A complete frame is an acknowledgement capability: its generation
        // is issued exactly once by `emit_surface_frame`. A duplicate or
        // stale return may still carry an ownership token that the normal
        // content path can safely reconcile, but it must never fall through
        // to the legacy callback walk. Otherwise it could complete callbacks
        // captured by a newer frame.
        let (callbacks, acknowledged) = match self
            .surface_frame_callbacks
            .remove(&(window, frame.generation))
        {
            Some(callbacks) => (Some(callbacks), true),
            None => {
                tracing::warn!(
                    ?window,
                    generation = frame.generation,
                    "floor: stale or duplicate surface frame return"
                );
                (Some(Vec::new()), false)
            }
        };
        if frame.validate().is_err() {
            tracing::warn!(window = ?window, "floor: ignoring invalid returned surface frame");
        }
        let Some(index) = self.windows.iter().position(|w| w.id == window) else {
            for part in frame.parts {
                match part.content {
                    SurfaceContent::Picture(picture) => {
                        self.release_lent_picture_for_window(picture.lend, window);
                    }
                    SurfaceContent::Buffer(buffer) => {
                        self.release_gpu_for(buffer.id, buffer.commit, Some(window));
                    }
                    SurfaceContent::Keep => {}
                }
            }
            return;
        };
        let root = self.windows[index]
            .surface
            .as_ref()
            .and_then(|surface| self.surface_parts.get(&surface.id()).copied());
        let mut root_picture = None;
        for part in frame.parts {
            match part.content {
                SurfaceContent::Picture(picture) => {
                    let owner = self.lent_picture_part(index, picture.lend);
                    if owner == root && root_picture.is_none() {
                        root_picture = Some(picture);
                    } else if let Some(owner) = owner {
                        self.return_child_picture(index, owner, picture);
                    }
                }
                SurfaceContent::Buffer(buffer) => {
                    self.release_gpu_for(buffer.id, buffer.commit, Some(window));
                }
                SurfaceContent::Keep => {}
            }
        }
        self.frame_done_with_callbacks(window, root_picture, callbacks);
        if acknowledged {
            self.signal_fifo_tree(index);
        }
    }

    /// Capture presentation callbacks at the same ownership boundary as the
    /// content sent to Live. They are completed only after the session host
    /// reports the corresponding physical vblank.
    fn take_presentation_callbacks(
        &self,
        tree: &[(WlSurface, (i32, i32))],
    ) -> Vec<PresentationFeedbackCallback> {
        if self._presentation.is_none() {
            return Vec::new();
        }
        let mut callbacks = Vec::new();
        for (surface, _) in tree {
            let remaining = MAX_SURFACE_FRAME_CALLBACKS.saturating_sub(callbacks.len());
            if remaining == 0 {
                break;
            }
            with_states(surface, |states| {
                let mut feedback = states.cached_state.get::<PresentationFeedbackCachedState>();
                let cached = feedback.current();
                callbacks.extend(drain_up_to(&mut cached.callbacks, remaining));
                for callback in cached.callbacks.drain(..) {
                    callback.discarded();
                }
            });
        }
        if callbacks.len() == MAX_SURFACE_FRAME_CALLBACKS {
            tracing::warn!(
                limit = MAX_SURFACE_FRAME_CALLBACKS,
                "floor: presentation feedback snapshot truncated"
            );
        }
        callbacks
    }

    fn queue_presentation_callbacks(
        &mut self,
        window: WindowId,
        generation: u64,
        callbacks: Vec<PresentationFeedbackCallback>,
    ) {
        if callbacks.is_empty() {
            return;
        }
        let batches = self.presentation_callbacks.entry(window).or_default();
        if let Some(discarded) =
            insert_presentation_batch(batches, generation, callbacks, MAX_PRESENTATION_BATCHES)
        {
            for callback in discarded {
                callback.discarded();
            }
            tracing::warn!(
                ?window,
                generation,
                limit = MAX_PRESENTATION_BATCHES,
                "floor: presentation feedback queue truncated"
            );
        }
    }

    /// Complete the exact callback batch for every window in a physically
    /// presented frame. Older generations were superseded before reaching
    /// the output and are discarded according to `wp_presentation_time`;
    /// future generations remain queued for their own output report.
    fn presented(
        &mut self,
        windows: Vec<PresentedWindow>,
        time: Option<Duration>,
        sequence: u64,
        refresh_mhz: u32,
    ) {
        let refresh = (refresh_mhz != 0).then(|| {
            Refresh::fixed(Duration::from_nanos(
                1_000_000_000_000u64 / u64::from(refresh_mhz),
            ))
        });
        let output = self.output.clone();
        let can_present = time.is_some() && refresh.is_some();
        for PresentedWindow {
            window,
            generation,
            zero_copy,
        } in windows
        {
            let Some(batches) = self.presentation_callbacks.get_mut(&window) else {
                continue;
            };
            let older = superseded_presentation_generations(batches, generation);
            let Some(latest) = batches.remove(&generation) else {
                for old_generation in older {
                    if let Some(callbacks) = batches.remove(&old_generation) {
                        for callback in callbacks {
                            callback.discarded();
                        }
                    }
                }
                continue;
            };
            for old_generation in older {
                if old_generation == generation {
                    continue;
                }
                if let Some(callbacks) = batches.remove(&old_generation) {
                    for callback in callbacks {
                        callback.discarded();
                    }
                }
            }
            if !can_present {
                for callback in latest {
                    callback.discarded();
                }
                tracing::debug!(
                    ?window,
                    sequence,
                    "floor: discarded presentation feedback without monotonic vblank timing"
                );
                continue;
            }
            let time = time.expect("checked above");
            let refresh = refresh.expect("checked above");
            let flags = if zero_copy {
                smithay::reexports::wayland_protocols::wp::presentation_time::server::wp_presentation_feedback::Kind::Vsync
                    | smithay::reexports::wayland_protocols::wp::presentation_time::server::wp_presentation_feedback::Kind::ZeroCopy
            } else {
                smithay::reexports::wayland_protocols::wp::presentation_time::server::wp_presentation_feedback::Kind::Vsync
            };
            for callback in latest {
                callback.presented(&output, time, refresh, sequence, flags);
            }
        }
    }

    /// Release FIFO barriers only after Live has consumed the complete frame
    /// that contains the corresponding surface. A barrier is not a substitute
    /// for display presentation: the nested/session host owns that later
    /// output boundary, while Floor owns client commit ordering.
    fn signal_fifo(&mut self, surface: &WlSurface) {
        let released = with_states(surface, |states| {
            let Some(barrier) = states
                .cached_state
                .get::<FifoBarrierCachedState>()
                .current()
                .barrier
                .as_ref()
                .cloned()
            else {
                return false;
            };
            if barrier.is_signaled() {
                return false;
            }
            barrier.signal();
            true
        });
        if !released {
            return;
        }
        let Some(client) = surface.client() else {
            return;
        };
        let dh = self.dh.clone();
        self.client_compositor_state(&client)
            .blocker_cleared(self, &dh);
    }

    fn signal_fifo_tree(&mut self, index: usize) {
        let Some(window) = self.windows.get(index) else {
            return;
        };
        let Some(root) = window.surface.as_ref() else {
            return;
        };
        let mut tree = Vec::new();
        collect_surface_tree(root, (0, 0), &mut tree);
        collect_popups(window, &mut tree);
        for (surface, _) in tree {
            self.signal_fifo(&surface);
        }
    }

    /// Find the actual surface part that owns a returned SHM picture. The
    /// part id in a client-returned frame is untrusted; the lend number is
    /// the ownership capability issued by this server.
    fn lent_picture_part(&self, index: usize, lend: u64) -> Option<SurfacePartId> {
        let window = self.windows.get(index)?;
        let root = window
            .surface
            .as_ref()
            .and_then(|surface| self.surface_parts.get(&surface.id()).copied());
        if root.is_some() && window.content.lent == Some(lend) {
            return root;
        }
        window
            .child_content
            .iter()
            .find_map(|(&part, content)| (content.lent == Some(lend)).then_some(part))
    }

    fn return_child_picture(&mut self, index: usize, part: SurfacePartId, mut picture: Picture) {
        let window = self.windows[index].id;
        let Some(surface) = self.surfaces.iter().find_map(|(object, surface)| {
            (self.surface_parts.get(object) == Some(&part)).then(|| surface.clone())
        }) else {
            self.release_lent_picture(picture.lend, window, part);
            return;
        };
        let matches = self.windows[index]
            .child_content
            .get(&part)
            .is_some_and(|content| content.lent == Some(picture.lend));
        if !matches {
            self.release_lent_picture(picture.lend, window, part);
            return;
        }
        self.accept_lent_picture(picture.lend, window, part);
        let held = {
            let Some(content) = self.windows[index].child_content.get_mut(&part) else {
                return;
            };
            content.lent = None;
            picture.changed = Area::EMPTY;
            content.picture = Some(picture);
            content.dirty = false;
            content.held.take()
        };
        if let Some((buffer, damage)) = held {
            self.show_child(index, part, &surface, &buffer, damage);
            buffer.release();
        }
    }

    /// Live lost `window`'s picture (its textures were made again): send
    /// it whole, if the server has it.
    fn resend(&mut self, window: WindowId) {
        let Some(index) = self.windows.iter().position(|w| w.id == window) else {
            return;
        };
        if !self.windows[index].mapped {
            return;
        }
        if !self.windows[index].child_content.is_empty() || !self.windows[index].popups.is_empty() {
            // A tree frame kept a part Live does not hold: send every part
            // whose content the Floor can still lend again. A GPU commit
            // Live already gave back is the client's, so that part heals
            // with the client's next commit instead.
            let resendable = |content: &PartState| {
                (content.lent.is_none() && content.picture.is_some())
                    || content.gpu.as_ref().is_some_and(|(buffer, _)| {
                        buffer.is_alive()
                            && self
                                .gpu_ids
                                .get(&buffer.id())
                                .and_then(|id| self.gpu.get(id))
                                .is_some_and(|ledger| !ledger.released)
                    })
            };
            let root = resendable(&self.windows[index].content);
            let children: Vec<SurfacePartId> = self.windows[index]
                .child_content
                .iter()
                .filter(|(_, content)| resendable(content))
                .map(|(part, _)| *part)
                .collect();
            let w = &mut self.windows[index];
            if root {
                w.content.tree_presented = false;
            }
            for part in children {
                if let Some(content) = w.child_content.get_mut(&part) {
                    content.presented = false;
                }
            }
            self.pending_surface_frames.insert(window);
            return;
        }
        if let Some((buffer, commit)) = self.windows[index].content.gpu.clone() {
            // A buffer Live gave back is the client's again (it may be
            // drawing into it): the window waits for its next commit.
            let id = self.gpu_ids.get(&buffer.id()).copied();
            let held = id.is_some_and(|id| self.gpu.get(&id).is_some_and(|g| !g.released));
            let generation = self.windows[index].content.generation;
            let surface = self.windows[index].surface.clone();
            if buffer.is_alive()
                && held
                && let Some(id) = id
                && let Some(surface) = surface
            {
                self.gpu_sent.remove(&id);
                self.show_gpu(&surface, window, &buffer, id, commit, generation);
            }
            return;
        }
        if self.windows[index].content.lent.is_some() {
            return;
        }
        if let Some(mut picture) = self.windows[index].content.picture.take() {
            picture.changed = picture.whole();
            self.next_lend += 1;
            picture.lend = self.next_lend;
            self.windows[index].content.lent = Some(picture.lend);
            let client = self.windows[index].client;
            let generation = self.windows[index].content.generation;
            let part = self.windows[index]
                .surface
                .as_ref()
                .and_then(|surface| self.surface_parts.get(&surface.id()).copied());
            if let Some(part) = part {
                self.remember_lent_picture(
                    picture.lend,
                    client,
                    window,
                    part,
                    picture.pixels.len(),
                );
                let generation = if generation == 0 {
                    self.next_content_generation()
                } else {
                    generation
                };
                let layout = layout_of(&self.windows[index].content);
                self.send_root_frame(
                    window,
                    part,
                    generation,
                    layout,
                    SurfaceContent::Picture(picture),
                );
            }
        }
    }

    /// Whether an imported DMA-BUF matches the layouts Live advertised and
    /// the resource limits enforced by the protocol boundary.
    fn accepts_dmabuf(&self, dmabuf: &Dmabuf) -> bool {
        let format = dmabuf.format();
        let size = dmabuf.size();
        dmabuf_layout_admitted(
            &self.layouts,
            dmabuf.num_planes(),
            format.code as u32,
            u64::from(format.modifier),
            size.w,
            size.h,
        )
    }

    /// Return a DMA-BUF only after applying the same capability boundary used
    /// by the `linux-dmabuf-v1` importer. Commit paths must not infer support
    /// from the presence of a Smithay DMA-BUF object: an object can still be
    /// observed after a client sent an unsupported layout or plane count.
    fn admitted_dmabuf(&self, buffer: &WlBuffer) -> Option<Dmabuf> {
        let dmabuf = get_dmabuf(buffer).ok()?.clone();
        self.accepts_dmabuf(&dmabuf).then_some(dmabuf)
    }

    /// A conservative byte estimate of one imported DMA-BUF object. Multi-
    /// plane layouts use the full luma height for every stride, intentionally
    /// overestimating chroma storage so admission cannot undercharge a client.
    fn dmabuf_bytes(buffer: &WlBuffer) -> Option<usize> {
        let dmabuf = get_dmabuf(buffer).ok()?;
        let height = usize::try_from(dmabuf.size().h).ok()?;
        let mut total = 0usize;
        for stride in dmabuf.strides() {
            total = total.checked_add(usize::try_from(stride).ok()?.checked_mul(height)?)?;
        }
        (total != 0).then_some(total)
    }

    /// A new commit of GPU `buffer`: its number (given the first time)
    /// and the commit's. A new buffer is admitted only when its conservative
    /// byte estimate fits both the global and per-client budgets.
    fn next_commit(&mut self, buffer: &WlBuffer, client: ClientKey) -> Option<(u64, u64)> {
        self.admitted_dmabuf(buffer)?;
        if let Some(&id) = self.gpu_ids.get(&buffer.id()) {
            let gpu = self.gpu.get_mut(&id)?;
            gpu.commits += 1;
            gpu.released = false;
            return Some((id, gpu.commits));
        }

        let bytes = Self::dmabuf_bytes(buffer)?;
        if !self.gpu_budget.reserve(client, bytes) {
            tracing::warn!(
                ?client,
                bytes,
                limit = MAX_DMABUF_BYTES_PER_CLIENT,
                "floor: DMA-BUF storage budget exhausted"
            );
            return None;
        }
        self.next_gpu += 1;
        let id = self.next_gpu;
        self.gpu_ids.insert(buffer.id(), id);
        self.gpu.insert(
            id,
            GpuState {
                buffer: buffer.clone(),
                client,
                bytes,
                commits: 1,
                held: Vec::new(),
                released: false,
            },
        );
        Some((id, 1))
    }

    /// Send Live commit `commit` of GPU `buffer` (number `id`), committed
    /// on `surface` by `window`: its numbers, its plane the first time,
    /// and how it is shown. It is not released: Live says when it is
    /// done with it. Returns whether it was sent.
    fn show_gpu(
        &mut self,
        surface: &WlSurface,
        window: WindowId,
        buffer: &WlBuffer,
        id: u64,
        commit: u64,
        generation: u64,
    ) -> bool {
        let Some((gpu, offset)) = self.gpu_buffer(surface, buffer, id, commit) else {
            return false;
        };
        let Some(index) = self.windows.iter().position(|w| w.id == window) else {
            return false;
        };
        self.windows[index].offset = offset;
        let layout = layout_of(&self.windows[index].content);
        let root = self.surface_part_id(surface);
        self.send_root_frame(
            window,
            root,
            generation,
            layout,
            SurfaceContent::Buffer(gpu),
        );
        let presentation = self.take_presentation_callbacks(&[(surface.clone(), (0, 0))]);
        self.queue_presentation_callbacks(window, generation, presentation);
        true
    }

    /// Describe a DMA-BUF commit for a surface-tree frame. Plane transfer is
    /// centralized here so root and child parts share the same import ledger.
    fn gpu_buffer(
        &mut self,
        surface: &WlSurface,
        buffer: &WlBuffer,
        id: u64,
        commit: u64,
    ) -> Option<(GpuBuffer, (i32, i32))> {
        let dmabuf = self.admitted_dmabuf(buffer)?;
        let size = dmabuf.size();
        let format = dmabuf.format();
        let opaque = matches!(format.code, Fourcc::Xrgb8888 | Fourcc::Xbgr8888);
        let view = view_at(surface, (size.w, size.h), opaque)?;
        let planes = if self.gpu_sent.contains(&id) {
            None
        } else {
            let handles: Vec<_> = dmabuf.handles().collect();
            let offsets: Vec<_> = dmabuf.offsets().collect();
            let strides: Vec<_> = dmabuf.strides().collect();
            if handles.len() != dmabuf.num_planes()
                || offsets.len() != handles.len()
                || strides.len() != handles.len()
            {
                return None;
            }
            let planes: Option<Vec<_>> = handles
                .iter()
                .zip(offsets.iter().zip(strides.iter()))
                .map(|(fd, (&offset, &stride))| {
                    Some(DmabufPlane {
                        fd: fd.try_clone_to_owned().ok()?,
                        format: format.code as u32,
                        modifier: u64::from(format.modifier),
                        offset,
                        stride,
                    })
                })
                .collect();
            let planes = planes?;
            self.gpu_sent.insert(id);
            Some(planes)
        };
        let crop = view.crop;
        Some((
            GpuBuffer {
                id,
                commit,
                planes,
                size: (size.w.max(0).unsigned_abs(), size.h.max(0).unsigned_abs()),
                crop: Area {
                    x: crop.x,
                    y: crop.y,
                    width: crop.width,
                    height: crop.height,
                },
                logical: view.logical,
                opaque,
            },
            view.offset,
        ))
    }

    /// The render node opening now (0 without explicit sync).
    fn generation(&self) -> u64 {
        self.syncobj.as_ref().map_or(0, |s| s.generation)
    }

    /// Hold GPU buffer `id` for commit `commit` of `window`, sent to
    /// Live, with its `release` point, until Live gives it back.
    fn hold(&mut self, id: u64, commit: u64, window: WindowId, release: Option<DrmSyncPoint>) {
        let now = self.generation();
        let generation = self.applying.map_or(now, |g| g.min(now));
        let Some(g) = self.gpu.get_mut(&id) else {
            signal(release);
            return;
        };
        g.held.push(Held {
            commit,
            window,
            release,
            generation,
        });
        if g.held.len() > MAX_HELD {
            tracing::error!(
                id,
                commit,
                held = g.held.len(),
                "floor: GPU hold admission invariant violated"
            );
        }
    }

    /// Give back a DMA-BUF commit that never reached Live: signal its
    /// release point and release the buffer, unless Live still holds an
    /// earlier commit of it (that hold's return releases it) or `kept` is
    /// the same buffer committed again.
    fn drop_unsent_gpu(&mut self, unsent: Option<UnsentGpu>, kept: Option<&WlBuffer>) {
        let Some(UnsentGpu { buffer, release }) = unsent else {
            return;
        };
        signal(release);
        if kept.is_some_and(|kept| kept.id() == buffer.id()) {
            return;
        }
        let ledger = self
            .gpu_ids
            .get(&buffer.id())
            .copied()
            .and_then(|id| self.gpu.get_mut(&id));
        match ledger {
            Some(g) if !g.held.is_empty() || g.released => {}
            Some(g) => {
                g.released = true;
                g.buffer.release();
            }
            None => buffer.release(),
        }
    }

    /// Settle what unmapping gave up: the client's picture budget and its
    /// unsent DMA-BUF commits.
    fn settle_dropped(&mut self, client: ClientKey, dropped: Dropped) {
        if dropped.bytes != 0 {
            self.release_picture(client, dropped.bytes);
        }
        for unsent in dropped.unsent {
            self.drop_unsent_gpu(Some(unsent), None);
        }
    }

    /// Live is done with commit `upto` of GPU buffer `id` and the earlier
    /// ones of the same window: signal their release points, and tell
    /// the client once no commit holds the buffer.
    fn release_gpu(&mut self, id: u64, upto: u64) {
        self.release_gpu_for(id, upto, None);
    }

    /// Release commits returned inside a complete surface frame. Unlike the
    /// standalone Live release message, this path is scoped to the window
    /// whose frame carried the buffer, so a stale or malformed frame cannot
    /// release another window's in-flight commit.
    fn release_gpu_for(&mut self, id: u64, upto: u64, window: Option<WindowId>) {
        let target_window = {
            let Some(g) = self.gpu.get_mut(&id) else {
                return;
            };
            let Some(target_window) = g
                .held
                .iter()
                .find(|h| h.commit == upto && window.is_none_or(|window| h.window == window))
                .map(|h| h.window)
            else {
                return;
            };
            let (done, held): (Vec<Held>, Vec<Held>) = std::mem::take(&mut g.held)
                .into_iter()
                .partition(|h| h.window == target_window && h.commit <= upto);
            g.held = held;
            for h in done {
                signal(h.release);
            }
            if g.held.is_empty() && !g.released {
                g.released = true;
                g.buffer.release();
            }
            target_window
        };
        if self.window_needs_gpu_retry(target_window) {
            self.pending_surface_frames.insert(target_window);
        }
    }

    /// Whether a window has content deferred because its GPU hold budget was
    /// full. Releases wake the normal frame flush path instead of bypassing
    /// the complete-frame ownership protocol.
    fn window_needs_gpu_retry(&self, window: WindowId) -> bool {
        let Some(index) = self.windows.iter().position(|w| w.id == window) else {
            return false;
        };
        let root = &self.windows[index].content;
        (root.dirty && root.gpu.is_some())
            || self.windows[index]
                .child_content
                .values()
                .any(|content| content.dirty && content.gpu.is_some())
    }

    fn can_hold(&self, id: u64, additional: usize) -> bool {
        self.gpu
            .get(&id)
            .is_some_and(|gpu| gpu.held.len().saturating_add(additional) <= MAX_HELD)
    }

    /// Drop the waits `which` picks: their sources go and their release
    /// points are signalled (the commits will never be applied).
    fn drop_waits(&mut self, which: impl Fn(&Wait) -> bool) {
        let numbers: Vec<u64> = self
            .waits
            .iter()
            .filter(|(_, w)| which(w))
            .map(|(&n, _)| n)
            .collect();
        for n in numbers {
            if let Some(wait) = self.waits.remove(&n) {
                self.handle.remove(wait.token);
                signal(wait.release);
            }
        }
    }

    /// Open the render node again if it is due (see [`Syncobj`]), or set
    /// a timer when the last opening was too recent.
    fn reopen_if_due(&mut self) {
        let Some(syncobj) = self.syncobj.as_mut() else {
            return;
        };
        if !syncobj.due {
            return;
        }
        let since = syncobj.opened.elapsed();
        if since < REOPEN_GAP {
            if !syncobj.timer {
                syncobj.timer = true;
                let timer = Timer::from_duration(REOPEN_GAP - since);
                let set = self.handle.insert_source(timer, |_, (), data| {
                    if let Some(syncobj) = data.state.syncobj.as_mut() {
                        syncobj.timer = false;
                    }
                    data.state.reopen_if_due();
                    TimeoutAction::Drop
                });
                if set.is_err()
                    && let Some(syncobj) = self.syncobj.as_mut()
                {
                    syncobj.timer = false;
                }
            }
            return;
        }
        syncobj.due = false;
        syncobj.imports = 0;
        syncobj.opened = Instant::now();
        let file = match open_device(syncobj.dev) {
            Ok(file) => file,
            Err(e) => {
                tracing::debug!("floor server: render node not opened again: {e}");
                return;
            }
        };
        let device = DrmDeviceFd::new(DeviceFd::from(OwnedFd::from(file)));
        syncobj.state.update_device(device.clone());
        let old = std::mem::replace(&mut syncobj.device, device);
        syncobj.old.push((syncobj.generation, old));
        syncobj.generation += 1;
        self.prune_devices();
    }

    /// Close the earlier openings of the render node no waiting or held
    /// commit was made under.
    fn prune_devices(&mut self) {
        if self.syncobj.as_ref().is_none_or(|s| s.old.is_empty()) {
            return;
        }
        let oldest = self
            .waits
            .values()
            .map(|w| w.generation)
            .chain(
                self.gpu
                    .values()
                    .flat_map(|g| g.held.iter())
                    .filter(|h| h.release.is_some())
                    .map(|h| h.generation),
            )
            .min();
        if let Some(syncobj) = self.syncobj.as_mut() {
            syncobj
                .old
                .retain(|(generation, _)| oldest.is_some_and(|o| o <= *generation));
        }
    }

    /// Offer `linux-drm-syncobj-v1` on render node `dev` (a `dev_t`), if
    /// its device can wait on a point with an eventfd; otherwise clients
    /// keep implicit sync.
    fn offer_syncobj(&mut self, dev: u64) {
        if std::mem::replace(&mut self.syncobj_tried, true) {
            return;
        }
        let file = match open_device(dev) {
            Ok(file) => file,
            Err(e) => {
                tracing::info!("floor server: no explicit sync (render node: {e})");
                return;
            }
        };
        let device = DrmDeviceFd::new(DeviceFd::from(OwnedFd::from(file)));
        if !supports_syncobj_eventfd(&device) {
            tracing::info!("floor server: no explicit sync (no syncobj eventfd)");
            return;
        }
        let state = DrmSyncobjState::new::<ServerState>(&self.dh, device.clone());
        self.syncobj = Some(Syncobj {
            state,
            device,
            dev,
            generation: 0,
            old: Vec::new(),
            imports: 0,
            any: false,
            due: false,
            opened: Instant::now(),
            timer: false,
        });
    }

    /// Block the commit pending on `surface` until `point` is signalled;
    /// `release` is signalled if the commit is dropped. False when it
    /// cannot wait on it. A client with [`MAX_WAITS`] commits waiting
    /// already is cut off instead.
    fn wait_for_point(
        &mut self,
        surface: &WlSurface,
        point: &DrmSyncPoint,
        release: Option<DrmSyncPoint>,
    ) -> bool {
        let (Some(client), Some(key)) = (surface.client(), self.client_key(surface)) else {
            return false;
        };
        if self.waits.values().filter(|w| w.client == key).count() >= MAX_WAITS {
            tracing::info!("floor server: too many commits waiting: client cut off");
            client.kill(
                &self.dh,
                ProtocolError {
                    code: 2,
                    object_id: 1,
                    object_interface: "wl_display".to_owned(),
                    message: format!("more than {MAX_WAITS} commits wait on acquire points"),
                },
            );
            signal(release);
            return true;
        }
        let (blocker, source) = match point.generate_blocker() {
            Ok(made) => made,
            Err(e) => {
                tracing::debug!("floor server: cannot wait on an acquire point: {e}");
                return false;
            }
        };
        self.next_wait += 1;
        let n = self.next_wait;
        let inserted = self.handle.insert_source(source, move |(), _, data| {
            let wait = data.state.waits.remove(&n);
            data.state.applying = wait.map(|w| w.generation);
            let dh = data.state.dh.clone();
            data.state
                .client_compositor_state(&client)
                .blocker_cleared(&mut data.state, &dh);
            data.state.applying = None;
            Ok(())
        });
        match inserted {
            Ok(token) => {
                let generation = self.generation();
                self.waits.insert(
                    n,
                    Wait {
                        client: key,
                        surface: surface.id(),
                        token,
                        release,
                        generation,
                    },
                );
                add_blocker(surface, blocker);
                true
            }
            Err(_) => false,
        }
    }

    /// Offer `linux-dmabuf-v1` with `layouts` on `render_node` (the
    /// first time; later only the planes are sent again, Live's device
    /// having been made again).
    fn offer_dmabuf(&mut self, render_node: u64, layouts: Vec<DmabufLayout>) {
        self.gpu_sent.clear();
        if self.dmabuf_global.is_some() {
            return;
        }
        let layouts: Vec<DmabufLayout> = layouts
            .into_iter()
            .filter(|layout| layout.max_width != 0 && layout.max_height != 0)
            .collect();
        let formats: Vec<DrmFormat> = layouts
            .iter()
            .filter_map(|layout| {
                Some(DrmFormat {
                    code: Fourcc::try_from(layout.format).ok()?,
                    modifier: Modifier::from(layout.modifier),
                })
            })
            .collect();
        match DmabufFeedbackBuilder::new(render_node, formats).build() {
            Ok(feedback) => {
                let global = self
                    .dmabuf
                    .create_global_with_default_feedback::<ServerState>(&self.dh, &feedback);
                self.dmabuf_global = Some(global);
                self.layouts = layouts
                    .into_iter()
                    .map(|layout| {
                        (
                            (layout.format, layout.modifier),
                            (layout.plane_count, layout.max_width, layout.max_height),
                        )
                    })
                    .collect();
                self.offer_syncobj(render_node);
            }
            Err(e) => tracing::warn!("floor server: no dmabuf feedback: {e}"),
        }
    }

    /// Read what changed of `buffer` (`damage`, buffer pixels) into window
    /// `index`'s picture and lend it to Live (telling Live the window is
    /// open the first time). A buffer that cannot be read disconnects its
    /// client.
    fn show(&mut self, index: usize, buffer: &WlBuffer, damage: Area) {
        let Some(surface) = self.windows[index].surface.clone() else {
            return;
        };
        let Some(view) = view_of(&surface, buffer) else {
            return;
        };
        let client = self.windows[index].client;
        let window = self.windows[index].id;
        let part = self.surface_part_id(&surface);
        let w = &mut self.windows[index];
        let (width, height) = (view.crop.width, view.crop.height);
        let whole = std::mem::take(&mut w.content.whole);
        let (kept, discarded) = match w.content.picture.take() {
            Some(picture) if picture.width == width && picture.height == height && !whole => {
                (Some(picture), 0)
            }
            Some(picture) => (None, picture.pixels.len()),
            None => (None, 0),
        };
        if discarded != 0 {
            self.release_picture(client, discarded);
        }
        let (mut picture, area) = match kept {
            Some(p) => (p, view.crop.damage(damage)),
            None => {
                let Some(p) = self.allocate_picture(client, width, height) else {
                    tracing::warn!(
                        ?client,
                        width,
                        height,
                        "floor: shared-memory picture budget exhausted"
                    );
                    buffer.post_error(2u32, "shared-memory picture budget exhausted");
                    return;
                };
                let all = p.whole();
                (p, all)
            }
        };
        match shm::read_into(buffer, view.crop, area, &mut picture, &mut self.scratch) {
            Ok(()) => {}
            Err(ReadError::Foreign) => {
                self.release_picture(client, picture.pixels.len());
                return;
            }
            Err(ReadError::Io(e)) => {
                self.release_picture(client, picture.pixels.len());
                tracing::info!("floor server: unreadable buffer ({e}): client disconnected");
                buffer.post_error(2u32, format!("the buffer cannot be read: {e}"));
                return;
            }
        }
        picture.opaque = view.opaque;
        picture.logical = view.logical;
        picture.changed = picture.changed.union(area);
        let w = &mut self.windows[index];
        w.offset = view.offset;
        w.content.offset = view.offset;
        w.content.view = Some(view);
        let id = w.id;
        let was_mapped = w.mapped;
        if !was_mapped {
            self.activate_layer(index);
            self.windows[index].mapped = true;
            self.tell_opened(index, view.logical);
        }
        self.next_lend += 1;
        picture.lend = self.next_lend;
        self.windows[index].content.lent = Some(picture.lend);
        self.windows[index].content.dirty = true;
        if self.pending_surface_frames.contains(&id) {
            self.windows[index].content.picture = Some(picture);
            self.windows[index].content.lent = None;
        } else {
            self.remember_lent_picture(picture.lend, client, window, part, picture.pixels.len());
            let generation = self.next_content_generation();
            self.windows[index].content.generation = generation;
            let presentation = self.take_presentation_callbacks(&[(surface.clone(), (0, 0))]);
            self.queue_presentation_callbacks(id, generation, presentation);
            let layout = layout_of(&self.windows[index].content);
            self.send_root_frame(
                id,
                part,
                generation,
                layout,
                SurfaceContent::Picture(picture),
            );
        }
    }

    /// Apply one child commit to its persistent part ledger. This is called
    /// from the surface's own commit callback; traversing the whole tree here
    /// would re-enter Smithay's surface-tree lock.
    fn collect_child(&mut self, index: usize, surface: &WlSurface) {
        let part = self.ensure_child_part(index, surface);
        let (assignment, damage) = take_commit(surface);
        let release = with_states(surface, release_of);
        match assignment {
            Some(BufferAssignment::NewBuffer(buffer))
                if self.admitted_dmabuf(&buffer).is_some() =>
            {
                self.set_popup_mapped(surface, true);
                let client = self.windows[index].client;
                let Some((_id, commit)) = self.next_commit(&buffer, client) else {
                    signal(release);
                    buffer.release();
                    return;
                };
                let view = self
                    .admitted_dmabuf(&buffer)
                    .and_then(|dmabuf| view_at(surface, (dmabuf.size().w, dmabuf.size().h), false));
                let offset = view.map_or((0, 0), |view| view.offset);
                let bytes = self.windows[index]
                    .child_content
                    .get_mut(&part)
                    .and_then(|content| content.picture.take())
                    .map_or(0, |picture| picture.pixels.len());
                if bytes != 0 {
                    self.release_picture(client, bytes);
                }
                let Some(content) = self.windows[index].child_content.get_mut(&part) else {
                    tracing::error!(
                        ?part,
                        "floor: child DMA-BUF ledger disappeared during commit"
                    );
                    self.drop_unsent_gpu(Some(UnsentGpu { buffer, release }), None);
                    return;
                };
                let replaced = content.set_gpu(buffer.clone(), commit, release);
                content.offset = offset;
                content.view = view;
                self.drop_unsent_gpu(replaced, Some(&buffer));
            }
            Some(BufferAssignment::NewBuffer(buffer)) if get_dmabuf(&buffer).is_ok() => {
                tracing::warn!(?part, "floor: rejected unsupported child DMA-BUF commit");
                signal(release);
                buffer.release();
            }
            Some(BufferAssignment::NewBuffer(buffer)) => {
                self.set_popup_mapped(surface, true);
                let unsent = self.windows[index]
                    .child_content
                    .get_mut(&part)
                    .and_then(PartState::clear_gpu);
                self.drop_unsent_gpu(unsent, None);
                let waiting = self.windows[index]
                    .child_content
                    .get(&part)
                    .is_some_and(|content| content.lent.is_some());
                if waiting {
                    let Some(content) = self.windows[index].child_content.get_mut(&part) else {
                        tracing::error!(?part, "floor: child SHM ledger disappeared while lent");
                        signal(release);
                        buffer.release();
                        return;
                    };
                    if let Some((older, previous_damage)) = content.held.take() {
                        older.release();
                        content.held = Some((buffer, previous_damage.union(damage)));
                    } else {
                        content.held = Some((buffer, damage));
                    }
                } else {
                    self.show_child(index, part, surface, &buffer, damage);
                    buffer.release();
                }
                signal(release);
            }
            Some(BufferAssignment::Removed) => {
                self.set_popup_mapped(surface, false);
                signal(release);
                let client = self.windows[index].client;
                let dropped = self.windows[index]
                    .child_content
                    .get_mut(&part)
                    .map(PartState::unmap)
                    .unwrap_or_default();
                self.settle_dropped(client, dropped);
            }
            None => {
                signal(release);
                if let Some(content) = self.windows[index].child_content.get_mut(&part) {
                    let previous = content.view;
                    let refreshed =
                        previous.and_then(|view| view_at(surface, view.buffer_size, view.opaque));
                    content.view = refreshed;
                    content.offset = geometry_offset(surface);
                }
            }
        }
    }

    /// Read one child surface's SHM buffer into its persistent part ledger.
    /// The picture is not lent yet; the frame builder will transfer it when
    /// a complete snapshot is ready.
    fn show_child(
        &mut self,
        index: usize,
        part: SurfacePartId,
        surface: &WlSurface,
        buffer: &WlBuffer,
        damage: Area,
    ) {
        let Some(view) = view_of(surface, buffer) else {
            return;
        };
        let client = self.windows[index].client;
        let (kept, discarded) = {
            let Some(content) = self.windows[index].child_content.get_mut(&part) else {
                tracing::error!(?part, "floor: child SHM ledger disappeared before read");
                return;
            };
            let whole = std::mem::take(&mut content.whole);
            match content.picture.take() {
                Some(picture)
                    if picture.width == view.crop.width
                        && picture.height == view.crop.height
                        && !whole =>
                {
                    (Some(picture), 0)
                }
                Some(picture) => (None, picture.pixels.len()),
                None => (None, 0),
            }
        };
        if discarded != 0 {
            self.release_picture(client, discarded);
        }
        let (mut picture, area) = match kept {
            Some(picture) => (picture, view.crop.damage(damage)),
            None => {
                let Some(picture) =
                    self.allocate_picture(client, view.crop.width, view.crop.height)
                else {
                    tracing::warn!(
                        ?client,
                        width = view.crop.width,
                        height = view.crop.height,
                        "floor: shared-memory picture budget exhausted"
                    );
                    buffer.post_error(2u32, "shared-memory picture budget exhausted");
                    return;
                };
                let all = picture.whole();
                (picture, all)
            }
        };
        match shm::read_into(buffer, view.crop, area, &mut picture, &mut self.scratch) {
            Ok(()) => {}
            Err(ReadError::Foreign) => {
                self.release_picture(client, picture.pixels.len());
                return;
            }
            Err(ReadError::Io(e)) => {
                self.release_picture(client, picture.pixels.len());
                tracing::info!("floor server: unreadable child buffer ({e}); client disconnected");
                buffer.post_error(2u32, format!("the buffer cannot be read: {e}"));
                return;
            }
        }
        picture.opaque = view.opaque;
        picture.logical = view.logical;
        picture.changed = picture.changed.union(area);
        let Some(content) = self.windows[index].child_content.get_mut(&part) else {
            tracing::error!(?part, "floor: child SHM ledger disappeared after read");
            self.release_picture(client, picture.pixels.len());
            return;
        };
        content.picture = Some(picture);
        content.offset = view.offset;
        content.view = Some(view);
        content.dirty = true;
    }

    /// Release every buffer a subsurface or popup of this tree attached:
    /// their pictures are not shown yet.
    fn release_children(root: &WlSurface) {
        if !walk_surface_tree_bounded(root, |surface| {
            if surface != root {
                with_states(surface, |states| {
                    let release = release_of(states);
                    if let (Some(BufferAssignment::NewBuffer(buffer)), _) = commit_of(states) {
                        buffer.release();
                    }
                    signal(release);
                });
            }
        }) {
            tracing::warn!(
                limit = MAX_SURFACE_TREE_NODES,
                "floor: child release walk truncated"
            );
        }
    }

    fn layer_cached_state(surface: &WlSurface) -> LayerSurfaceCachedState {
        with_states(surface, |states| {
            let mut cached = states.cached_state.get::<LayerSurfaceCachedState>();
            *cached.current()
        })
    }

    fn layer_configured(surface: &WlSurface) -> bool {
        with_states(surface, |states| {
            states
                .data_map
                .get::<LayerSurfaceData>()
                .and_then(|data| data.lock().ok())
                .is_some_and(|data| data.configured)
        })
    }

    fn layer_initial_configure_sent(surface: &WlSurface) -> bool {
        with_states(surface, |states| {
            states
                .data_map
                .get::<LayerSurfaceData>()
                .and_then(|data| data.lock().ok())
                .is_some_and(|data| data.initial_configure_sent)
        })
    }

    fn layer_rank(layer: WlrLayer) -> u8 {
        match layer {
            WlrLayer::Background => 0,
            WlrLayer::Bottom => 1,
            WlrLayer::Top => 2,
            WlrLayer::Overlay => 3,
        }
    }

    /// Recompute every layer surface as one output transaction. The ordered
    /// arrangement is kept in Floor, while only detached placement crosses
    /// to Live. A client can change anchors, margins, size, layer or
    /// exclusive zone in one commit; all surfaces are then configured from
    /// the same work-area snapshot.
    fn arrange_layers(&mut self) {
        let Ok(mut arrangement) = LayerArrangement::new(self.output_size.into()) else {
            tracing::error!(output = ?self.output_size, "floor: invalid layer output size");
            return;
        };
        let mut indexes: Vec<(u8, usize)> = self
            .windows
            .iter()
            .enumerate()
            .filter_map(|(index, window)| {
                window
                    .layer
                    .as_ref()
                    .filter(|layer| layer.active)
                    .map(|layer| (Self::layer_rank(layer.layer), index))
            })
            .collect();
        indexes.sort_unstable();

        for (_, index) in indexes {
            let Some(surface) = self.windows[index].surface.clone() else {
                continue;
            };
            let cached = Self::layer_cached_state(&surface);
            let geometry = match arrangement.arrange(
                cached.size,
                cached.anchor,
                cached.margin,
                cached.exclusive_zone,
            ) {
                Ok(geometry) => geometry,
                Err(error) => {
                    tracing::warn!(
                        window = ?self.windows[index].id,
                        error = ?error,
                        "floor: layer surface has no valid output geometry"
                    );
                    continue;
                }
            };
            let changed = self.windows[index]
                .layer
                .as_ref()
                .and_then(|layer| layer.geometry)
                != Some(geometry.rect);
            let layer = match &self.windows[index].shell {
                Shell::Layer(layer) => layer.clone(),
                Shell::Xdg(_) | Shell::X11(_) | Shell::InputMethod(_) | Shell::DndIcon(_) => {
                    continue;
                }
            };
            layer.with_pending_state(|state| state.size = Some(geometry.rect.size));
            if layer.has_pending_changes() {
                layer.send_pending_configure();
            }
            if let Some(metadata) = self.windows[index].layer.as_mut() {
                metadata.geometry = Some(geometry.rect);
            }
            self.windows[index].position = (geometry.rect.loc.x, geometry.rect.loc.y);
            if changed && self.windows[index].mapped {
                self.tell_layer(index);
            }
        }
        self.update_keyboard_focus();
    }

    /// Tell Live the current placement of a mapped layer surface. Content
    /// ownership remains in the ordinary per-window generation ledger.
    fn tell_layer(&mut self, index: usize) {
        let Some(metadata) = self.windows[index].layer.as_ref() else {
            return;
        };
        let Some(rect) = metadata.geometry else {
            return;
        };
        let kind = match metadata.layer {
            WlrLayer::Background => LayerSurfaceKind::Background,
            WlrLayer::Bottom => LayerSurfaceKind::Bottom,
            WlrLayer::Top => LayerSurfaceKind::Top,
            WlrLayer::Overlay => LayerSurfaceKind::Overlay,
        };
        let id = self.windows[index].id;
        let client = self.windows[index].client;
        tracing::trace!(
            window = ?id,
            client = ?client,
            namespace = %metadata.namespace,
            ?kind,
            rect = ?rect,
            "floor: layer surface placement"
        );
        self.out.send(FromFloor::Layer {
            window: id,
            client,
            layer: kind,
            x: rect.loc.x,
            y: rect.loc.y,
            size: (rect.size.w as u32, rect.size.h as u32),
        });
    }

    /// Re-admit a layer before mapping its next buffer. The surface must be
    /// included in the transaction while still unmapped so its geometry is
    /// current when the first `FromFloor::Layer` message is emitted.
    fn activate_layer(&mut self, index: usize) {
        if self.windows[index].layer.is_none() {
            return;
        }
        if let Some(layer) = self.windows[index].layer.as_mut() {
            layer.active = true;
        }
        self.arrange_layers();
    }

    /// Tell Live window `index` is open at `size`, then what it asked
    /// for before (fullscreen). An overlay is told as one.
    fn tell_opened(&mut self, index: usize, size: (u32, u32)) {
        if self.windows[index].layer.is_some() {
            self.tell_layer(index);
            self.update_keyboard_focus();
            return;
        }
        if self.windows[index].overlay {
            return match &self.windows[index].shell {
                Shell::InputMethod(_) => self.tell_input_method_popup(index, size),
                Shell::DndIcon(_) => self.tell_dnd_icon(index, size),
                Shell::Xdg(_) | Shell::X11(_) | Shell::Layer(_) => self.tell_overlay(index, size),
            };
        }
        if let Some(opened) = self.opened(index, size) {
            self.out.send(opened);
        }
        let w = &mut self.windows[index];
        if w.wants_fullscreen.take() == Some(true) {
            w.force = true;
            self.out.send(FromFloor::Fullscreen {
                window: w.id,
                fullscreen: true,
            });
        }
    }

    /// Window `surface` asks to be fullscreen or not: Live is told (it
    /// answers with a configure, which goes even if nothing changed); a
    /// window not mapped yet tells it once it is.
    fn ask_fullscreen(&mut self, shell: &Shell, fullscreen: bool) {
        let Some(w) = self.windows.iter_mut().find(|w| match (&w.shell, shell) {
            (Shell::Xdg(a), Shell::Xdg(b)) => a == b,
            (Shell::X11(a), Shell::X11(b)) => a == b,
            (Shell::Layer(a), Shell::Layer(b)) => a == b,
            (Shell::InputMethod(a), Shell::InputMethod(b)) => a == b,
            (Shell::DndIcon(a), Shell::DndIcon(b)) => a == b,
            _ => false,
        }) else {
            return;
        };
        if w.overlay {
            return;
        }
        if !w.mapped {
            w.wants_fullscreen = Some(fullscreen);
            return;
        }
        w.force = true;
        self.out.send(FromFloor::Fullscreen {
            window: w.id,
            fullscreen,
        });
    }

    fn opened(&self, index: usize, size: (u32, u32)) -> Option<FromFloor> {
        let w = &self.windows[index];
        let toplevel = match &w.shell {
            Shell::Xdg(t) => t,
            Shell::X11(x) => return Some(opened_x11(w.id, w.client, x, size)),
            Shell::Layer(_) | Shell::InputMethod(_) | Shell::DndIcon(_) => return None,
        };
        let surface = toplevel.wl_surface();
        let (title, app_id, min, max) = with_states(surface, |states| {
            let (title, app_id) = states
                .data_map
                .get::<XdgToplevelSurfaceData>()
                .and_then(|d| d.lock().ok())
                .map(|d| (d.title.clone(), d.app_id.clone()))
                .unwrap_or_default();
            let mut cached = states.cached_state.get::<SurfaceCachedState>();
            let current = cached.current();
            let size = |s: smithay::utils::Size<i32, smithay::utils::Logical>| {
                (s.w.max(0).unsigned_abs(), s.h.max(0).unsigned_abs())
            };
            (
                title,
                app_id,
                size(current.min_size),
                size(current.max_size),
            )
        });
        Some(FromFloor::Opened {
            window: w.id,
            client: w.client,
            title: title.unwrap_or_default(),
            app_id: app_id.unwrap_or_default(),
            size,
            min,
            max,
        })
    }

    fn toplevel_text(&self, surface: &ToplevelSurface, title: bool) -> String {
        with_states(surface.wl_surface(), |states| {
            states
                .data_map
                .get::<XdgToplevelSurfaceData>()
                .and_then(|d| d.lock().ok())
                .and_then(|d| {
                    if title {
                        d.title.clone()
                    } else {
                        d.app_id.clone()
                    }
                })
                .unwrap_or_default()
        })
    }

    fn set_server_side(toplevel: &ToplevelSurface) {
        toplevel.with_pending_state(|s| s.decoration_mode = Some(DecorationMode::ServerSide));
        if toplevel.is_initial_configure_sent() {
            toplevel.send_pending_configure();
        }
    }
}

#[cfg(test)]
mod presentation_callback_drain_tests {
    use std::collections::BTreeMap;

    use super::{drain_up_to, insert_presentation_batch, superseded_presentation_generations};

    #[test]
    fn draining_empty_callbacks_with_full_limit_is_safe() {
        let mut callbacks: Vec<()> = Vec::new();

        assert!(drain_up_to(&mut callbacks, 256).next().is_none());
        assert!(callbacks.is_empty());
    }

    #[test]
    fn draining_short_list_with_full_limit_drains_only_available_items() {
        let mut callbacks = vec![1, 2];

        assert_eq!(drain_up_to(&mut callbacks, 256).collect::<Vec<_>>(), [1, 2]);
        assert!(callbacks.is_empty());
    }

    #[test]
    fn draining_up_to_limit_preserves_the_remainder() {
        let mut callbacks = vec![1, 2, 3, 4];

        assert_eq!(drain_up_to(&mut callbacks, 2).collect::<Vec<_>>(), [1, 2]);
        assert_eq!(callbacks, [3, 4]);
    }

    #[test]
    fn presentation_generation_order_never_selects_a_future_commit() {
        let mut batches = BTreeMap::new();
        batches.insert(10, ());
        batches.insert(11, ());

        assert_eq!(superseded_presentation_generations(&batches, 10), [10]);
        assert_eq!(superseded_presentation_generations(&batches, 11), [10, 11]);
        assert_eq!(superseded_presentation_generations(&batches, 9), []);
    }

    #[test]
    fn same_generation_callbacks_are_merged_for_a_resend() {
        let mut batches = BTreeMap::new();
        assert_eq!(
            insert_presentation_batch(&mut batches, 7, vec![1, 2], 2),
            None
        );
        assert_eq!(insert_presentation_batch(&mut batches, 7, vec![3], 2), None);
        assert_eq!(batches.get(&7), Some(&vec![1, 2, 3]));
    }

    #[test]
    fn new_generations_evict_only_the_oldest_bounded_batch() {
        let mut batches = BTreeMap::new();
        insert_presentation_batch(&mut batches, 7, vec![7], 2);
        insert_presentation_batch(&mut batches, 9, vec![9], 2);
        assert_eq!(
            insert_presentation_batch(&mut batches, 11, vec![11], 2),
            Some(vec![7])
        );
        assert_eq!(batches.keys().copied().collect::<Vec<_>>(), [9, 11]);
    }

    #[test]
    fn zero_limit_discards_without_growing_the_ledger() {
        let mut batches = BTreeMap::new();
        assert_eq!(
            insert_presentation_batch(&mut batches, 7, vec![1, 2], 0),
            Some(vec![1, 2])
        );
        assert!(batches.is_empty());
    }
}

impl CompositorHandler for ServerState {
    fn compositor_state(&mut self) -> &mut CompositorState {
        &mut self.compositor
    }

    fn client_compositor_state<'a>(&self, client: &'a Client) -> &'a CompositorClientState {
        if let Some(data) = client.get_data::<ClientState>() {
            return &data.compositor;
        }
        match client.get_data::<smithay::xwayland::XWaylandClientData>() {
            Some(data) => &data.compositor_state,
            // Every other client is inserted with a ClientState.
            None => {
                static FALLBACK: std::sync::OnceLock<CompositorClientState> =
                    std::sync::OnceLock::new();
                FALLBACK.get_or_init(CompositorClientState::default)
            }
        }
    }

    fn new_surface(&mut self, surface: &WlSurface) {
        self.surface_part_id(surface);
        self.surfaces.insert(surface.id(), surface.clone());
        // A GPU buffer is used once the client's GPU finished drawing it;
        // until then the commit waits. With explicit sync the commit's
        // acquire point says when (it is signalled); without, its file
        // polls readable then (implicit sync).
        // A commit waiting on a point never comes once its surface is
        // gone: its source goes, and its release point is signalled.
        add_destruction_hook::<Self, _>(surface, |state, surface| {
            let object = surface.id();
            state.surfaces.remove(&object);
            if let Some(part_id) = state.surface_parts.remove(&object) {
                let mut changed_window = None;
                let mut destroyed_window = None;
                let mut destroyed_dnd_icon = None;
                let mut released = Vec::new();
                for window in &mut state.windows {
                    if window
                        .surface
                        .as_ref()
                        .is_some_and(|root| root.id() == object)
                    {
                        destroyed_window = Some(window.id);
                        if matches!(&window.shell, Shell::DndIcon(_)) {
                            destroyed_dnd_icon = Some((window.id, window.client, window.mapped));
                        }
                        let mut dropped = window.content.unmap();
                        for (_, mut part) in window.child_content.drain() {
                            dropped.add(part.unmap());
                        }
                        released.push((window.client, dropped));
                    } else if let Some(mut part) = window.child_content.remove(&part_id) {
                        released.push((window.client, part.unmap()));
                        changed_window = Some(window.id);
                    }
                    if let Some(popup_index) = window
                        .popups
                        .iter()
                        .position(|popup| popup.surface.wl_surface().id() == object)
                    {
                        let parents = popup_parents(window.surface.as_ref(), &window.popups);
                        let old = std::mem::take(&mut window.popups);
                        let mut retained = Vec::with_capacity(old.len());
                        let mut removed = 0usize;
                        for (index, popup) in old.into_iter().enumerate() {
                            let in_subtree = index == popup_index
                                || popup_descends_from(&parents, index, popup_index)
                                    .is_some_and(|descendant| descendant);
                            if in_subtree {
                                removed += 1;
                            } else {
                                retained.push(popup);
                            }
                        }
                        window.popups = retained;
                        changed_window = Some(window.id);
                        if removed > 1 {
                            tracing::debug!(
                                window = ?window.id,
                                removed,
                                "floor: removed popup subtree after parent destruction"
                            );
                        }
                    }
                }
                for (client, dropped) in released {
                    state.settle_dropped(client, dropped);
                }
                if let Some(window) = destroyed_window {
                    state.forget_surface_frame_state(window);
                }
                if let Some((window, client, mapped)) = destroyed_dnd_icon {
                    if let Some(index) = state
                        .windows
                        .iter()
                        .position(|candidate| candidate.id == window)
                    {
                        let window = state.windows.remove(index);
                        if let Some(surface) = window.surface.as_ref() {
                            state.output.leave(surface);
                        }
                    }
                    state.forget_surface_frame_state(window);
                    if mapped {
                        state.out.send(FromFloor::Closed(window));
                    }
                    tracing::debug!(?window, ?client, "floor: drag icon surface destroyed");
                }
                if let Some(window) = changed_window {
                    state.pending_surface_frames.insert(window);
                }
            }
            let id = surface.id();
            if state.popup_grab.as_ref().is_some_and(PopupGrab::has_ended) {
                state.popup_grab = None;
            }
            state.drop_waits(|w| w.surface == id);
            if let Some(kept) = state.unpaired.remove(&id) {
                kept.drop_now();
            }
        });
        add_pre_commit_hook::<Self, _>(surface, |state, _dh, surface| {
            let (dmabuf, acquire, release, unsynced) = with_states(surface, |states| {
                let mut attributes = states.cached_state.get::<SurfaceAttributes>();
                let buffer = match attributes.pending().buffer.as_ref() {
                    Some(BufferAssignment::NewBuffer(buffer)) => Some(buffer.clone()),
                    _ => None,
                };
                let dmabuf = buffer.as_ref().and_then(|b| get_dmabuf(b).cloned().ok());
                let mut points = states.cached_state.get::<DrmSyncobjCachedState>();
                let pending = points.pending();
                let acquire = pending.acquire_point.clone();
                let release = pending.release_point.clone();
                let no_points = acquire.is_none() && release.is_none();
                // A surface with explicit sync must have both points with
                // every buffer (Smithay checks the other cases).
                let unsynced = if buffer.is_some() && no_points {
                    states
                        .data_map
                        .get::<RefCell<Option<WpLinuxDrmSyncobjSurfaceV1>>>()
                        .and_then(|cell| cell.try_borrow().ok().and_then(|s| s.clone()))
                } else {
                    None
                };
                (dmabuf, acquire, release, unsynced)
            });
            if let Some(syncobj) = unsynced {
                syncobj.post_error(
                    SyncobjError::NoAcquirePoint,
                    "a buffer without an acquire point",
                );
                return;
            }
            let Some(dmabuf) = dmabuf else {
                return;
            };
            if let Some(acquire) = acquire
                && state.wait_for_point(surface, &acquire, release)
            {
                return;
            }
            let Ok((blocker, source)) = dmabuf.generate_blocker(Interest::READ) else {
                // Already done.
                return;
            };
            let Some(client) = surface.client() else {
                return;
            };
            let inserted = state.handle.insert_source(source, move |(), _, data| {
                let dh = data.state.dh.clone();
                data.state
                    .client_compositor_state(&client)
                    .blocker_cleared(&mut data.state, &dh);
                Ok(())
            });
            if inserted.is_ok() {
                add_blocker(surface, blocker);
            }
        });
    }

    fn commit(&mut self, surface: &WlSurface) {
        if self.cut_off(surface) {
            // A protocol error in this commit (Smithay applies it all the
            // same): nothing of it is shown.
            return;
        }
        let transform = with_states(surface, |states| {
            states
                .cached_state
                .get::<SurfaceAttributes>()
                .current()
                .buffer_transform
        });
        if transform != wl_output::Transform::Normal {
            surface.post_error(
                wl_surface::Error::InvalidTransform,
                "buffer transforms are not supported",
            );
            return;
        }
        self.popup_manager.commit(surface);
        // XDG popups are shell children, not compositor-tree children. Use
        // the server-owned popup registry to associate their commits with
        // the parent toplevel before falling back to Smithay's subsurface
        // root traversal.
        let root = match self
            .windows
            .iter()
            .find(|window| {
                window
                    .popups
                    .iter()
                    .any(|popup| popup.surface.wl_surface() == surface)
            })
            .and_then(|window| window.surface.clone())
        {
            Some(root) => root,
            None => match root_of(surface) {
                Some(root) => root,
                None => {
                    tracing::warn!(
                        limit = MAX_SURFACE_TREE_NODES,
                        "floor: rejecting surface request with an over-deep parent chain"
                    );
                    surface.post_error(
                        wl_surface::Error::InvalidSize,
                        "surface tree exceeds the compositor work limit",
                    );
                    return;
                }
            },
        };
        let Some(index) = self.index_of(&root) else {
            Self::release_children(&root);
            // An X11 window's surface not associated yet keeps its buffer.
            if surface == &root && self.keep_unpaired(&root) {
                return;
            }
            // A popup or a surface with no role: its picture is not shown.
            signal(with_states(&root, release_of));
            if let (Some(BufferAssignment::NewBuffer(buffer)), _) = take_commit(&root) {
                buffer.release();
            }
            return;
        };
        if self.windows[index].layer.is_some() && surface == &root {
            let layer = match &self.windows[index].shell {
                Shell::Layer(layer) => layer.clone(),
                Shell::Xdg(_) | Shell::X11(_) | Shell::InputMethod(_) | Shell::DndIcon(_) => {
                    return;
                }
            };
            if !Self::layer_initial_configure_sent(&root) {
                self.arrange_layers();
                return;
            }
            if !Self::layer_configured(&root) {
                layer.ensure_configured();
                return;
            }
            self.arrange_layers();
        }
        if surface != &root {
            if surface_parent_chain_exceeds_depth(surface) {
                tracing::warn!(
                    limit = MAX_SURFACE_TREE_DEPTH,
                    "floor: rejecting surface commit with an over-deep parent chain"
                );
                // wl_surface has no dedicated tree-depth error. InvalidSize
                // is the closest standard resource-state error and, more
                // importantly, terminates the untrusted client before
                // Smithay's recursive effective-sync helper is entered.
                surface.post_error(
                    wl_surface::Error::InvalidSize,
                    "surface tree exceeds the compositor depth limit",
                );
                return;
            }
            if is_sync_subsurface(surface) {
                return;
            }
            self.set_popup_mapped(surface, true);
            self.collect_child(index, surface);
            // A desynchronized subsurface becomes visible on its own
            // commit. Publish a complete tree snapshot even when the root
            // surface is idle; otherwise the child update is stranded until
            // an unrelated parent commit.
            self.pending_surface_frames.insert(self.windows[index].id);
            return;
        }
        let children: Vec<WlSurface> = self
            .surfaces
            .values()
            .filter(|candidate| {
                candidate.id() != root.id()
                    && root_of(candidate)
                        .is_some_and(|candidate_root| candidate_root.id() == root.id())
            })
            .cloned()
            .collect();
        if !children.is_empty() {
            self.pending_surface_frames.insert(self.windows[index].id);
        }
        for child in children {
            self.collect_child(index, &child);
        }
        if let Some(toplevel) = self.windows[index].toplevel()
            && !toplevel.is_initial_configure_sent()
        {
            // The client chooses its first size; Live sizes it once open.
            toplevel.send_configure();
        }
        // A commit after acking the configure sent answers it: what waited
        // goes now.
        let w = &mut self.windows[index];
        if let (Some((sent, _)), Some(acked)) = (w.configured, w.acked)
            && acked.is_no_older_than(&sent)
        {
            w.configured = None;
            if w.waiting {
                self.send_configure(index);
            }
        }
        let (assignment, damage) = take_commit(&root);
        // A callback-only commit has no new content for the legacy path to
        // carry. Publish a keep-only control frame so Live can return the
        // callback on its next render, while a first buffer commit continues
        // through the normal picture/Buffer path.
        let callback_only = assignment.is_none()
            && with_states(&root, |states| {
                let mut attributes = states.cached_state.get::<SurfaceAttributes>();
                !attributes.current().frame_callbacks.is_empty()
            });
        if callback_only {
            self.pending_surface_frames.insert(self.windows[index].id);
        }
        // Kept with a GPU buffer Live was sent; any other is signalled
        // at once (the buffer is read or let go now).
        let release = with_states(&root, release_of);
        self.apply(index, &root, assignment, damage, release);
        if self.windows[index].mapped && matches!(self.windows[index].shell, Shell::DndIcon(_)) {
            self.tell_dnd_icon(index, (1, 1));
        }
    }
}
delegate_compositor!(ServerState);
delegate_fifo!(ServerState);
delegate_presentation!(ServerState);

impl ServerState {
    /// Carry out what window `index`'s surface `root` committed: its
    /// buffer (`assignment`, with `damage` and the commit's `release`
    /// point).
    fn apply(
        &mut self,
        index: usize,
        root: &WlSurface,
        assignment: Option<BufferAssignment>,
        damage: Area,
        release: Option<DrmSyncPoint>,
    ) {
        if matches!(self.windows[index].shell, Shell::DndIcon(_)) {
            self.windows[index].dnd_offset = dnd_buffer_offset(root);
            if let Some(position) =
                dnd_icon_position(self.pointer_position, self.windows[index].dnd_offset)
            {
                self.windows[index].position = position;
            } else {
                tracing::warn!(
                    window = ?self.windows[index].id,
                    pointer = ?self.pointer_position,
                    offset = ?self.windows[index].dnd_offset,
                    "floor: rejected overflowing drag-icon position"
                );
            }
        }
        match assignment {
            Some(BufferAssignment::NewBuffer(buffer))
                if self.admitted_dmabuf(&buffer).is_some() =>
            {
                let window = self.windows[index].id;
                let tree_frame = self.surface_tree_signature(index).len() > 1;
                if !tree_frame {
                    self.pending_surface_frames.remove(&window);
                }
                let client = self.windows[index].client;
                let Some((number, commit)) = self.next_commit(&buffer, client) else {
                    signal(release);
                    buffer.release();
                    return;
                };
                let bytes = self.windows[index]
                    .content
                    .picture
                    .take()
                    .map_or(0, |picture| picture.pixels.len());
                if bytes != 0 {
                    self.release_picture(client, bytes);
                }
                let view = self
                    .admitted_dmabuf(&buffer)
                    .map(|d| d.size())
                    .and_then(|size| view_at(root, (size.w, size.h), false));
                let Some(view) = view else {
                    self.drop_unsent_gpu(Some(UnsentGpu { buffer, release }), None);
                    return;
                };
                if !self.windows[index].mapped {
                    self.activate_layer(index);
                    self.windows[index].mapped = true;
                    self.tell_opened(index, view.logical);
                }
                self.windows[index].offset = view.offset;
                self.windows[index].content.offset = view.offset;
                self.windows[index].content.view = Some(view);
                let replaced = self.windows[index]
                    .content
                    .set_gpu(buffer.clone(), commit, release);
                self.drop_unsent_gpu(replaced, Some(&buffer));
                if tree_frame {
                    return;
                }
                if !self.can_hold(number, 1) {
                    self.pending_surface_frames.insert(window);
                    return;
                }
                let generation = self.next_content_generation();
                self.windows[index].content.generation = generation;
                if self.show_gpu(root, window, &buffer, number, commit, generation) {
                    let release = self.windows[index].content.gpu_release.take();
                    self.hold(number, commit, window, release);
                    self.windows[index].content.gpu_sent();
                } else {
                    let unsent = self.windows[index].content.clear_gpu();
                    self.drop_unsent_gpu(unsent, None);
                }
            }
            Some(BufferAssignment::NewBuffer(buffer)) if get_dmabuf(&buffer).is_ok() => {
                tracing::warn!(
                    window = ?self.windows[index].id,
                    "floor: rejected unsupported root DMA-BUF commit"
                );
                signal(release);
                buffer.release();
            }
            Some(BufferAssignment::NewBuffer(buffer)) => {
                signal(release);
                let unsent = self.windows[index].content.clear_gpu();
                self.drop_unsent_gpu(unsent, None);
                let w = &mut self.windows[index];
                if w.content.lent.is_some() {
                    // Live has the picture: this buffer waits, the one it
                    // replaces is let go, and what both changed is read.
                    let damage = match w.content.held.take() {
                        Some((older, before)) => {
                            older.release();
                            before.union(damage)
                        }
                        None => damage,
                    };
                    w.content.held = Some((buffer, damage));
                    return;
                }
                self.show(index, &buffer, damage);
                buffer.release();
            }
            Some(BufferAssignment::Removed) => {
                signal(release);
                let window = self.windows[index].id;
                let client = self.windows[index].client;
                let is_layer = self.windows[index].layer.is_some();
                let (told, dropped) = self.windows[index].unmap();
                self.settle_dropped(client, dropped);
                if is_layer {
                    if let Some(layer) = self.windows[index].layer.as_mut() {
                        layer.active = false;
                    }
                    if self.desired_keyboard_focus == Some(window) {
                        self.desired_keyboard_focus = None;
                    }
                    self.arrange_layers();
                }
                if told {
                    self.forget_surface_frame_state(window);
                    self.out.send(FromFloor::Closed(window));
                }
                if told && !is_layer && self.desired_keyboard_focus == Some(window) {
                    self.desired_keyboard_focus = None;
                    self.update_keyboard_focus();
                }
            }
            None => {
                signal(release);
                let offset = geometry_offset(root);
                let previous = self.windows[index].content.view;
                let refreshed =
                    previous.and_then(|view| view_at(root, view.buffer_size, view.opaque));
                let changed = refreshed.map(View::layout) != previous.map(View::layout);
                self.windows[index].offset = offset;
                self.windows[index].content.offset = offset;
                self.windows[index].content.view = refreshed;
                if changed {
                    self.pending_surface_frames.insert(self.windows[index].id);
                }
            }
        }
    }
}

impl SeatHandler for ServerState {
    type KeyboardFocus = Focus;
    type PointerFocus = WlSurface;
    type TouchFocus = WlSurface;

    fn seat_state(&mut self) -> &mut SeatState<Self> {
        &mut self.seat_state
    }

    /// The clipboard and the primary selection follow the keyboard: only
    /// the focused client is offered them (and only it may set them,
    /// which Smithay checks).
    fn focus_changed(&mut self, seat: &Seat<Self>, focused: Option<&Focus>) {
        let client = focused
            .and_then(WaylandFocus::wl_surface)
            .and_then(|s| self.dh.get_client(s.id()).ok());
        set_data_device_focus(&self.dh, seat, client.clone());
        set_primary_focus(&self.dh, seat, client);
    }

    fn cursor_image(&mut self, _seat: &Seat<Self>, _image: CursorImageStatus) {
        // Live's own cursor shows; client cursors are not drawn yet.
    }
}
delegate_seat!(ServerState);

impl InputMethodHandler for ServerState {
    fn new_popup(&mut self, popup: InputMethodPopupSurface) {
        self.dismiss_input_method_popup(&popup);
        let Some(client) = self.client_key(popup.wl_surface()) else {
            tracing::warn!("floor: input-method popup has no known client");
            return;
        };
        let Some(position) = self.input_method_popup_position(&popup) else {
            tracing::warn!("floor: input-method popup has no valid focused parent");
            return;
        };
        let id = WindowId(self.next_window);
        self.next_window = self.next_window.saturating_add(1).max(1);
        self.output.enter(popup.wl_surface());
        self.send_scale(popup.wl_surface());
        let mut window = Window::new_input_method(id, client, popup);
        window.position = position;
        self.windows.push(window);
        tracing::debug!(?id, ?client, "floor: input-method popup admitted");
    }

    fn dismiss_popup(&mut self, popup: InputMethodPopupSurface) {
        self.dismiss_input_method_popup(&popup);
    }

    fn popup_repositioned(&mut self, popup: InputMethodPopupSurface) {
        let Some(position) = self.input_method_popup_position(&popup) else {
            tracing::warn!("floor: input-method popup reposition rejected");
            return;
        };
        let Some(index) = self.windows.iter().position(
            |window| matches!(&window.shell, Shell::InputMethod(candidate) if candidate == &popup),
        ) else {
            return;
        };
        self.windows[index].position = position;
        if self.windows[index].mapped {
            self.tell_input_method_popup(index, (1, 1));
        }
    }

    fn parent_geometry(&self, parent: &WlSurface) -> Rectangle<i32, Logical> {
        let origin = self.surface_output_origin(parent).unwrap_or_default();
        Rectangle::new(origin.into(), (1, 1).into())
    }
}
delegate_input_method_manager!(ServerState);
delegate_text_input_manager!(ServerState);

impl SelectionHandler for ServerState {
    type SelectionUserData = ();
}
impl DataDeviceHandler for ServerState {
    fn data_device_state(&self) -> &DataDeviceState {
        &self.data_device
    }
}
impl ClientDndGrabHandler for ServerState {
    fn started(
        &mut self,
        source: Option<WlDataSource>,
        icon: Option<WlSurface>,
        _seat: Seat<Self>,
    ) {
        // Do not log the source's MIME payload or the icon surface contents.
        // These fields are enough to correlate a failed cross-client drag
        // without leaking clipboard-like data into the compositor journal.
        tracing::debug!(
            has_source = source.is_some(),
            has_icon = icon.is_some(),
            "wayland: client drag started"
        );
        self.start_dnd_icon(source, icon);
    }

    fn dropped(&mut self, target: Option<WlSurface>, validated: bool, _seat: Seat<Self>) {
        tracing::debug!(
            target = ?target.as_ref().map(Resource::id),
            validated,
            "wayland: client drag finished"
        );
        self.finish_dnd();
    }
}
impl ServerDndGrabHandler for ServerState {
    fn accept(&mut self, mime_type: Option<String>, _seat: Seat<Self>) {
        tracing::debug!(
            mime_type = %mime_type
                .as_deref()
                .map(bounded_dnd_mime)
                .unwrap_or_else(|| "<none>".to_owned()),
            "wayland: drag target accepted MIME type"
        );
    }

    fn action(
        &mut self,
        action: smithay::reexports::wayland_server::protocol::wl_data_device_manager::DndAction,
        _seat: Seat<Self>,
    ) {
        tracing::debug!(action = ?action, "wayland: drag target selected action");
    }

    fn dropped(&mut self, _seat: Seat<Self>) {
        tracing::debug!("wayland: server drag dropped");
    }

    fn cancelled(&mut self, _seat: Seat<Self>) {
        tracing::debug!("wayland: server drag cancelled");
    }

    fn send(&mut self, mime_type: String, _fd: OwnedFd, _seat: Seat<Self>) {
        tracing::debug!(mime_type = %bounded_dnd_mime(&mime_type), "wayland: drag data requested");
    }

    fn finished(&mut self, _seat: Seat<Self>) {
        tracing::debug!("wayland: server drag finished");
    }
}
delegate_data_device!(ServerState);

#[cfg(test)]
mod dnd_logging_tests {
    use super::{MAX_DND_MIME_BYTES, bounded_dnd_mime};

    #[test]
    fn dnd_mime_diagnostics_are_bounded_at_utf8_boundaries() {
        let mime = "界".repeat(MAX_DND_MIME_BYTES);
        let bounded = bounded_dnd_mime(&mime);

        assert!(bounded.len() <= MAX_DND_MIME_BYTES);
        assert!(bounded.ends_with('…'));
        assert!(bounded.is_char_boundary(bounded.len()));
    }

    #[test]
    fn short_dnd_mime_diagnostics_are_preserved() {
        assert_eq!(
            bounded_dnd_mime("text/plain;charset=utf-8"),
            "text/plain;charset=utf-8"
        );
    }
}

impl PrimarySelectionHandler for ServerState {
    fn primary_selection_state(&self) -> &PrimarySelectionState {
        &self.primary_selection
    }
}
delegate_primary_selection!(ServerState);

impl OutputHandler for ServerState {}
delegate_output!(ServerState);

impl WlrLayerShellHandler for ServerState {
    fn shell_state(&mut self) -> &mut WlrLayerShellState {
        &mut self.layer_shell
    }

    fn new_layer_surface(
        &mut self,
        surface: WlrLayerSurface,
        _output: Option<WlOutput>,
        layer: WlrLayer,
        namespace: String,
    ) {
        let Some(client) = self.client_key(surface.wl_surface()) else {
            surface.send_close();
            return;
        };
        let id = WindowId(self.next_window);
        self.next_window = self.next_window.saturating_add(1).max(1);
        self.output.enter(surface.wl_surface());
        self.send_scale(surface.wl_surface());
        tracing::debug!(
            window = ?id,
            ?client,
            ?layer,
            namespace = %namespace,
            "floor: layer surface created"
        );
        self.windows
            .push(Window::new_layer(id, client, surface, layer, namespace));
    }

    fn new_popup(&mut self, parent: WlrLayerSurface, popup: PopupSurface) {
        let Some(index) = self
            .windows
            .iter()
            .position(|window| window.is(parent.wl_surface()))
        else {
            tracing::warn!("floor: layer popup parent is not managed");
            popup.send_popup_done();
            return;
        };
        let Some(positioner) = Self::popup_positioner(&popup) else {
            tracing::warn!("floor: layer popup has no positioner state");
            popup.send_popup_done();
            return;
        };
        let _ = self.track_popup(index, popup, positioner);
    }

    fn ack_configure(
        &mut self,
        _surface: WlSurface,
        _configure: smithay::wayland::shell::wlr_layer::LayerSurfaceConfigure,
    ) {
    }

    fn layer_destroyed(&mut self, surface: WlrLayerSurface) {
        let Some(index) = self.windows.iter().position(|window| match &window.shell {
            Shell::Layer(candidate) => candidate == &surface,
            Shell::Xdg(_) | Shell::X11(_) | Shell::InputMethod(_) | Shell::DndIcon(_) => false,
        }) else {
            return;
        };
        let window = self.windows.remove(index);
        if self.desired_keyboard_focus == Some(window.id) {
            self.desired_keyboard_focus = None;
        }
        if window.mapped {
            self.forget_surface_frame_state(window.id);
            self.out.send(FromFloor::Closed(window.id));
        }
        self.arrange_layers();
        self.update_constraint();
    }
}
delegate_layer_shell!(ServerState);

impl XdgShellHandler for ServerState {
    fn xdg_shell_state(&mut self) -> &mut XdgShellState {
        &mut self.xdg_shell
    }

    fn new_toplevel(&mut self, surface: ToplevelSurface) {
        let Some(client) = self.client_key(surface.wl_surface()) else {
            return;
        };
        surface.with_pending_state(|s| s.decoration_mode = Some(DecorationMode::ServerSide));
        let id = WindowId(self.next_window);
        self.next_window += 1;
        // On the output from the start, so it draws its first picture at
        // the output's scale.
        self.output.enter(surface.wl_surface());
        self.send_scale(surface.wl_surface());
        self.windows
            .push(Window::new(id, client, Shell::Xdg(surface)));
    }

    fn ack_configure(&mut self, surface: WlSurface, configure: Configure) {
        if let Configure::Toplevel(c) = configure
            && let Some(w) = self.windows.iter_mut().find(|w| w.is(&surface))
        {
            w.acked = Some(c.serial);
        }
    }

    fn new_popup(&mut self, surface: PopupSurface, positioner: PositionerState) {
        let Some(parent) = surface.get_parent_surface() else {
            tracing::warn!("floor server: popup without a parent was dismissed");
            surface.send_popup_done();
            return;
        };
        let Some(root) = root_of(&parent) else {
            tracing::warn!(
                limit = MAX_SURFACE_TREE_NODES,
                "floor: dismissing popup with an over-deep parent chain"
            );
            surface.send_popup_done();
            return;
        };
        let Some(index) = self.windows.iter().position(|window| window.is(&root)) else {
            tracing::warn!("floor server: popup parent is not a managed window");
            surface.send_popup_done();
            return;
        };
        let _ = self.track_popup(index, surface, positioner);
    }

    fn grab(&mut self, surface: PopupSurface, _seat: WlSeat, serial: Serial) {
        let popup_surface = surface.wl_surface().clone();
        let tracked = self
            .windows
            .iter()
            .any(|window| window.popups.iter().any(|popup| popup.surface == surface));
        let client = self.client_key(&popup_surface);
        let valid_serial = self
            .last_pointer_press
            .is_some_and(|(last, owner)| last == serial && Some(owner) == client);
        let mapped = self.windows.iter().any(|window| {
            window
                .popups
                .iter()
                .any(|popup| popup.surface == surface && popup.mapped)
        });
        let root_focus = root_of(&popup_surface).and_then(|root| {
            self.windows
                .iter()
                .find(|window| window.surface.as_ref().is_some_and(|s| s == &root))
                .and_then(|window| match &window.shell {
                    Shell::Xdg(toplevel) => Some(Focus::Surface(toplevel.wl_surface().clone())),
                    Shell::X11(x11) => Some(Focus::X11(x11.clone())),
                    Shell::Layer(layer)
                        if Self::layer_cached_state(layer.wl_surface()).keyboard_interactivity
                            != KeyboardInteractivity::None =>
                    {
                        Some(Focus::Surface(layer.wl_surface().clone()))
                    }
                    Shell::Layer(_) => None,
                    Shell::InputMethod(_) | Shell::DndIcon(_) => None,
                })
        });
        let grab = if tracked && valid_serial && !mapped {
            root_focus.and_then(|root_focus| {
                match self.popup_manager.grab_popup::<ServerState>(
                    root_focus,
                    PopupKind::Xdg(surface.clone()),
                    &self.seat,
                    serial,
                ) {
                    Ok(grab) => Some(grab),
                    Err(error) => {
                        tracing::warn!(error = ?error, "floor server: popup manager rejected grab");
                        None
                    }
                }
            })
        } else {
            None
        };
        if let Some(grab) = grab {
            if let Some(pointer) = self.seat.get_pointer() {
                pointer.set_grab(
                    self,
                    PopupPointerGrab::new(&grab),
                    serial,
                    PointerGrabFocus::Keep,
                );
            }
            if let Some(keyboard) = self.seat.get_keyboard() {
                keyboard.set_grab(self, PopupKeyboardGrab::new(&grab), serial);
            }
            self.popup_grab = Some(grab);
        } else {
            tracing::warn!(
                serial = ?serial,
                tracked,
                valid_serial,
                mapped,
                "floor server: rejected invalid popup grab"
            );
            surface.send_popup_done();
        }
    }

    fn fullscreen_request(&mut self, surface: ToplevelSurface, _output: Option<WlOutput>) {
        self.ask_fullscreen(&Shell::Xdg(surface), true);
    }

    fn unfullscreen_request(&mut self, surface: ToplevelSurface) {
        self.ask_fullscreen(&Shell::Xdg(surface), false);
    }

    fn reposition_request(
        &mut self,
        surface: PopupSurface,
        positioner: PositionerState,
        token: u32,
    ) {
        for window_index in 0..self.windows.len() {
            let Some(popup_index) = self.windows[window_index]
                .popups
                .iter()
                .position(|popup| popup.surface == surface)
            else {
                continue;
            };
            let Some(parent) = surface.get_parent_surface() else {
                tracing::warn!("floor server: popup reposition lost its parent");
                surface.send_popup_done();
                return;
            };
            let Some(geometry) = self.popup_geometry(window_index, &parent, positioner) else {
                tracing::warn!("floor server: rejected overflowing popup reposition");
                return;
            };
            let window_id = self.windows[window_index].id;
            surface.with_pending_state(|state| {
                state.geometry = geometry;
                state.positioner = positioner;
            });
            if let Some(popup) = self.windows[window_index].popups.get_mut(popup_index) {
                popup.positioner = positioner;
                popup.relative = (geometry.loc.x, geometry.loc.y);
                popup.size = (geometry.size.w, geometry.size.h);
                popup.surface.send_repositioned(token);
            }
            self.recompute_popup_offsets(window_index);
            self.pending_surface_frames.insert(window_id);
            return;
        }
        surface.send_popup_done();
    }

    fn toplevel_destroyed(&mut self, surface: ToplevelSurface) {
        if let Some(i) = self
            .windows
            .iter()
            .position(|w| w.toplevel() == Some(&surface))
        {
            let window = &self.windows[i];
            let grabbed_surface = self
                .popup_grab
                .as_ref()
                .and_then(|grab| grab.current_grab())
                .and_then(|focus| focus.wl_surface().map(|surface| surface.into_owned()));
            if grabbed_surface.as_ref().is_some_and(|grabbed| {
                window
                    .surface
                    .as_ref()
                    .is_some_and(|surface| surface == grabbed)
                    || window
                        .popups
                        .iter()
                        .any(|popup| popup.surface.wl_surface() == grabbed)
            }) {
                self.dismiss_popup_grab();
            }
            let w = self.windows.remove(i);
            if self.desired_keyboard_focus == Some(w.id) {
                self.desired_keyboard_focus = None;
            }
            if w.mapped {
                self.out.send(FromFloor::Closed(w.id));
            }
        }
        self.update_keyboard_focus();
        self.update_constraint();
    }

    fn title_changed(&mut self, surface: ToplevelSurface) {
        let title = self.toplevel_text(&surface, true);
        if let Some(w) = self
            .windows
            .iter()
            .find(|w| w.toplevel() == Some(&surface) && w.mapped)
        {
            self.out.send(FromFloor::Retitled {
                window: w.id,
                title,
            });
        }
    }

    fn app_id_changed(&mut self, surface: ToplevelSurface) {
        let app_id = self.toplevel_text(&surface, false);
        if let Some(w) = self
            .windows
            .iter()
            .find(|w| w.toplevel() == Some(&surface) && w.mapped)
        {
            self.out.send(FromFloor::AppId {
                window: w.id,
                app_id,
            });
        }
    }
}
delegate_xdg_shell!(ServerState);

impl FractionalScaleHandler for ServerState {
    fn new_fractional_scale(&mut self, surface: WlSurface) {
        let scale = self.scale;
        with_states(&surface, |states| {
            with_fractional_scale(states, |fs| fs.set_preferred_scale(scale));
        });
    }
}
delegate_fractional_scale!(ServerState);

impl BufferHandler for ServerState {
    fn buffer_destroyed(&mut self, buffer: &WlBuffer) {
        if let Some(id) = self.gpu_ids.remove(&buffer.id()) {
            // No commit will name it again: its client may have its
            // memory back (what Live made of it stays its own).
            if let Some(g) = self.gpu.remove(&id) {
                let GpuState {
                    client,
                    bytes,
                    held,
                    ..
                } = g;
                for h in held {
                    signal(h.release);
                }
                self.gpu_budget.release(client, bytes);
            }
            self.gpu_sent.remove(&id);
            self.out.send(FromFloor::Forget(id));
        }
    }
}

impl DmabufHandler for ServerState {
    fn dmabuf_state(&mut self) -> &mut DmabufState {
        &mut self.dmabuf
    }

    fn dmabuf_imported(
        &mut self,
        _global: &DmabufGlobal,
        dmabuf: Dmabuf,
        notifier: ImportNotifier,
    ) {
        // One plane, in a layout Live said it imports, within the size
        // limit: anything else is refused here, before the client draws
        // into it. Commit paths use the same predicate so a rejected object
        // cannot enter the GPU ownership ledger through a later callback.
        if self.accepts_dmabuf(&dmabuf) {
            let _ = notifier.successful::<ServerState>();
        } else {
            notifier.failed();
        }
    }
}
delegate_dmabuf!(ServerState);

impl DrmSyncobjHandler for ServerState {
    fn drm_syncobj_state(&mut self) -> Option<&mut DrmSyncobjState> {
        self.syncobj.as_mut().map(|s| &mut s.state)
    }
}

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

impl Dispatch<WpLinuxDrmSyncobjManagerV1, ()> for ServerState {
    fn request(
        state: &mut Self,
        client: &Client,
        resource: &WpLinuxDrmSyncobjManagerV1,
        request: wp_linux_drm_syncobj_manager_v1::Request,
        data: &(),
        dh: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        if matches!(
            request,
            wp_linux_drm_syncobj_manager_v1::Request::ImportTimeline { .. }
        ) && let Some(syncobj) = state.syncobj.as_mut()
        {
            syncobj.imports += 1;
            syncobj.any = true;
            if syncobj.imports >= REOPEN_IMPORTS {
                syncobj.due = true;
            }
        }
        <DrmSyncobjState as Dispatch<WpLinuxDrmSyncobjManagerV1, (), Self>>::request(
            state, client, resource, request, data, dh, data_init,
        );
    }
}
delegate_viewporter!(ServerState);

impl PointerConstraintsHandler for ServerState {
    fn new_constraint(&mut self, _surface: &WlSurface, _pointer: &PointerHandle<Self>) {
        // It may hold the pointer already.
        self.update_constraint();
    }

    fn cursor_position_hint(
        &mut self,
        _surface: &WlSurface,
        _pointer: &PointerHandle<Self>,
        _location: smithay::utils::Point<f64, smithay::utils::Logical>,
    ) {
        // Live's pointer is not moved to the hint when a lock ends.
    }
}
delegate_pointer_constraints!(ServerState);
delegate_relative_pointer!(ServerState);

impl XdgDecorationHandler for ServerState {
    fn new_decoration(&mut self, toplevel: ToplevelSurface) {
        Self::set_server_side(&toplevel);
    }

    fn request_mode(&mut self, toplevel: ToplevelSurface, _mode: DecorationMode) {
        // Live draws every frame (D58): always server side.
        Self::set_server_side(&toplevel);
    }

    fn unset_mode(&mut self, toplevel: ToplevelSurface) {
        Self::set_server_side(&toplevel);
    }
}
delegate_xdg_decoration!(ServerState);

impl XdgActivationHandler for ServerState {
    fn activation_state(&mut self) -> &mut XdgActivationState {
        &mut self.activation
    }

    fn request_activation(
        &mut self,
        _token: XdgActivationToken,
        _data: XdgActivationTokenData,
        surface: WlSurface,
    ) {
        // A window never takes the focus by itself: it asks for attention.
        if let Some(root) = root_of(&surface)
            && let Some(w) = self.windows.iter().find(|w| w.is(&root) && w.mapped)
        {
            self.out.send(FromFloor::Attention(w.id));
        }
    }
}
delegate_xdg_activation!(ServerState);
delegate_xwayland_shell!(ServerState);
