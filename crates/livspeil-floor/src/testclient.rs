// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! A tiny Wayland client (smithay-client-toolkit) used as a fixture: the
//! `floor-test-client` binary shows something recognisable in the nested
//! Floor when no terminal is installed, and `tests/protocol.rs` and
//! `tests/server.rs` drive it over a socket pair with no display. It binds
//! the seat and records what its keyboard and pointer are told, and can
//! attach buffers from a file of the test's choosing (bad ones included),
//! with explicit sync points when the server offers them. It can offer
//! and read the clipboard and the primary selection, lock or confine the
//! pointer (recording relative motion), and ask to be fullscreen.

use smithay_client_toolkit::reexports::protocols::wp::{
    content_type::v1::client::{wp_content_type_manager_v1, wp_content_type_v1},
    fifo::v1::client::{wp_fifo_manager_v1, wp_fifo_v1},
    fractional_scale::v1::client::{wp_fractional_scale_manager_v1, wp_fractional_scale_v1},
    linux_dmabuf::zv1::client::{zwp_linux_buffer_params_v1, zwp_linux_dmabuf_v1},
    linux_drm_syncobj::v1::client::{
        wp_linux_drm_syncobj_manager_v1, wp_linux_drm_syncobj_surface_v1,
        wp_linux_drm_syncobj_timeline_v1,
    },
    pointer_constraints::zv1::client::{
        zwp_confined_pointer_v1, zwp_locked_pointer_v1, zwp_pointer_constraints_v1,
    },
    presentation_time::client::{wp_presentation, wp_presentation_feedback},
    primary_selection::zv1::client::{
        zwp_primary_selection_device_manager_v1, zwp_primary_selection_device_v1,
        zwp_primary_selection_offer_v1, zwp_primary_selection_source_v1,
    },
    relative_pointer::zv1::client::{zwp_relative_pointer_manager_v1, zwp_relative_pointer_v1},
    text_input::zv3::client::{zwp_text_input_manager_v3, zwp_text_input_v3},
    viewporter::client::{wp_viewport, wp_viewporter},
};
use smithay_client_toolkit::reexports::protocols::xdg::shell::client::{
    xdg_positioner, xdg_wm_base,
};
use smithay_client_toolkit::{
    compositor::{CompositorHandler, CompositorState, Region},
    delegate_compositor, delegate_layer, delegate_output, delegate_registry, delegate_shm,
    delegate_xdg_popup, delegate_xdg_shell, delegate_xdg_window,
    error::GlobalError,
    globals::{GlobalData, ProvidesBoundGlobal},
    output::{OutputHandler, OutputState},
    registry::{ProvidesRegistryState, RegistryState},
    registry_handlers,
    shell::{
        WaylandSurface,
        wlr_layer::{
            Anchor, KeyboardInteractivity, Layer, LayerShell, LayerShellHandler, LayerSurface,
            LayerSurfaceConfigure, SurfaceKind,
        },
        xdg::{
            XdgPositioner, XdgShell, XdgSurface,
            popup::{Popup, PopupConfigure, PopupHandler},
            window::{DecorationMode, Window, WindowConfigure, WindowDecorations, WindowHandler},
        },
    },
    shm::{Shm, ShmHandler, slot::SlotPool},
};
use wayland_client::{
    Connection, Dispatch, EventQueue, Proxy, QueueHandle, WEnum,
    globals::registry_queue_init,
    protocol::{
        wl_buffer, wl_data_device, wl_data_device_manager, wl_data_offer, wl_data_source,
        wl_keyboard, wl_output, wl_pointer, wl_seat, wl_shm, wl_shm_pool, wl_subcompositor,
        wl_subsurface, wl_surface,
    },
};
mod app_menu;
mod buffers;
mod dispatch;
mod heard;
mod input;
mod layer;
mod surfaces;

pub use heard::Heard;
pub use layer::LayerTestClient;
/// What a window says it shows (`wp_content_type_v1`), for [`ClientConfig::content`].
pub use wp_content_type_v1::Type as ContentType;

#[derive(Debug, Clone)]
struct PopupShell(xdg_wm_base::XdgWmBase);

impl ProvidesBoundGlobal<xdg_wm_base::XdgWmBase, 5> for PopupShell {
    fn bound_global(&self) -> Result<xdg_wm_base::XdgWmBase, GlobalError> {
        Ok(self.0.clone())
    }
}

impl ProvidesBoundGlobal<xdg_wm_base::XdgWmBase, 6> for PopupShell {
    fn bound_global(&self) -> Result<xdg_wm_base::XdgWmBase, GlobalError> {
        Ok(self.0.clone())
    }
}

/// A `wl_surface.enter` or `leave` a test client was sent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutputTold {
    /// The surface it is about.
    pub surface: wayland_client::backend::ObjectId,
    /// `enter`, or `leave`.
    pub entered: bool,
    /// Whether the client had committed content to the surface by then.
    pub drawn: bool,
}

/// What the fixture window looks like and how it is titled.
#[derive(Debug, Clone)]
pub struct ClientConfig {
    pub title: String,
    pub size: (u32, u32),
    /// Base grey level (0..=255); the content is neutral on purpose (D59).
    pub grey: u8,
    pub decorations: bool,
    /// Draw XRGB buffers (no alpha) instead of ARGB.
    pub opaque: bool,
    /// Ask to be fullscreen before the first commit, as an app that starts
    /// fullscreen does (mpv --fs, games).
    pub fullscreen: bool,
    /// Say what the window shows before the first commit
    /// (`wp_content_type_v1`), as a game or a video player does.
    pub content: Option<wp_content_type_v1::Type>,
}

/// Configuration for [`LayerTestClient`].
#[derive(Debug, Clone)]
pub struct LayerClientConfig {
    /// Namespace sent to `zwlr_layer_shell_v1.get_layer_surface`.
    pub namespace: String,
    /// Requested surface size. An anchored zero dimension is expanded by the
    /// compositor during arrangement.
    pub size: (u32, u32),
    /// Output anchors requested by the client.
    pub anchor: Anchor,
    /// Exclusive zone requested from the output work-area transaction.
    pub exclusive_zone: i32,
    /// Layer-shell stacking layer.
    pub layer: Layer,
    /// Whether the layer may receive keyboard events.
    pub keyboard_interactivity: KeyboardInteractivity,
}

impl Default for LayerClientConfig {
    fn default() -> Self {
        Self {
            namespace: "livspeil-layer-test".into(),
            size: (0, 32),
            anchor: Anchor::TOP | Anchor::LEFT | Anchor::RIGHT,
            exclusive_zone: 32,
            layer: Layer::Top,
            keyboard_interactivity: KeyboardInteractivity::None,
        }
    }
}

impl Default for ClientConfig {
    fn default() -> Self {
        ClientConfig {
            title: "floor-test-client".into(),
            size: (480, 300),
            grey: 40,
            decorations: true,
            opaque: false,
            fullscreen: false,
            content: None,
        }
    }
}

/// The colour the submenu at `depth` is drawn in (BGRA; 0 is the first
/// submenu, `TestClient::create_submenu`): one of its own at each depth.
#[must_use]
pub fn submenu_colour(depth: usize) -> [u8; 4] {
    let step = u8::try_from(depth % 6).unwrap_or(0) * 30;
    [40, 160 - step, 220, 255]
}

/// One terminal result delivered by a `wp_presentation_feedback` object.
///
/// The fixture stores wire values rather than host time types so protocol
/// assertions remain independent of the machine clock and can verify the
/// compositor's split 64-bit fields exactly.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PresentationFeedback {
    /// The associated surface commit was presented.
    Presented {
        /// Presentation timestamp seconds, reconstructed from hi/lo words.
        time_seconds: u64,
        /// Presentation timestamp nanoseconds.
        time_nanoseconds: u32,
        /// Refresh interval in nanoseconds.
        refresh_nanoseconds: u32,
        /// Presentation sequence, reconstructed from hi/lo words.
        sequence: u64,
        /// Raw `wp_presentation_feedback.kind` bits.
        flags: u32,
    },
    /// The associated surface commit was superseded or otherwise not shown.
    Discarded,
}

/// Fixture client state; inspect it from tests.
pub struct TestClient {
    registry_state: RegistryState,
    compositor: CompositorState,
    subcompositor: Option<wl_subcompositor::WlSubcompositor>,
    output_state: OutputState,
    shm: Shm,
    pool: SlotPool,
    window: Window,
    xdg_shell: XdgShell,
    cfg: ClientConfig,
    pub size: (u32, u32),
    pub configured: bool,
    pub closed: bool,
    pub decoration_mode: Option<DecorationMode>,
    pub frames_drawn: u32,
    /// Configures received, and the states of the last one.
    pub configures: u32,
    pub state: Option<smithay_client_toolkit::reexports::csd_frame::WindowState>,
    /// The size the last configure asked for (`None`: the client chooses).
    pub asked: (Option<u32>, Option<u32>),
    /// Every configure: the size it asked for and whether it said the
    /// window is being resized.
    pub history: Vec<(Option<u32>, Option<u32>, bool)>,
    /// Frame callbacks the server answered.
    pub frames_done: u32,
    /// The popup's initial configure was received and its content committed.
    pub popup_configured: bool,
    /// A serial to use for an xdg_popup grab before the popup is mapped.
    popup_grab_on_configure: Option<u32>,
    /// The compositor dismissed the popup.
    pub popup_done: bool,
    /// How many submenus got their initial configure and committed their
    /// content ([`TestClient::create_submenu`]).
    pub submenus_configured: usize,
    /// How many submenus the compositor dismissed.
    pub submenus_done: usize,
    /// The popup configure's logical position and size.
    pub popup_geometry: Option<((i32, i32), (i32, i32))>,
    /// The keyboard: whether it is focused here, keys (evdev code,
    /// pressed), the depressed modifier mask each key came with, and the
    /// mask now.
    pub keyboard_focus: bool,
    /// How many times it was given the keyboard.
    pub keyboard_enters: u32,
    /// The surface the keyboard is on (a menu's, under its grab).
    pub keyboard_surface: Option<wayland_client::backend::ObjectId>,
    pub keys: Vec<(u32, bool)>,
    /// The keys it was told are down when the keyboard last came to it.
    pub keys_at_enter: Vec<u32>,
    pub key_mods: Vec<u32>,
    pub mods_depressed: u32,
    /// The pointer: whether it is over the window, where, buttons (code,
    /// pressed) and the sum of vertical scrolling.
    pub pointer_focus: bool,
    pub pointer_at: (f64, f64),
    pub pointer_on_popup: bool,
    pub pointer_surface: Option<wayland_client::backend::ObjectId>,
    pub buttons: Vec<(u32, bool)>,
    /// The serial of the last pointer button event.
    pub pointer_serial: u32,
    /// The serial of the last key pressed.
    pub key_serial: u32,
    /// The depressed modifier mask each button event came with.
    pub button_mods: Vec<u32>,
    pub scrolled: f64,
    /// The integer scale the server last asked for
    /// (its output's, once the window is on it), and the exact one (in 120ths,
    /// `wp_fractional_scale_v1`).
    pub scale_told: i32,
    pub fraction_told: Option<u32>,
    /// The exact scale it had been told when it drew its first picture.
    pub fraction_when_drawn: Option<u32>,
    /// Every `wl_surface.enter` and `leave` it was sent, in wire order.
    pub outputs_told: Vec<OutputTold>,
    seat: Option<wl_seat::WlSeat>,
    viewporter: Option<wp_viewporter::WpViewporter>,
    /// `linux-dmabuf-v1`, when the server offered it at connection.
    pub dmabuf: Option<zwp_linux_dmabuf_v1::ZwpLinuxDmabufV1>,
    /// `linux-drm-syncobj-v1` (explicit sync), when the server offered it
    /// at connection.
    pub syncobj: Option<wp_linux_drm_syncobj_manager_v1::WpLinuxDrmSyncobjManagerV1>,
    /// `wp_presentation`, when the server offered physical presentation
    /// feedback.
    presentation: Option<wp_presentation::WpPresentation>,
    /// Presentation clock advertised by the server.
    pub presentation_clock_id: Option<u32>,
    /// Terminal results received from presentation feedback objects, in wire
    /// order.
    pub presentation_feedbacks: Vec<PresentationFeedback>,
    /// `wp_fifo_v1`, when the server offers managed FIFO constraints.
    pub fifo: Option<wp_fifo_v1::WpFifoV1>,
    /// The window's explicit sync object, once asked for.
    syncobj_surface: Option<wp_linux_drm_syncobj_surface_v1::WpLinuxDrmSyncobjSurfaceV1>,
    /// Buffers made with [`TestClient::raw_buffer`] or
    /// [`TestClient::attach_dmabuf`] the server released, in order.
    pub released: Vec<wayland_client::backend::ObjectId>,
    viewport: Option<wp_viewport::WpViewport>,
    /// Kept alive: it carries the fractional scale events.
    _fractional: Option<wp_fractional_scale_v1::WpFractionalScaleV1>,
    /// The window's `wp_content_type_v1`, when the server offers it.
    content_type: Option<wp_content_type_v1::WpContentTypeV1>,
    /// Where it says its menus are, when the server wants to know.
    menus: Option<app_menu::Menus>,
    redraw: bool,
    /// A shadow margin drawn around the next popup, outside its window
    /// geometry, as GTK menus have.
    popup_shadow: (i32, i32),
    /// Popups draw only when a frame callback asked for on their first,
    /// empty commit is answered, as Firefox's do.
    popup_waits_for_frame: bool,
    /// The configured popup size waiting for that callback.
    popup_waiting: Option<(i32, i32)>,
    /// The popup's colour (BGRA bytes) and its configured size.
    popup_colour: [u8; 4],
    popup_size: Option<(i32, i32)>,
    /// It draws no smaller than this, whatever size it is told, as apps with
    /// a smallest size do.
    pub smallest: (u32, u32),
    /// Redraw at once on a configure when no frame of ours is waiting for
    /// its callback, as toolkits do (off: wait for the next callback).
    eager: bool,
    /// The serial of the last keyboard focus or key event.
    serial: u32,
    data_device: Option<wl_data_device::WlDataDevice>,
    data_manager: Option<wl_data_device_manager::WlDataDeviceManager>,
    dnd_source: Option<wl_data_source::WlDataSource>,
    dnd_icon: Option<wl_surface::WlSurface>,
    primary_device: Option<zwp_primary_selection_device_v1::ZwpPrimarySelectionDeviceV1>,
    primary_manager:
        Option<zwp_primary_selection_device_manager_v1::ZwpPrimarySelectionDeviceManagerV1>,
    /// The clipboard the server offers this client now, with its types.
    pub selection: Option<(wl_data_offer::WlDataOffer, Vec<String>)>,
    /// The primary selection the server offers this client now, with its
    /// types.
    pub primary: Option<(
        zwp_primary_selection_offer_v1::ZwpPrimarySelectionOfferV1,
        Vec<String>,
    )>,
    /// Selections of this client that another one replaced.
    pub cancelled: u32,
    pointer: Option<wl_pointer::WlPointer>,
    popup: Option<Popup>,
    /// Menus whose role is destroyed and whose surface is not.
    roleless_popups: Vec<Popup>,
    /// Menus opened and left ([`TestClient::leak_popup`]).
    leaked_popups: Vec<Popup>,
    /// How many of them were dismissed.
    pub leaked_done: usize,
    /// Submenus: the first a popup of the popup, each next one a popup of
    /// the one before.
    submenus: Vec<Popup>,
    subsurfaces: Vec<(wl_surface::WlSurface, wl_subsurface::WlSubsurface)>,
    constraints: Option<zwp_pointer_constraints_v1::ZwpPointerConstraintsV1>,
    relative_manager: Option<zwp_relative_pointer_manager_v1::ZwpRelativePointerManagerV1>,
    relative: Option<zwp_relative_pointer_v1::ZwpRelativePointerV1>,
    locked: Option<zwp_locked_pointer_v1::ZwpLockedPointerV1>,
    confined: Option<zwp_confined_pointer_v1::ZwpConfinedPointerV1>,
    /// Whether its lock or confinement is active (`locked`, `confined`).
    pub constrained: bool,
    /// Relative motion it was sent: (dx, dy, unaccelerated dx, dy).
    pub relative_moves: Vec<(f64, f64, f64, f64)>,
    /// Absolute pointer motion events it was sent (enter excluded).
    pub motions: u32,
    /// Every pointer, keyboard and drag event it was sent, in order.
    pub heard: Vec<Heard>,
    /// Pointer frames it was sent (each groups the events of one input).
    pub pointer_frames: u32,
    /// The optional text-input object and its focus lifecycle events. The
    /// object is bound only when the server advertises the opt-in global, so
    /// ordinary fixture clients remain compatible with the default protocol
    /// set.
    _text_input_manager: Option<zwp_text_input_manager_v3::ZwpTextInputManagerV3>,
    text_input: Option<zwp_text_input_v3::ZwpTextInputV3>,
    pub text_input_enters: u32,
    pub text_input_leaves: u32,
    pub text_input_done: Vec<u32>,
}

/// The types of a clipboard or primary selection offer.
#[derive(Debug, Default)]
pub struct Mimes(std::sync::Mutex<Vec<String>>);

impl Mimes {
    fn push(&self, mime: String) {
        if let Ok(mut m) = self.0.lock() {
            m.push(mime);
        }
    }

    fn list(&self) -> Vec<String> {
        self.0.lock().map(|m| m.clone()).unwrap_or_default()
    }
}

/// What a selection source of this client gives when it is read.
#[derive(Debug, Clone)]
pub struct Bytes(pub Vec<u8>);

/// Write `bytes` to `fd` and close it.
fn give(bytes: &Bytes, fd: std::os::fd::OwnedFd) {
    use std::io::Write as _;
    let mut file = std::fs::File::from(fd);
    let _ = file.write_all(&bytes.0);
}

/// User data of the buffers and pools a test makes from its own file.
#[derive(Debug, Clone, Copy)]
pub struct Raw;

impl std::fmt::Debug for TestClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TestClient")
            .field("size", &self.size)
            .field("configured", &self.configured)
            .field("closed", &self.closed)
            .finish_non_exhaustive()
    }
}

/// Failure to set the fixture client up.
#[derive(Debug)]
pub struct ClientError(pub String);

impl std::fmt::Display for ClientError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for ClientError {}

fn err(e: impl std::fmt::Display) -> ClientError {
    ClientError(e.to_string())
}

impl TestClient {
    /// Connect-side setup: bind globals and create the (unmapped) window.
    pub fn new(
        conn: &Connection,
        cfg: ClientConfig,
    ) -> Result<(TestClient, EventQueue<TestClient>), ClientError> {
        let (globals, event_queue) = registry_queue_init(conn).map_err(err)?;
        let qh = event_queue.handle();
        // Outputs before the first surface, as apps bind them: a server that
        // speaks of the output too early is heard.
        let output_state = OutputState::new(&globals, &qh);
        let compositor = CompositorState::bind(&globals, &qh).map_err(err)?;
        let subcompositor = globals
            .bind::<wl_subcompositor::WlSubcompositor, _, _>(&qh, 1..=1, ())
            .ok();
        let xdg_shell = XdgShell::bind(&globals, &qh).map_err(err)?;
        let shm = Shm::bind(&globals, &qh).map_err(err)?;
        let surface = compositor.create_surface(&qh);
        let decorations = if cfg.decorations {
            WindowDecorations::RequestServer
        } else {
            WindowDecorations::ClientOnly
        };
        let window = xdg_shell.create_window(surface, decorations, &qh);
        window.set_title(cfg.title.clone());
        window.set_app_id("org.livspeil.floor-test-client");
        if cfg.fullscreen {
            window.set_fullscreen(None);
        }
        let content_type = globals
            .bind::<wp_content_type_manager_v1::WpContentTypeManagerV1, _, _>(&qh, 1..=1, ())
            .ok()
            .map(|manager| manager.get_surface_content_type(window.wl_surface(), &qh, ()));
        let menus = app_menu::Menus::bind(&globals, &qh);
        if let (Some(object), Some(kind)) = (&content_type, cfg.content) {
            object.set_content_type(kind);
        }
        let pool = SlotPool::new((cfg.size.0 * cfg.size.1 * 4) as usize, &shm).map_err(err)?;
        let seat = globals.bind::<wl_seat::WlSeat, _, _>(&qh, 1..=5, ()).ok();
        let text_input_manager = globals
            .bind::<zwp_text_input_manager_v3::ZwpTextInputManagerV3, _, _>(&qh, 1..=1, ())
            .ok();
        let text_input = match (&text_input_manager, &seat) {
            (Some(manager), Some(seat)) => Some(manager.get_text_input(seat, &qh, ())),
            _ => None,
        };
        let viewporter = globals
            .bind::<wp_viewporter::WpViewporter, _, _>(&qh, 1..=1, ())
            .ok();
        let dmabuf = globals
            .bind::<zwp_linux_dmabuf_v1::ZwpLinuxDmabufV1, _, _>(&qh, 3..=4, ())
            .ok();
        let syncobj = globals
            .bind::<wp_linux_drm_syncobj_manager_v1::WpLinuxDrmSyncobjManagerV1, _, _>(
                &qh,
                1..=1,
                (),
            )
            .ok();
        let presentation = globals
            .bind::<wp_presentation::WpPresentation, _, _>(&qh, 1..=2, ())
            .ok();
        let data_manager = globals
            .bind::<wl_data_device_manager::WlDataDeviceManager, _, _>(&qh, 1..=3, ())
            .ok();
        let data_device = match (&data_manager, &seat) {
            (Some(m), Some(seat)) => Some(m.get_data_device(seat, &qh, ())),
            _ => None,
        };
        let primary_manager = globals
            .bind::<zwp_primary_selection_device_manager_v1::ZwpPrimarySelectionDeviceManagerV1, _, _>(
                &qh,
                1..=1,
                (),
            )
            .ok();
        let primary_device = match (&primary_manager, &seat) {
            (Some(m), Some(seat)) => Some(m.get_device(seat, &qh, ())),
            _ => None,
        };
        let constraints = globals
            .bind::<zwp_pointer_constraints_v1::ZwpPointerConstraintsV1, _, _>(&qh, 1..=1, ())
            .ok();
        let relative_manager = globals
            .bind::<zwp_relative_pointer_manager_v1::ZwpRelativePointerManagerV1, _, _>(
                &qh,
                1..=1,
                (),
            )
            .ok();
        let fractional = globals
            .bind::<wp_fractional_scale_manager_v1::WpFractionalScaleManagerV1, _, _>(
                &qh,
                1..=1,
                (),
            )
            .ok()
            .map(|m| m.get_fractional_scale(window.wl_surface(), &qh, ()));
        let fifo = globals
            .bind::<wp_fifo_manager_v1::WpFifoManagerV1, _, _>(&qh, 1..=1, ())
            .ok()
            .map(|manager| manager.get_fifo(window.wl_surface(), &qh, ()));
        // The first commit once everything is asked for, so the server's first
        // answer finds all of it, the scale too.
        window.commit();
        let client = TestClient {
            registry_state: RegistryState::new(&globals),
            compositor,
            subcompositor,
            output_state,
            shm,
            pool,
            window,
            xdg_shell,
            size: cfg.size,
            smallest: (0, 0),
            cfg,
            configured: false,
            closed: false,
            decoration_mode: None,
            frames_drawn: 0,
            configures: 0,
            state: None,
            asked: (None, None),
            history: Vec::new(),
            frames_done: 0,
            popup_configured: false,
            popup_grab_on_configure: None,
            popup_done: false,
            submenus_configured: 0,
            submenus_done: 0,
            content_type,
            menus,
            popup_geometry: None,
            keyboard_surface: None,
            keyboard_focus: false,
            keyboard_enters: 0,
            keys: Vec::new(),
            keys_at_enter: Vec::new(),
            key_mods: Vec::new(),
            mods_depressed: 0,
            pointer_focus: false,
            pointer_at: (0.0, 0.0),
            pointer_on_popup: false,
            pointer_surface: None,
            buttons: Vec::new(),
            pointer_serial: 0,
            key_serial: 0,
            button_mods: Vec::new(),
            scrolled: 0.0,
            scale_told: 1,
            fraction_told: None,
            fraction_when_drawn: None,
            outputs_told: Vec::new(),
            seat,
            viewporter,
            dmabuf,
            syncobj,
            presentation,
            presentation_clock_id: None,
            presentation_feedbacks: Vec::new(),
            fifo,
            syncobj_surface: None,
            released: Vec::new(),
            viewport: None,
            _fractional: fractional,
            redraw: false,
            popup_shadow: (0, 0),
            popup_waits_for_frame: false,
            popup_waiting: None,
            popup_colour: [180, 120, 40, 255],
            popup_size: None,
            eager: false,
            serial: 0,
            data_device,
            data_manager,
            dnd_source: None,
            dnd_icon: None,
            primary_device,
            primary_manager,
            selection: None,
            primary: None,
            cancelled: 0,
            pointer: None,
            popup: None,
            roleless_popups: Vec::new(),
            leaked_popups: Vec::new(),
            leaked_done: 0,
            submenus: Vec::new(),
            subsurfaces: Vec::new(),
            constraints,
            relative_manager,
            relative: None,
            locked: None,
            confined: None,
            constrained: false,
            relative_moves: Vec::new(),
            heard: Vec::new(),
            motions: 0,
            pointer_frames: 0,
            _text_input_manager: text_input_manager,
            text_input,
            text_input_enters: 0,
            text_input_leaves: 0,
            text_input_done: Vec::new(),
        };
        Ok((client, event_queue))
    }

    /// Say what the window shows (`wp_content_type_v1`), applied with the
    /// next commit; false when the server does not offer the protocol.
    pub fn set_content_type(&self, kind: wp_content_type_v1::Type) -> bool {
        self.content_type
            .as_ref()
            .map(|object| object.set_content_type(kind))
            .is_some()
    }

    /// Retitle the window.
    pub fn set_title(&mut self, title: &str) {
        self.window.set_title(title.to_owned());
        self.window.commit();
    }

    /// Draw again now, at the current size.
    pub fn draw_now(&mut self, qh: &QueueHandle<TestClient>) {
        self.draw(qh);
    }

    /// Whether the seat was bound.
    pub fn has_seat(&self) -> bool {
        self.seat.is_some()
    }

    /// Whether it has its pointer object (the seat said it has one).
    pub fn has_pointer(&self) -> bool {
        self.pointer.is_some()
    }

    /// Request presentation feedback for the next commit on the window's
    /// surface. The caller must commit the new content after this request.
    /// Returns `false` when the server did not advertise `wp_presentation`.
    pub fn request_presentation_feedback(&self, qh: &QueueHandle<TestClient>) -> bool {
        let Some(presentation) = &self.presentation else {
            return false;
        };
        presentation.feedback(self.window.wl_surface(), qh, ());
        true
    }

    /// Ask to be fullscreen, or with `false` not to be.
    pub fn set_fullscreen(&self, on: bool) {
        if on {
            self.window.set_fullscreen(None);
        } else {
            self.window.unset_fullscreen();
        }
    }

    /// Ask to be put away.
    pub fn set_minimized(&self) {
        self.window.set_minimized();
    }

    /// Unmap the window: attach no buffer and commit.
    pub fn unmap(&mut self) {
        let surface = self.window.wl_surface();
        surface.attach(None, 0, 0);
        self.window.commit();
    }

    /// Bind the server's output once more, as a client's second toolkit in
    /// one process does. False when there is none.
    pub fn bind_output_again(&self, qh: &QueueHandle<TestClient>) -> bool {
        self.registry_state
            .bind_one::<wl_output::WlOutput, _, _>(qh, 1..=4, ())
            .is_ok()
    }

    /// Destroy the window's `xdg_toplevel` and `xdg_surface` and keep its
    /// `wl_surface` (a client made without `decorations`, whose decoration
    /// object would have to go first).
    pub fn drop_role(&self) {
        self.window.xdg_toplevel().destroy();
        self.window.xdg_surface().destroy();
    }
}

impl Dispatch<zwp_primary_selection_device_manager_v1::ZwpPrimarySelectionDeviceManagerV1, ()>
    for TestClient
{
    fn event(
        _: &mut Self,
        _: &zwp_primary_selection_device_manager_v1::ZwpPrimarySelectionDeviceManagerV1,
        _: zwp_primary_selection_device_manager_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

/// The second binding of an output ([`TestClient::bind_output_again`]); what
/// it says of the output is the first's to keep.
impl Dispatch<wl_output::WlOutput, ()> for TestClient {
    fn event(
        _: &mut Self,
        _: &wl_output::WlOutput,
        _: wl_output::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

delegate_compositor!(TestClient);
delegate_output!(TestClient);
delegate_shm!(TestClient);
delegate_xdg_shell!(TestClient);
delegate_xdg_popup!(TestClient);
delegate_xdg_window!(TestClient);
delegate_registry!(TestClient);
