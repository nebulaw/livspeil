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
    compositor::{CompositorHandler, CompositorState},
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
            LayerSurfaceConfigure,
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
        }
    }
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
    /// The popup configure's logical position and size.
    pub popup_geometry: Option<((i32, i32), (i32, i32))>,
    /// The keyboard: whether it is focused here, keys (evdev code,
    /// pressed), the depressed modifier mask each key came with, and the
    /// mask now.
    pub keyboard_focus: bool,
    pub keys: Vec<(u32, bool)>,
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
    /// The depressed modifier mask each button event came with.
    pub button_mods: Vec<u32>,
    pub scrolled: f64,
    /// The integer scale the server last asked for
    /// (`preferred_buffer_scale`), and the exact one (in 120ths,
    /// `wp_fractional_scale_v1`).
    pub scale_told: i32,
    pub fraction_told: Option<u32>,
    seat: Option<wl_seat::WlSeat>,
    viewporter: Option<wp_viewporter::WpViewporter>,
    /// `linux-dmabuf-v1`, when the server offered it at connection.
    pub dmabuf: Option<zwp_linux_dmabuf_v1::ZwpLinuxDmabufV1>,
    /// `linux-drm-syncobj-v1` (explicit sync), when the server offered it
    /// at connection.
    pub syncobj: Option<wp_linux_drm_syncobj_manager_v1::WpLinuxDrmSyncobjManagerV1>,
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

/// Minimal real client for the opt-in layer-shell protocol path.
///
/// This is deliberately separate from [`TestClient`]: a layer surface is not
/// an XDG toplevel and must not accidentally pass through the desktop-window
/// fixture's title, configure, or popup state machine. It only implements the
/// protocol steps needed to prove initial configure/ack/commit, a SHM buffer,
/// and compositor close handling.
pub struct LayerTestClient {
    registry_state: RegistryState,
    _compositor: CompositorState,
    popup_shell: PopupShell,
    output_state: OutputState,
    shm: Shm,
    pool: SlotPool,
    layer: LayerSurface,
    _seat: Option<wl_seat::WlSeat>,
    keyboard: Option<wl_keyboard::WlKeyboard>,
    requested_size: (u32, u32),
    pub size: (u32, u32),
    pub configured: bool,
    pub configures: u32,
    pub drawn: bool,
    pub closed: bool,
    /// Whether this layer currently owns the keyboard focus.
    pub keyboard_focus: bool,
    /// Key events received as (evdev code, pressed).
    pub keys: Vec<(u32, bool)>,
    /// The layer's XDG popup, when the fixture requested one.
    popup: Option<Popup>,
    /// The popup's configure was received and its content was committed.
    pub popup_configured: bool,
    /// The popup's compositor-relative position and size.
    pub popup_geometry: Option<((i32, i32), (i32, i32))>,
    /// The compositor dismissed the popup.
    pub popup_done: bool,
}

impl std::fmt::Debug for LayerTestClient {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("LayerTestClient")
            .field("size", &self.size)
            .field("configured", &self.configured)
            .field("configures", &self.configures)
            .field("drawn", &self.drawn)
            .field("closed", &self.closed)
            .field("keyboard_focus", &self.keyboard_focus)
            .field("popup_configured", &self.popup_configured)
            .finish()
    }
}

impl LayerTestClient {
    /// Connect and create an initially-unmapped layer surface.
    pub fn new(
        conn: &Connection,
        cfg: LayerClientConfig,
    ) -> Result<(Self, EventQueue<Self>), ClientError> {
        let (globals, event_queue) = registry_queue_init(conn).map_err(err)?;
        let qh = event_queue.handle();
        let compositor = CompositorState::bind(&globals, &qh).map_err(err)?;
        let layer_shell = LayerShell::bind(&globals, &qh).map_err(err)?;
        let popup_shell = PopupShell(
            globals
                .bind::<xdg_wm_base::XdgWmBase, _, _>(&qh, 1..=6, GlobalData)
                .map_err(err)?,
        );
        let shm = Shm::bind(&globals, &qh).map_err(err)?;
        let seat = globals.bind::<wl_seat::WlSeat, _, _>(&qh, 1..=5, ()).ok();
        let surface = compositor.create_surface(&qh);
        let layer =
            layer_shell.create_layer_surface(&qh, surface, cfg.layer, Some(cfg.namespace), None);
        layer.set_anchor(cfg.anchor);
        layer.set_size(cfg.size.0, cfg.size.1);
        layer.set_exclusive_zone(cfg.exclusive_zone);
        layer.set_keyboard_interactivity(cfg.keyboard_interactivity);
        layer.commit();

        let pool = SlotPool::new(1, &shm).map_err(err)?;
        Ok((
            Self {
                registry_state: RegistryState::new(&globals),
                _compositor: compositor,
                popup_shell,
                output_state: OutputState::new(&globals, &qh),
                shm,
                pool,
                layer,
                _seat: seat,
                keyboard: None,
                requested_size: cfg.size,
                size: cfg.size,
                configured: false,
                configures: 0,
                drawn: false,
                closed: false,
                keyboard_focus: false,
                keys: Vec::new(),
                popup: None,
                popup_configured: false,
                popup_geometry: None,
                popup_done: false,
            },
            event_queue,
        ))
    }

    /// Unmap the layer surface while keeping its protocol role alive.
    pub fn unmap(&mut self) {
        self.layer.wl_surface().attach(None, 0, 0);
        self.layer.commit();
        self.drawn = false;
    }

    /// Draw a new buffer after an unmap/remap transition.
    pub fn draw_now(&mut self, qh: &QueueHandle<Self>) {
        self.draw(qh);
    }

    /// Create an XDG popup parented by this layer surface. The initial commit
    /// is sent without a buffer; the popup draws after its configure arrives.
    pub fn create_popup(
        &mut self,
        qh: &QueueHandle<Self>,
        size: (u32, u32),
        offset: (i32, i32),
    ) -> bool {
        let Ok(positioner) = XdgPositioner::new(&self.popup_shell) else {
            return false;
        };
        positioner.set_size(size.0 as i32, size.1 as i32);
        positioner.set_anchor_rect(0, 0, 1, 1);
        positioner.set_anchor(xdg_positioner::Anchor::TopLeft);
        positioner.set_gravity(xdg_positioner::Gravity::BottomRight);
        positioner.set_offset(offset.0, offset.1);
        let Ok(popup) = Popup::from_surface(
            None,
            &positioner,
            qh,
            self._compositor.create_surface(qh),
            &self.popup_shell,
        ) else {
            return false;
        };
        self.layer.get_popup(popup.xdg_popup());
        popup.wl_surface().commit();
        self.popup = Some(popup);
        true
    }

    fn draw(&mut self, qh: &QueueHandle<Self>) {
        let (width, height) = self.size;
        if width == 0 || height == 0 {
            return;
        }
        let stride = width.saturating_mul(4);
        let Ok((buffer, canvas)) = self.pool.create_buffer(
            width as i32,
            height as i32,
            stride as i32,
            wl_shm::Format::Argb8888,
        ) else {
            return;
        };
        for pixel in canvas.as_chunks_mut::<4>().0 {
            *pixel = [0x40, 0x80, 0xc0, 0xff];
        }
        let surface = self.layer.wl_surface();
        surface.damage_buffer(0, 0, width as i32, height as i32);
        surface.frame(qh, surface.clone());
        if buffer.attach_to(surface).is_ok() {
            self.layer.commit();
            self.drawn = true;
        }
    }
}

impl CompositorHandler for LayerTestClient {
    fn scale_factor_changed(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _surface: &wl_surface::WlSurface,
        _scale: i32,
    ) {
    }

    fn transform_changed(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _surface: &wl_surface::WlSurface,
        _transform: wl_output::Transform,
    ) {
    }

    fn frame(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _surface: &wl_surface::WlSurface,
        _time: u32,
    ) {
    }

    fn surface_enter(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _surface: &wl_surface::WlSurface,
        _output: &wl_output::WlOutput,
    ) {
    }

    fn surface_leave(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _surface: &wl_surface::WlSurface,
        _output: &wl_output::WlOutput,
    ) {
    }
}

impl OutputHandler for LayerTestClient {
    fn output_state(&mut self) -> &mut OutputState {
        &mut self.output_state
    }

    fn new_output(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _output: wl_output::WlOutput,
    ) {
    }

    fn update_output(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _output: wl_output::WlOutput,
    ) {
    }

    fn output_destroyed(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _output: wl_output::WlOutput,
    ) {
    }
}

impl LayerShellHandler for LayerTestClient {
    fn closed(&mut self, _conn: &Connection, _qh: &QueueHandle<Self>, _layer: &LayerSurface) {
        self.closed = true;
    }

    fn configure(
        &mut self,
        _conn: &Connection,
        qh: &QueueHandle<Self>,
        _layer: &LayerSurface,
        configure: LayerSurfaceConfigure,
        _serial: u32,
    ) {
        let (width, height) = configure.new_size;
        self.size = (
            if width == 0 {
                self.requested_size.0
            } else {
                width
            },
            if height == 0 {
                self.requested_size.1
            } else {
                height
            },
        );
        self.configured = true;
        self.configures = self.configures.saturating_add(1);
        if !self.drawn {
            self.draw(qh);
        }
    }
}

impl PopupHandler for LayerTestClient {
    fn configure(
        &mut self,
        _conn: &Connection,
        qh: &QueueHandle<Self>,
        popup: &Popup,
        config: PopupConfigure,
    ) {
        self.popup_geometry = Some((config.position, (config.width, config.height)));
        if config.width <= 0 || config.height <= 0 {
            return;
        }
        let Ok((buffer, canvas)) = self.pool.create_buffer(
            config.width,
            config.height,
            config.width * 4,
            wl_shm::Format::Argb8888,
        ) else {
            return;
        };
        for pixel in canvas.as_chunks_mut::<4>().0 {
            *pixel = [0x20, 0xd0, 0x70, 0xff];
        }
        let surface = popup.wl_surface();
        surface.damage_buffer(0, 0, config.width, config.height);
        if buffer.attach_to(surface).is_ok() {
            surface.frame(qh, surface.clone());
            surface.commit();
            self.popup_configured = true;
        }
    }

    fn done(&mut self, _conn: &Connection, _qh: &QueueHandle<Self>, _popup: &Popup) {
        self.popup_done = true;
    }
}

impl Dispatch<xdg_wm_base::XdgWmBase, GlobalData> for LayerTestClient {
    fn event(
        _state: &mut Self,
        wm_base: &xdg_wm_base::XdgWmBase,
        event: xdg_wm_base::Event,
        _: &GlobalData,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let xdg_wm_base::Event::Ping { serial } = event {
            wm_base.pong(serial);
        }
    }
}

impl Dispatch<wl_seat::WlSeat, ()> for LayerTestClient {
    fn event(
        state: &mut Self,
        seat: &wl_seat::WlSeat,
        event: wl_seat::Event,
        _: &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        if let wl_seat::Event::Capabilities {
            capabilities: WEnum::Value(capabilities),
        } = event
            && capabilities.contains(wl_seat::Capability::Keyboard)
            && state.keyboard.is_none()
        {
            state.keyboard = Some(seat.get_keyboard(qh, ()));
        }
    }
}

impl Dispatch<wl_keyboard::WlKeyboard, ()> for LayerTestClient {
    fn event(
        state: &mut Self,
        _: &wl_keyboard::WlKeyboard,
        event: wl_keyboard::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            wl_keyboard::Event::Enter { .. } => state.keyboard_focus = true,
            wl_keyboard::Event::Leave { .. } => state.keyboard_focus = false,
            wl_keyboard::Event::Key {
                key,
                state: WEnum::Value(key_state),
                ..
            } => state
                .keys
                .push((key, key_state == wl_keyboard::KeyState::Pressed)),
            _ => {}
        }
    }
}

impl ShmHandler for LayerTestClient {
    fn shm_state(&mut self) -> &mut Shm {
        &mut self.shm
    }
}

delegate_compositor!(LayerTestClient);
delegate_layer!(LayerTestClient);
delegate_output!(LayerTestClient);
delegate_registry!(LayerTestClient);
delegate_shm!(LayerTestClient);
delegate_xdg_popup!(LayerTestClient);

impl ProvidesRegistryState for LayerTestClient {
    fn registry(&mut self) -> &mut RegistryState {
        &mut self.registry_state
    }

    registry_handlers![OutputState];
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
        window.commit();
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
        let client = TestClient {
            registry_state: RegistryState::new(&globals),
            compositor,
            subcompositor,
            output_state: OutputState::new(&globals, &qh),
            shm,
            pool,
            window,
            xdg_shell,
            size: cfg.size,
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
            popup_geometry: None,
            keyboard_focus: false,
            keys: Vec::new(),
            key_mods: Vec::new(),
            mods_depressed: 0,
            pointer_focus: false,
            pointer_at: (0.0, 0.0),
            pointer_on_popup: false,
            pointer_surface: None,
            buttons: Vec::new(),
            pointer_serial: 0,
            button_mods: Vec::new(),
            scrolled: 0.0,
            scale_told: 1,
            fraction_told: None,
            seat,
            viewporter,
            dmabuf,
            syncobj,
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
            subsurfaces: Vec::new(),
            constraints,
            relative_manager,
            relative: None,
            locked: None,
            confined: None,
            constrained: false,
            relative_moves: Vec::new(),
            motions: 0,
            _text_input_manager: text_input_manager,
            text_input,
            text_input_enters: 0,
            text_input_leaves: 0,
            text_input_done: Vec::new(),
        };
        Ok((client, event_queue))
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

    /// Enable the opt-in text-input object and commit a minimal state batch.
    /// Returns `false` when the server deliberately does not advertise the
    /// protocol.
    pub fn enable_text_input(&self) -> bool {
        let Some(text_input) = &self.text_input else {
            return false;
        };
        text_input.enable();
        text_input.set_cursor_rectangle(4, 5, 1, 18);
        text_input.commit();
        true
    }

    /// Disable the opt-in text-input object and commit the state transition.
    pub fn disable_text_input(&self) -> bool {
        let Some(text_input) = &self.text_input else {
            return false;
        };
        text_input.disable();
        text_input.commit();
        true
    }

    /// Whether it has its pointer object (the seat said it has one).
    pub fn has_pointer(&self) -> bool {
        self.pointer.is_some()
    }

    /// Offer `bytes` as `mime` on the clipboard (`wl_data_device`), or as
    /// the primary selection with `primary`. False without the protocol.
    pub fn offer(
        &mut self,
        qh: &QueueHandle<TestClient>,
        primary: bool,
        mime: &str,
        bytes: Vec<u8>,
    ) -> bool {
        let serial = self.serial;
        if primary {
            let (Some(m), Some(d)) = (&self.primary_manager, &self.primary_device) else {
                return false;
            };
            let source = m.create_source(qh, Bytes(bytes));
            source.offer(mime.to_owned());
            d.set_selection(Some(&source), serial);
        } else {
            let (Some(m), Some(d)) = (&self.data_manager, &self.data_device) else {
                return false;
            };
            let source = m.create_data_source(qh, Bytes(bytes));
            source.offer(mime.to_owned());
            d.set_selection(Some(&source), serial);
        }
        true
    }

    /// Start a client drag from the fixture to exercise the compositor's
    /// drag-icon path. `offset` is committed through `wl_surface.offset`,
    /// which is the core Wayland protocol's drag-icon displacement model.
    /// False means the data-device global was unavailable.
    pub fn start_drag(
        &mut self,
        qh: &QueueHandle<TestClient>,
        serial: u32,
        offset: (i32, i32),
    ) -> bool {
        let (Some(manager), Some(device)) = (&self.data_manager, &self.data_device) else {
            return false;
        };
        let icon = self.compositor.create_surface(qh);
        let Ok((buffer, canvas)) =
            self.pool
                .create_buffer(24, 16, 24 * 4, wl_shm::Format::Argb8888)
        else {
            return false;
        };
        for pixel in canvas.as_chunks_mut::<4>().0 {
            *pixel = [0xe0, 0x70, 0x20, 0xff];
        }
        icon.offset(offset.0, offset.1);
        icon.damage_buffer(0, 0, 24, 16);
        if buffer.attach_to(&icon).is_err() {
            return false;
        }
        let source = manager.create_data_source(qh, Bytes(b"livspeil-dnd".to_vec()));
        source.offer("text/plain".to_owned());
        device.start_drag(Some(&source), self.window.wl_surface(), Some(&icon), serial);
        // The icon is admitted by start_drag before its first buffer commit;
        // committing it earlier would correctly be discarded as an
        // unassigned surface by the compositor.
        icon.commit();
        self.dnd_source = Some(source);
        self.dnd_icon = Some(icon);
        true
    }

    /// Destroy the active drag source to exercise compositor-side cancellation
    /// without releasing the pointer button first.
    pub fn destroy_drag_source(&mut self) {
        if let Some(source) = self.dnd_source.take() {
            source.destroy();
        }
    }

    /// Ask for the clipboard (or with `primary` the primary selection)
    /// offered now as `mime`: the bytes arrive on the returned pipe once
    /// its owner wrote them. `None` when nothing is offered.
    pub fn receive(&self, primary: bool, mime: &str) -> Option<std::io::PipeReader> {
        use std::os::fd::AsFd;
        let (reader, writer) = std::io::pipe().ok()?;
        if primary {
            self.primary
                .as_ref()?
                .0
                .receive(mime.to_owned(), writer.as_fd());
        } else {
            self.selection
                .as_ref()?
                .0
                .receive(mime.to_owned(), writer.as_fd());
        }
        Some(reader)
    }

    /// Lock the pointer on the window (or confine it, with `confine`),
    /// for as long as the object lives, and listen to relative motion.
    /// False without the protocols or a pointer.
    pub fn constrain(&mut self, qh: &QueueHandle<TestClient>, confine: bool) -> bool {
        let (Some(constraints), Some(pointer)) = (&self.constraints, &self.pointer) else {
            return false;
        };
        let surface = self.window.wl_surface();
        let lifetime = zwp_pointer_constraints_v1::Lifetime::Persistent;
        if confine {
            self.confined =
                Some(constraints.confine_pointer(surface, pointer, None, lifetime, qh, ()));
        } else {
            self.locked = Some(constraints.lock_pointer(surface, pointer, None, lifetime, qh, ()));
        }
        if self.relative.is_none()
            && let Some(m) = &self.relative_manager
        {
            self.relative = Some(m.get_relative_pointer(pointer, qh, ()));
        }
        true
    }

    /// Destroy the lock or confinement.
    pub fn unconstrain(&mut self) {
        if let Some(l) = self.locked.take() {
            l.destroy();
        }
        if let Some(c) = self.confined.take() {
            c.destroy();
        }
        self.constrained = false;
    }

    /// Ask to be fullscreen, or with `false` not to be.
    pub fn set_fullscreen(&self, on: bool) {
        if on {
            self.window.set_fullscreen(None);
        } else {
            self.window.unset_fullscreen();
        }
    }

    /// A buffer of `width` by `height` with `stride` from a pool of
    /// `pool_size` bytes over `file`: the way to hand the server a bad
    /// buffer on purpose.
    pub fn raw_buffer(
        &self,
        qh: &QueueHandle<TestClient>,
        file: &std::fs::File,
        pool_size: i32,
        width: i32,
        height: i32,
        stride: i32,
    ) -> wl_buffer::WlBuffer {
        use std::os::fd::AsFd;
        let pool = self
            .shm
            .wl_shm()
            .create_pool(file.as_fd(), pool_size, qh, Raw);
        let buffer =
            pool.create_buffer(0, width, height, stride, wl_shm::Format::Argb8888, qh, Raw);
        pool.destroy();
        buffer
    }

    /// Commit a new buffer at the current size whose pixel (x, y) is
    /// `grey(x, y)`, with only `damage` (x, y, width, height) damaged.
    pub fn paint(
        &mut self,
        qh: &QueueHandle<TestClient>,
        damage: (i32, i32, i32, i32),
        grey: impl Fn(i32, i32) -> u8,
    ) {
        let (w, h) = self.size;
        let Ok((buffer, canvas)) =
            self.pool
                .create_buffer(w as i32, h as i32, w as i32 * 4, wl_shm::Format::Argb8888)
        else {
            return;
        };
        let (ax, ay, aw, ah) = damage;
        for (i, px) in canvas.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let v = grey((i as u32 % w) as i32, (i as u32 / w) as i32);
            *px = [v, v, v, 255];
        }
        let surface = self.window.wl_surface();
        surface.damage_buffer(ax, ay, aw, ah);
        surface.frame(qh, surface.clone());
        if buffer.attach_to(surface).is_ok() {
            self.window.commit();
            self.frames_drawn += 1;
        }
    }

    /// Commit a buffer of `pixels` (width, height) at buffer scale
    /// `scale`, or through a viewport to `destination` (logical pixels):
    /// a client drawing for a scaled output.
    pub fn draw_scaled(
        &mut self,
        qh: &QueueHandle<TestClient>,
        pixels: (u32, u32),
        scale: i32,
        destination: Option<(i32, i32)>,
    ) {
        let (w, h) = pixels;
        let Ok((buffer, canvas)) =
            self.pool
                .create_buffer(w as i32, h as i32, w as i32 * 4, wl_shm::Format::Argb8888)
        else {
            return;
        };
        canvas.fill(90);
        let surface = self.window.wl_surface().clone();
        surface.set_buffer_scale(scale);
        if let Some((dw, dh)) = destination
            && let Some(viewporter) = &self.viewporter
        {
            let viewport = self
                .viewport
                .get_or_insert_with(|| viewporter.get_viewport(&surface, qh, ()));
            viewport.set_destination(dw, dh);
        }
        surface.damage_buffer(0, 0, w as i32, h as i32);
        surface.frame(qh, surface.clone());
        if buffer.attach_to(&surface).is_ok() {
            self.window.commit();
            self.frames_drawn += 1;
        }
    }

    /// Set the window geometry (the part of the surface that is the
    /// window), applied with the next commit.
    pub fn set_geometry(&self, x: u32, y: u32, width: u32, height: u32) {
        use smithay_client_toolkit::shell::xdg::XdgSurface;
        self.window.set_window_geometry(x, y, width, height);
    }

    /// Draw popups with a shadow margin `(x, y)` on each side, outside
    /// their window geometry (GTK menus draw their own shadows).
    pub fn popup_shadow(&mut self, margin: (i32, i32)) {
        self.popup_shadow = margin;
    }

    /// Make popups commit empty with a frame callback on their configure
    /// and draw only when it is answered, as Firefox's menus do.
    pub fn popup_waits_for_frame(&mut self, wait: bool) {
        self.popup_waits_for_frame = wait;
    }

    /// Draw the fixture's popup again, in `bgra`, at its configured size
    /// (a menu painting its content after a first frame). False when it
    /// has none.
    pub fn redraw_popup(&mut self, qh: &QueueHandle<TestClient>, bgra: [u8; 4]) -> bool {
        self.popup_colour = bgra;
        match (self.popup.clone(), self.popup_size) {
            (Some(popup), Some(size)) => {
                self.draw_popup(qh, &popup, size);
                true
            }
            _ => false,
        }
    }

    /// Redraw at once on a configure when no frame is waiting for its
    /// callback, as GTK and Firefox do, instead of on the next callback.
    pub fn redraw_on_configure(&mut self, eager: bool) {
        self.eager = eager;
    }

    /// Commit pending surface state without attaching a new buffer.
    pub fn commit_surface_state(&self) {
        self.window.wl_surface().commit();
    }

    /// Request that the next committed update starts a FIFO barrier.
    pub fn set_fifo_barrier(&self) {
        if let Some(fifo) = &self.fifo {
            fifo.set_barrier();
        }
    }

    /// Make the next committed update wait for the previous FIFO barrier.
    pub fn wait_fifo_barrier(&self) {
        if let Some(fifo) = &self.fifo {
            fifo.wait_barrier();
        }
    }

    /// Request a frame callback and commit without attaching a new buffer.
    /// This exercises the protocol's callback-only, no-content-change path.
    pub fn request_frame(&self, qh: &QueueHandle<TestClient>) {
        let surface = self.window.wl_surface();
        self.request_frame_on(surface, qh);
    }

    /// Request a frame callback on another mapped surface and commit without
    /// attaching content. This lets protocol tests distinguish callback
    /// ownership for popup and subsurface generations from the root path.
    pub fn request_frame_on(&self, surface: &wl_surface::WlSurface, qh: &QueueHandle<TestClient>) {
        surface.frame(qh, surface.clone());
        surface.commit();
    }

    /// Change the root surface's buffer scale and commit it without a new
    /// buffer. This exercises Wayland's state-only layout transition.
    pub fn set_buffer_scale(&self, scale: i32) {
        self.window.wl_surface().set_buffer_scale(scale);
    }

    /// Change a surface's buffer scale without attaching a new buffer.
    pub fn set_surface_buffer_scale(&self, surface: &wl_surface::WlSurface, scale: i32) {
        surface.set_buffer_scale(scale);
    }

    /// Change the root surface's buffer transform for the next commit.
    pub fn set_buffer_transform(&self, transform: wl_output::Transform) {
        self.window.wl_surface().set_buffer_transform(transform);
    }

    /// Change an already-created viewport destination without attaching a
    /// new buffer. Returns false when the client did not bind viewporter.
    pub fn set_viewport_destination(&self, width: i32, height: i32) -> bool {
        let Some(viewport) = &self.viewport else {
            return false;
        };
        viewport.set_destination(width, height);
        true
    }

    /// Make a `linux-dmabuf-v1` buffer of one plane (`fd`, `stride`) of
    /// `width` by `height`, DRM `format` and `modifier`, attach it whole and
    /// commit. `None` without the protocol.
    #[allow(clippy::too_many_arguments)]
    pub fn attach_dmabuf(
        &mut self,
        qh: &QueueHandle<TestClient>,
        fd: std::os::fd::BorrowedFd<'_>,
        width: i32,
        height: i32,
        stride: u32,
        format: u32,
        modifier: u64,
    ) -> Option<wl_buffer::WlBuffer> {
        let surface = self.window.wl_surface().clone();
        self.attach_dmabuf_to(qh, &surface, fd, width, height, stride, format, modifier)
    }

    /// Make a one-plane DMA-BUF, expose it through a viewport at
    /// `destination` logical pixels, attach it to the fixture's toplevel
    /// surface and commit it.  This is the GPU equivalent of
    /// [`TestClient::draw_scaled`].
    #[allow(clippy::too_many_arguments)]
    pub fn attach_dmabuf_scaled(
        &mut self,
        qh: &QueueHandle<TestClient>,
        fd: std::os::fd::BorrowedFd<'_>,
        width: i32,
        height: i32,
        stride: u32,
        format: u32,
        modifier: u64,
        destination: (i32, i32),
    ) -> Option<wl_buffer::WlBuffer> {
        let viewporter = self.viewporter.as_ref()?;
        let surface = self.window.wl_surface().clone();
        let viewport = self
            .viewport
            .get_or_insert_with(|| viewporter.get_viewport(&surface, qh, ()));
        viewport.set_destination(destination.0, destination.1);
        self.attach_dmabuf_to(qh, &surface, fd, width, height, stride, format, modifier)
    }

    /// Make and commit a `linux-dmabuf-v1` buffer on `surface`.
    #[allow(clippy::too_many_arguments)]
    pub fn attach_dmabuf_to(
        &self,
        qh: &QueueHandle<TestClient>,
        surface: &wl_surface::WlSurface,
        fd: std::os::fd::BorrowedFd<'_>,
        width: i32,
        height: i32,
        stride: u32,
        format: u32,
        modifier: u64,
    ) -> Option<wl_buffer::WlBuffer> {
        self.attach_dmabuf_to_inner(
            qh, surface, fd, width, height, stride, format, modifier, false,
        )
    }

    /// Make and commit a one-plane DMA-BUF on `surface` with a frame
    /// callback attached to the same commit. This exercises the callback
    /// lifetime of a GPU-backed presentation rather than a later control
    /// commit.
    #[allow(clippy::too_many_arguments)]
    pub fn attach_dmabuf_with_frame(
        &self,
        qh: &QueueHandle<TestClient>,
        fd: std::os::fd::BorrowedFd<'_>,
        width: i32,
        height: i32,
        stride: u32,
        format: u32,
        modifier: u64,
    ) -> Option<wl_buffer::WlBuffer> {
        let surface = self.window.wl_surface().clone();
        self.attach_dmabuf_to_inner(
            qh, &surface, fd, width, height, stride, format, modifier, true,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn attach_dmabuf_to_inner(
        &self,
        qh: &QueueHandle<TestClient>,
        surface: &wl_surface::WlSurface,
        fd: std::os::fd::BorrowedFd<'_>,
        width: i32,
        height: i32,
        stride: u32,
        format: u32,
        modifier: u64,
        request_frame: bool,
    ) -> Option<wl_buffer::WlBuffer> {
        let buffer = self.dmabuf_buffer(qh, fd, width, height, stride, format, modifier)?;
        if request_frame {
            surface.frame(qh, surface.clone());
        }
        surface.attach(Some(&buffer), 0, 0);
        surface.damage_buffer(0, 0, width, height);
        surface.commit();
        Some(buffer)
    }

    /// Make a `linux-dmabuf-v1` buffer as [`TestClient::attach_dmabuf`]
    /// does, without attaching it.
    #[allow(clippy::too_many_arguments)]
    pub fn dmabuf_buffer(
        &self,
        qh: &QueueHandle<TestClient>,
        fd: std::os::fd::BorrowedFd<'_>,
        width: i32,
        height: i32,
        stride: u32,
        format: u32,
        modifier: u64,
    ) -> Option<wl_buffer::WlBuffer> {
        let dmabuf = self.dmabuf.as_ref()?;
        let params = dmabuf.create_params(qh, ());
        #[allow(clippy::cast_possible_truncation)]
        params.add(fd, 0, 0, stride, (modifier >> 32) as u32, modifier as u32);
        let buffer = params.create_immed(
            width,
            height,
            format,
            zwp_linux_buffer_params_v1::Flags::empty(),
            qh,
            Raw,
        );
        params.destroy();
        Some(buffer)
    }

    /// Another surface, with no role (its pictures are not shown).
    pub fn create_surface(&self, qh: &QueueHandle<TestClient>) -> wl_surface::WlSurface {
        self.compositor.create_surface(qh)
    }

    /// Create an XDG popup anchored to the window and draw a small SHM menu
    /// when its initial configure arrives.
    pub fn create_popup(
        &mut self,
        qh: &QueueHandle<TestClient>,
        size: (u32, u32),
        offset: (i32, i32),
    ) -> Option<wl_surface::WlSurface> {
        self.create_popup_with_constraints(
            qh,
            size,
            offset,
            xdg_positioner::ConstraintAdjustment::empty(),
        )
    }

    /// Create a popup with explicit xdg-positioner constraint adjustments.
    pub fn create_popup_with_constraints(
        &mut self,
        qh: &QueueHandle<TestClient>,
        size: (u32, u32),
        offset: (i32, i32),
        adjustment: xdg_positioner::ConstraintAdjustment,
    ) -> Option<wl_surface::WlSurface> {
        self.create_popup_with_constraints_inner(qh, size, offset, adjustment, false)
    }

    /// Create a popup that asks to be reconfigured when its constraint target
    /// changes, such as after an output resize.
    pub fn create_reactive_popup_with_constraints(
        &mut self,
        qh: &QueueHandle<TestClient>,
        size: (u32, u32),
        offset: (i32, i32),
        adjustment: xdg_positioner::ConstraintAdjustment,
    ) -> Option<wl_surface::WlSurface> {
        self.create_popup_with_constraints_inner(qh, size, offset, adjustment, true)
    }

    fn create_popup_with_constraints_inner(
        &mut self,
        qh: &QueueHandle<TestClient>,
        size: (u32, u32),
        offset: (i32, i32),
        adjustment: xdg_positioner::ConstraintAdjustment,
        reactive: bool,
    ) -> Option<wl_surface::WlSurface> {
        let positioner = XdgPositioner::new(&self.xdg_shell).ok()?;
        positioner.set_size(size.0 as i32, size.1 as i32);
        positioner.set_anchor_rect(0, 0, 1, 1);
        positioner.set_anchor(xdg_positioner::Anchor::TopLeft);
        positioner.set_gravity(xdg_positioner::Gravity::BottomRight);
        positioner.set_offset(offset.0, offset.1);
        positioner.set_constraint_adjustment(adjustment);
        if reactive {
            positioner.set_reactive();
        }
        let popup = Popup::new(
            self.window.xdg_surface(),
            &positioner,
            qh,
            &self.compositor,
            &self.xdg_shell,
        )
        .ok()?;
        let surface = popup.wl_surface().clone();
        self.popup = Some(popup);
        Some(surface)
    }

    /// Destroy the fixture's popup role and surface.
    pub fn destroy_popup(&mut self) {
        self.popup.take();
    }

    /// Request an explicit grab for the fixture's popup.
    pub fn grab_popup(&self, serial: u32) -> bool {
        let (Some(popup), Some(seat)) = (self.popup.as_ref(), self.seat.as_ref()) else {
            return false;
        };
        popup.xdg_popup().grab(seat, serial);
        true
    }

    /// Request an explicit grab from the popup's configure callback, before
    /// its first buffer commit maps it. This models the protocol ordering
    /// required by xdg-shell while retaining the initiating press serial.
    pub fn grab_popup_on_configure(&mut self, serial: u32) -> bool {
        if self.popup.is_none() {
            return false;
        }
        self.popup_grab_on_configure = Some(serial);
        true
    }

    /// Request a reactive popup reposition.
    pub fn reposition_popup(&mut self, offset: (i32, i32), token: u32) -> bool {
        let Some(popup) = self.popup.as_ref() else {
            return false;
        };
        let Some(((_, _), (width, height))) = self.popup_geometry else {
            return false;
        };
        let Ok(positioner) = XdgPositioner::new(&self.xdg_shell) else {
            return false;
        };
        positioner.set_size(width, height);
        positioner.set_anchor_rect(0, 0, 1, 1);
        positioner.set_anchor(xdg_positioner::Anchor::TopLeft);
        positioner.set_gravity(xdg_positioner::Gravity::BottomRight);
        positioner.set_offset(offset.0, offset.1);
        positioner.set_reactive();
        popup.reposition(&positioner, token);
        true
    }

    /// Create one desynchronized SHM subsurface below the test window.
    pub fn create_subsurface(
        &mut self,
        qh: &QueueHandle<TestClient>,
        offset: (i32, i32),
    ) -> Option<wl_surface::WlSurface> {
        let parent = self.window.wl_surface().clone();
        self.create_subsurface_of(qh, &parent, offset)
    }

    /// Create one synchronized SHM subsurface below the test window.
    pub fn create_synchronized_subsurface(
        &mut self,
        qh: &QueueHandle<TestClient>,
        offset: (i32, i32),
    ) -> Option<wl_surface::WlSurface> {
        let parent = self.window.wl_surface().clone();
        self.create_synchronized_subsurface_of(qh, &parent, offset)
    }

    /// Create one desynchronized SHM subsurface below `parent`.
    pub fn create_subsurface_of(
        &mut self,
        qh: &QueueHandle<TestClient>,
        parent: &wl_surface::WlSurface,
        offset: (i32, i32),
    ) -> Option<wl_surface::WlSurface> {
        self.create_subsurface_of_mode(qh, parent, offset, true)
    }

    /// Create one synchronized SHM subsurface below `parent`.
    pub fn create_synchronized_subsurface_of(
        &mut self,
        qh: &QueueHandle<TestClient>,
        parent: &wl_surface::WlSurface,
        offset: (i32, i32),
    ) -> Option<wl_surface::WlSurface> {
        self.create_subsurface_of_mode(qh, parent, offset, false)
    }

    fn create_subsurface_of_mode(
        &mut self,
        qh: &QueueHandle<TestClient>,
        parent: &wl_surface::WlSurface,
        offset: (i32, i32),
        desynchronized: bool,
    ) -> Option<wl_surface::WlSurface> {
        let manager = self.subcompositor.as_ref()?;
        let child = self.compositor.create_surface(qh);
        let subsurface = manager.get_subsurface(&child, parent, qh, ());
        subsurface.set_position(offset.0, offset.1);
        if desynchronized {
            subsurface.set_desync();
        }
        self.subsurfaces.push((child.clone(), subsurface));
        Some(child)
    }

    /// Attach a small SHM buffer to the fixture's subsurface and commit it.
    pub fn draw_subsurface(
        &mut self,
        child: &wl_surface::WlSurface,
        qh: &QueueHandle<TestClient>,
        size: (u32, u32),
        grey: u8,
    ) {
        let (width, height) = size;
        let Ok((buffer, canvas)) = self.pool.create_buffer(
            width as i32,
            height as i32,
            width as i32 * 4,
            wl_shm::Format::Argb8888,
        ) else {
            return;
        };
        for px in canvas.as_chunks_mut::<4>().0 {
            *px = [grey, grey, grey, 255];
        }
        child.damage_buffer(0, 0, width as i32, height as i32);
        child.frame(qh, child.clone());
        if buffer.attach_to(child).is_ok() {
            child.commit();
        }
    }

    /// Unmap a subsurface without replacing its buffer.
    pub fn unmap_subsurface(&self, child: &wl_surface::WlSurface) {
        child.attach(None, 0, 0);
        child.commit();
    }

    /// Move a mapped subsurface without changing its buffer.
    pub fn move_subsurface(&self, child: &wl_surface::WlSurface, offset: (i32, i32)) {
        if let Some((_, subsurface)) = self
            .subsurfaces
            .iter()
            .find(|(surface, _)| surface == child)
        {
            subsurface.set_position(offset.0, offset.1);
            child.commit();
        }
    }

    /// Place one mapped subsurface above a sibling without changing buffers.
    pub fn place_subsurface_above(
        &self,
        child: &wl_surface::WlSurface,
        sibling: &wl_surface::WlSurface,
    ) {
        if let Some((_, subsurface)) = self
            .subsurfaces
            .iter()
            .find(|(surface, _)| surface == child)
        {
            subsurface.place_above(sibling);
        }
    }

    /// Place one mapped subsurface below a sibling without changing buffers.
    pub fn place_subsurface_below(
        &self,
        child: &wl_surface::WlSurface,
        sibling: &wl_surface::WlSurface,
    ) {
        if let Some((_, subsurface)) = self
            .subsurfaces
            .iter()
            .find(|(surface, _)| surface == child)
        {
            subsurface.place_below(sibling);
        }
    }

    /// Destroy the subsurface role and its surface while it is mapped.
    pub fn destroy_subsurface(&mut self, child: &wl_surface::WlSurface) {
        if let Some(position) = self
            .subsurfaces
            .iter()
            .position(|(surface, _)| surface == child)
        {
            let (_, subsurface) = self.subsurfaces.swap_remove(position);
            subsurface.destroy();
        }
        child.destroy();
    }

    /// Unmap the window: attach no buffer and commit.
    pub fn unmap(&mut self) {
        let surface = self.window.wl_surface();
        surface.attach(None, 0, 0);
        self.window.commit();
    }

    /// Use explicit sync on the window: from now on every buffer needs
    /// an acquire and a release point. False without the protocol.
    pub fn explicit_sync(&mut self, qh: &QueueHandle<TestClient>) -> bool {
        let Some(manager) = &self.syncobj else {
            return false;
        };
        if self.syncobj_surface.is_none() {
            self.syncobj_surface = Some(manager.get_surface(self.window.wl_surface(), qh, ()));
        }
        true
    }

    /// Import the DRM syncobj timeline `fd`. `None` without the protocol.
    pub fn import_timeline(
        &self,
        qh: &QueueHandle<TestClient>,
        fd: std::os::fd::BorrowedFd<'_>,
    ) -> Option<wp_linux_drm_syncobj_timeline_v1::WpLinuxDrmSyncobjTimelineV1> {
        Some(self.syncobj.as_ref()?.import_timeline(fd, qh, ()))
    }

    /// Set the acquire and release points of the next commit, on
    /// `timeline` (after [`TestClient::explicit_sync`]).
    pub fn set_sync_points(
        &self,
        timeline: &wp_linux_drm_syncobj_timeline_v1::WpLinuxDrmSyncobjTimelineV1,
        acquire: u64,
        release: u64,
    ) {
        self.set_points((timeline, acquire), (timeline, release));
    }

    /// Set the acquire and release points of the next commit, each on a
    /// timeline of its own (after [`TestClient::explicit_sync`]).
    pub fn set_points(
        &self,
        acquire: (
            &wp_linux_drm_syncobj_timeline_v1::WpLinuxDrmSyncobjTimelineV1,
            u64,
        ),
        release: (
            &wp_linux_drm_syncobj_timeline_v1::WpLinuxDrmSyncobjTimelineV1,
            u64,
        ),
    ) {
        #[allow(clippy::cast_possible_truncation)]
        let split = |p: u64| ((p >> 32) as u32, p as u32);
        if let Some(surface) = &self.syncobj_surface {
            let (hi, lo) = split(acquire.1);
            surface.set_acquire_point(acquire.0, hi, lo);
            let (hi, lo) = split(release.1);
            surface.set_release_point(release.0, hi, lo);
        }
    }

    /// Attach `buffer` to the window and commit.
    pub fn attach(&mut self, buffer: &wl_buffer::WlBuffer, width: i32, height: i32) {
        let surface = self.window.wl_surface().clone();
        self.attach_to(&surface, buffer, width, height);
    }

    /// Attach `buffer` to `surface` and commit it.
    pub fn attach_to(
        &self,
        surface: &wl_surface::WlSurface,
        buffer: &wl_buffer::WlBuffer,
        width: i32,
        height: i32,
    ) {
        surface.attach(Some(buffer), 0, 0);
        surface.damage_buffer(0, 0, width, height);
        surface.commit();
    }

    fn draw(&mut self, qh: &QueueHandle<TestClient>) {
        let (w, h) = self.size;
        let stride = w as i32 * 4;
        let format = if self.cfg.opaque {
            wl_shm::Format::Xrgb8888
        } else {
            wl_shm::Format::Argb8888
        };
        let Ok((buffer, canvas)) = self.pool.create_buffer(w as i32, h as i32, stride, format)
        else {
            return;
        };
        let base = i32::from(self.cfg.grey);
        for (i, px) in canvas.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let x = (i as u32 % w) as i32;
            let y = (i as u32 / w) as i32;
            // Soft vertical gradient plus a lighter block and a grid so
            // clipping at the rounded corners and scaling are visible.
            let mut v = base + y * 24 / h as i32;
            if (x / 40 + y / 40) % 2 == 0 {
                v += 6;
            }
            if x > 24 && x < 24 + 160 && y > 24 && y < 24 + 56 {
                v = 200;
            }
            let v = v.clamp(0, 255) as u8;
            *px = [v, v, v, 255];
        }
        let surface = self.window.wl_surface();
        surface.damage_buffer(0, 0, w as i32, h as i32);
        surface.frame(qh, surface.clone());
        if buffer.attach_to(surface).is_ok() {
            self.window.commit();
            self.frames_drawn += 1;
        }
    }
}

impl CompositorHandler for TestClient {
    fn scale_factor_changed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        scale: i32,
    ) {
        self.scale_told = scale;
    }
    fn transform_changed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: wl_output::Transform,
    ) {
    }
    fn frame(
        &mut self,
        _: &Connection,
        qh: &QueueHandle<Self>,
        surface: &wl_surface::WlSurface,
        _: u32,
    ) {
        self.frames_done += 1;
        // A popup waiting for its callback draws now.
        if let Some(popup) = self.popup.clone()
            && popup.wl_surface() == surface
            && let Some(size) = self.popup_waiting.take()
        {
            self.draw_popup(qh, &popup, size);
        }
        // Redraw only on request so an idle fixture does not spin.
        if self.redraw {
            self.redraw = false;
            self.draw(qh);
        }
    }
    fn surface_enter(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: &wl_output::WlOutput,
    ) {
    }
    fn surface_leave(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: &wl_output::WlOutput,
    ) {
    }
}

impl OutputHandler for TestClient {
    fn output_state(&mut self) -> &mut OutputState {
        &mut self.output_state
    }
    fn new_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
    fn update_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
    fn output_destroyed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
}

impl ShmHandler for TestClient {
    fn shm_state(&mut self) -> &mut Shm {
        &mut self.shm
    }
}

impl WindowHandler for TestClient {
    fn request_close(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &Window) {
        self.closed = true;
    }

    fn configure(
        &mut self,
        _: &Connection,
        qh: &QueueHandle<Self>,
        _: &Window,
        configure: WindowConfigure,
        _serial: u32,
    ) {
        self.decoration_mode = Some(configure.decoration_mode);
        self.configures += 1;
        self.state = Some(configure.state);
        self.asked = (
            configure.new_size.0.map(|v| v.get()),
            configure.new_size.1.map(|v| v.get()),
        );
        self.history.push((
            self.asked.0,
            self.asked.1,
            configure
                .state
                .contains(smithay_client_toolkit::reexports::csd_frame::WindowState::RESIZING),
        ));
        self.size = (
            configure.new_size.0.map_or(self.cfg.size.0, |v| v.get()),
            configure.new_size.1.map_or(self.cfg.size.1, |v| v.get()),
        );
        if !self.configured {
            self.configured = true;
            self.draw(qh);
        } else if self.eager && self.frames_done >= self.frames_drawn {
            // No frame of ours is waiting for its callback: draw now, as
            // toolkits do, instead of waiting for a callback that will not
            // come.
            self.draw(qh);
        } else {
            self.redraw = true;
        }
    }
}

impl Dispatch<wl_seat::WlSeat, ()> for TestClient {
    fn event(
        state: &mut Self,
        seat: &wl_seat::WlSeat,
        event: wl_seat::Event,
        _: &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        if let wl_seat::Event::Capabilities {
            capabilities: WEnum::Value(caps),
        } = event
        {
            if caps.contains(wl_seat::Capability::Keyboard) {
                seat.get_keyboard(qh, ());
            }
            if caps.contains(wl_seat::Capability::Pointer) && state.pointer.is_none() {
                state.pointer = Some(seat.get_pointer(qh, ()));
            }
        }
    }
}

impl Dispatch<zwp_text_input_manager_v3::ZwpTextInputManagerV3, ()> for TestClient {
    fn event(
        _: &mut Self,
        _: &zwp_text_input_manager_v3::ZwpTextInputManagerV3,
        _: zwp_text_input_manager_v3::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<zwp_text_input_v3::ZwpTextInputV3, ()> for TestClient {
    fn event(
        state: &mut Self,
        _: &zwp_text_input_v3::ZwpTextInputV3,
        event: zwp_text_input_v3::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            zwp_text_input_v3::Event::Enter { .. } => {
                state.text_input_enters = state.text_input_enters.saturating_add(1);
            }
            zwp_text_input_v3::Event::Leave { .. } => {
                state.text_input_leaves = state.text_input_leaves.saturating_add(1);
            }
            zwp_text_input_v3::Event::Done { serial } => state.text_input_done.push(serial),
            _ => {}
        }
    }
}

impl Dispatch<wl_keyboard::WlKeyboard, ()> for TestClient {
    fn event(
        state: &mut Self,
        _: &wl_keyboard::WlKeyboard,
        event: wl_keyboard::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            wl_keyboard::Event::Enter { serial, .. } => {
                state.keyboard_focus = true;
                state.serial = serial;
            }
            wl_keyboard::Event::Leave { .. } => state.keyboard_focus = false,
            wl_keyboard::Event::Key {
                key,
                state: WEnum::Value(s),
                serial,
                ..
            } => {
                state.serial = serial;
                state.keys.push((key, s == wl_keyboard::KeyState::Pressed));
                state.key_mods.push(state.mods_depressed);
            }
            wl_keyboard::Event::Modifiers { mods_depressed, .. } => {
                state.mods_depressed = mods_depressed;
            }
            _ => {}
        }
    }
}

impl Dispatch<wl_pointer::WlPointer, ()> for TestClient {
    fn event(
        state: &mut Self,
        _: &wl_pointer::WlPointer,
        event: wl_pointer::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            wl_pointer::Event::Enter {
                surface,
                surface_x,
                surface_y,
                ..
            } => {
                state.pointer_focus = true;
                state.pointer_surface = Some(surface.id());
                state.pointer_on_popup = state
                    .popup
                    .as_ref()
                    .is_some_and(|popup| popup.wl_surface() == &surface);
                state.pointer_at = (surface_x, surface_y);
            }
            wl_pointer::Event::Leave { .. } => {
                state.pointer_focus = false;
                state.pointer_on_popup = false;
                state.pointer_surface = None;
            }
            wl_pointer::Event::Motion {
                surface_x,
                surface_y,
                ..
            } => {
                state.pointer_at = (surface_x, surface_y);
                state.motions += 1;
            }
            wl_pointer::Event::Button {
                button,
                state: WEnum::Value(s),
                serial,
                ..
            } => {
                state.pointer_serial = serial;
                state
                    .buttons
                    .push((button, s == wl_pointer::ButtonState::Pressed));
                state.button_mods.push(state.mods_depressed);
            }
            wl_pointer::Event::Axis {
                axis: WEnum::Value(wl_pointer::Axis::VerticalScroll),
                value,
                ..
            } => state.scrolled += value,
            _ => {}
        }
    }
}

impl Dispatch<wl_shm_pool::WlShmPool, Raw> for TestClient {
    fn event(
        _: &mut Self,
        _: &wl_shm_pool::WlShmPool,
        _: wl_shm_pool::Event,
        _: &Raw,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_buffer::WlBuffer, Raw> for TestClient {
    fn event(
        state: &mut Self,
        buffer: &wl_buffer::WlBuffer,
        event: wl_buffer::Event,
        _: &Raw,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_buffer::Event::Release = event {
            state.released.push(wayland_client::Proxy::id(buffer));
        }
    }
}

impl Dispatch<zwp_linux_dmabuf_v1::ZwpLinuxDmabufV1, ()> for TestClient {
    fn event(
        _: &mut Self,
        _: &zwp_linux_dmabuf_v1::ZwpLinuxDmabufV1,
        _: zwp_linux_dmabuf_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<zwp_linux_buffer_params_v1::ZwpLinuxBufferParamsV1, ()> for TestClient {
    fn event(
        _: &mut Self,
        _: &zwp_linux_buffer_params_v1::ZwpLinuxBufferParamsV1,
        _: zwp_linux_buffer_params_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wp_linux_drm_syncobj_manager_v1::WpLinuxDrmSyncobjManagerV1, ()> for TestClient {
    fn event(
        _: &mut Self,
        _: &wp_linux_drm_syncobj_manager_v1::WpLinuxDrmSyncobjManagerV1,
        _: wp_linux_drm_syncobj_manager_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wp_linux_drm_syncobj_surface_v1::WpLinuxDrmSyncobjSurfaceV1, ()> for TestClient {
    fn event(
        _: &mut Self,
        _: &wp_linux_drm_syncobj_surface_v1::WpLinuxDrmSyncobjSurfaceV1,
        _: wp_linux_drm_syncobj_surface_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wp_linux_drm_syncobj_timeline_v1::WpLinuxDrmSyncobjTimelineV1, ()> for TestClient {
    fn event(
        _: &mut Self,
        _: &wp_linux_drm_syncobj_timeline_v1::WpLinuxDrmSyncobjTimelineV1,
        _: wp_linux_drm_syncobj_timeline_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wp_viewporter::WpViewporter, ()> for TestClient {
    fn event(
        _: &mut Self,
        _: &wp_viewporter::WpViewporter,
        _: wp_viewporter::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wp_viewport::WpViewport, ()> for TestClient {
    fn event(
        _: &mut Self,
        _: &wp_viewport::WpViewport,
        _: wp_viewport::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wp_fifo_manager_v1::WpFifoManagerV1, ()> for TestClient {
    fn event(
        _: &mut Self,
        _: &wp_fifo_manager_v1::WpFifoManagerV1,
        _: wp_fifo_manager_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wp_fifo_v1::WpFifoV1, ()> for TestClient {
    fn event(
        _: &mut Self,
        _: &wp_fifo_v1::WpFifoV1,
        _: wp_fifo_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wp_fractional_scale_manager_v1::WpFractionalScaleManagerV1, ()> for TestClient {
    fn event(
        _: &mut Self,
        _: &wp_fractional_scale_manager_v1::WpFractionalScaleManagerV1,
        _: wp_fractional_scale_manager_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wp_fractional_scale_v1::WpFractionalScaleV1, ()> for TestClient {
    fn event(
        state: &mut Self,
        _: &wp_fractional_scale_v1::WpFractionalScaleV1,
        event: wp_fractional_scale_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wp_fractional_scale_v1::Event::PreferredScale { scale } = event {
            state.fraction_told = Some(scale);
        }
    }
}

impl Dispatch<wl_data_device_manager::WlDataDeviceManager, ()> for TestClient {
    fn event(
        _: &mut Self,
        _: &wl_data_device_manager::WlDataDeviceManager,
        _: wl_data_device_manager::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_data_device::WlDataDevice, ()> for TestClient {
    fn event(
        state: &mut Self,
        _: &wl_data_device::WlDataDevice,
        event: wl_data_device::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_data_device::Event::Selection { id } = event {
            state.selection = id.map(|offer| {
                let mimes = wayland_client::Proxy::data::<Mimes>(&offer)
                    .map(Mimes::list)
                    .unwrap_or_default();
                (offer, mimes)
            });
        }
    }

    wayland_client::event_created_child!(TestClient, wl_data_device::WlDataDevice, [
        wl_data_device::EVT_DATA_OFFER_OPCODE => (wl_data_offer::WlDataOffer, Mimes::default()),
    ]);
}

impl Dispatch<wl_data_offer::WlDataOffer, Mimes> for TestClient {
    fn event(
        _: &mut Self,
        _: &wl_data_offer::WlDataOffer,
        event: wl_data_offer::Event,
        mimes: &Mimes,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_data_offer::Event::Offer { mime_type } = event {
            mimes.push(mime_type);
        }
    }
}

impl Dispatch<wl_data_source::WlDataSource, Bytes> for TestClient {
    fn event(
        state: &mut Self,
        _: &wl_data_source::WlDataSource,
        event: wl_data_source::Event,
        bytes: &Bytes,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            wl_data_source::Event::Send { fd, .. } => give(bytes, fd),
            wl_data_source::Event::Cancelled => state.cancelled += 1,
            _ => {}
        }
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

impl Dispatch<zwp_primary_selection_device_v1::ZwpPrimarySelectionDeviceV1, ()> for TestClient {
    fn event(
        state: &mut Self,
        _: &zwp_primary_selection_device_v1::ZwpPrimarySelectionDeviceV1,
        event: zwp_primary_selection_device_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let zwp_primary_selection_device_v1::Event::Selection { id } = event {
            state.primary = id.map(|offer| {
                let mimes = wayland_client::Proxy::data::<Mimes>(&offer)
                    .map(Mimes::list)
                    .unwrap_or_default();
                (offer, mimes)
            });
        }
    }

    wayland_client::event_created_child!(
        TestClient,
        zwp_primary_selection_device_v1::ZwpPrimarySelectionDeviceV1,
        [
            zwp_primary_selection_device_v1::EVT_DATA_OFFER_OPCODE => (
                zwp_primary_selection_offer_v1::ZwpPrimarySelectionOfferV1,
                Mimes::default()
            ),
        ]
    );
}

impl Dispatch<zwp_primary_selection_offer_v1::ZwpPrimarySelectionOfferV1, Mimes> for TestClient {
    fn event(
        _: &mut Self,
        _: &zwp_primary_selection_offer_v1::ZwpPrimarySelectionOfferV1,
        event: zwp_primary_selection_offer_v1::Event,
        mimes: &Mimes,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let zwp_primary_selection_offer_v1::Event::Offer { mime_type } = event {
            mimes.push(mime_type);
        }
    }
}

impl Dispatch<zwp_primary_selection_source_v1::ZwpPrimarySelectionSourceV1, Bytes> for TestClient {
    fn event(
        state: &mut Self,
        _: &zwp_primary_selection_source_v1::ZwpPrimarySelectionSourceV1,
        event: zwp_primary_selection_source_v1::Event,
        bytes: &Bytes,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            zwp_primary_selection_source_v1::Event::Send { fd, .. } => give(bytes, fd),
            zwp_primary_selection_source_v1::Event::Cancelled => state.cancelled += 1,
            _ => {}
        }
    }
}

impl Dispatch<zwp_pointer_constraints_v1::ZwpPointerConstraintsV1, ()> for TestClient {
    fn event(
        _: &mut Self,
        _: &zwp_pointer_constraints_v1::ZwpPointerConstraintsV1,
        _: zwp_pointer_constraints_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<zwp_locked_pointer_v1::ZwpLockedPointerV1, ()> for TestClient {
    fn event(
        state: &mut Self,
        _: &zwp_locked_pointer_v1::ZwpLockedPointerV1,
        event: zwp_locked_pointer_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            zwp_locked_pointer_v1::Event::Locked => state.constrained = true,
            zwp_locked_pointer_v1::Event::Unlocked => state.constrained = false,
            _ => {}
        }
    }
}

impl Dispatch<zwp_confined_pointer_v1::ZwpConfinedPointerV1, ()> for TestClient {
    fn event(
        state: &mut Self,
        _: &zwp_confined_pointer_v1::ZwpConfinedPointerV1,
        event: zwp_confined_pointer_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            zwp_confined_pointer_v1::Event::Confined => state.constrained = true,
            zwp_confined_pointer_v1::Event::Unconfined => state.constrained = false,
            _ => {}
        }
    }
}

impl Dispatch<zwp_relative_pointer_manager_v1::ZwpRelativePointerManagerV1, ()> for TestClient {
    fn event(
        _: &mut Self,
        _: &zwp_relative_pointer_manager_v1::ZwpRelativePointerManagerV1,
        _: zwp_relative_pointer_manager_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<zwp_relative_pointer_v1::ZwpRelativePointerV1, ()> for TestClient {
    fn event(
        state: &mut Self,
        _: &zwp_relative_pointer_v1::ZwpRelativePointerV1,
        event: zwp_relative_pointer_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let zwp_relative_pointer_v1::Event::RelativeMotion {
            dx,
            dy,
            dx_unaccel,
            dy_unaccel,
            ..
        } = event
        {
            state.relative_moves.push((dx, dy, dx_unaccel, dy_unaccel));
        }
    }
}

impl Dispatch<wl_subcompositor::WlSubcompositor, ()> for TestClient {
    fn event(
        _: &mut Self,
        _: &wl_subcompositor::WlSubcompositor,
        _: wl_subcompositor::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_subsurface::WlSubsurface, ()> for TestClient {
    fn event(
        _: &mut Self,
        _: &wl_subsurface::WlSubsurface,
        _: wl_subsurface::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl PopupHandler for TestClient {
    fn configure(
        &mut self,
        _conn: &Connection,
        qh: &QueueHandle<Self>,
        popup: &Popup,
        config: PopupConfigure,
    ) {
        self.popup_geometry = Some((config.position, (config.width, config.height)));
        if config.width <= 0 || config.height <= 0 {
            return;
        }
        if self.popup_waits_for_frame {
            // As Firefox: an empty commit asking for a callback, and the
            // menu drawn when it is answered.
            self.popup_waiting = Some((config.width, config.height));
            let surface = popup.wl_surface();
            surface.frame(qh, surface.clone());
            surface.commit();
            return;
        }
        self.draw_popup(qh, popup, (config.width, config.height));
    }

    fn done(&mut self, _conn: &Connection, _qh: &QueueHandle<Self>, _popup: &Popup) {
        self.popup_done = true;
    }
}

impl TestClient {
    /// Draw the fixture's popup menu at `size` (and its shadow).
    fn draw_popup(&mut self, qh: &QueueHandle<Self>, popup: &Popup, size: (i32, i32)) {
        self.popup_size = Some(size);
        let (sx, sy) = self.popup_shadow;
        let width = (size.0 + 2 * sx) as u32;
        let height = (size.1 + 2 * sy) as u32;
        let Ok((buffer, canvas)) = self.pool.create_buffer(
            width as i32,
            height as i32,
            width as i32 * 4,
            wl_shm::Format::Argb8888,
        ) else {
            return;
        };
        for px in canvas.as_chunks_mut::<4>().0 {
            *px = self.popup_colour;
        }
        if (sx, sy) != (0, 0) {
            popup
                .xdg_surface()
                .set_window_geometry(sx, sy, size.0, size.1);
        }
        let surface = popup.wl_surface();
        if let Some(serial) = self.popup_grab_on_configure.take()
            && let Some(seat) = self.seat.as_ref()
        {
            popup.xdg_popup().grab(seat, serial);
        }
        surface.damage_buffer(0, 0, width as i32, height as i32);
        if buffer.attach_to(surface).is_ok() {
            surface.frame(qh, surface.clone());
            surface.commit();
            self.popup_configured = true;
        }
    }
}

delegate_compositor!(TestClient);
delegate_output!(TestClient);
delegate_shm!(TestClient);
delegate_xdg_shell!(TestClient);
delegate_xdg_popup!(TestClient);
delegate_xdg_window!(TestClient);
delegate_registry!(TestClient);

impl ProvidesRegistryState for TestClient {
    fn registry(&mut self) -> &mut RegistryState {
        &mut self.registry_state
    }
    registry_handlers![OutputState];
}
