// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The layer-shell fixture: a client that is a layer surface, not a window.

#[allow(clippy::wildcard_imports)]
use super::*;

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
    /// Every `wl_surface.enter` and `leave` it was sent, in wire order.
    pub outputs_told: Vec<OutputTold>,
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
        // Outputs before the first surface, as apps bind them: a server that
        // speaks of the output too early is heard.
        let output_state = OutputState::new(&globals, &qh);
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
                output_state,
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
                outputs_told: Vec::new(),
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

    /// Destroy the layer surface's role and keep its `wl_surface`.
    pub fn drop_role(&self) {
        if let SurfaceKind::Wlr(layer) = self.layer.kind() {
            layer.destroy();
        }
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

    /// Destroy the popup's role and surface.
    pub fn destroy_popup(&mut self) {
        self.popup.take();
    }

    pub(super) fn draw(&mut self, qh: &QueueHandle<Self>) {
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
        surface: &wl_surface::WlSurface,
        _output: &wl_output::WlOutput,
    ) {
        self.outputs_told.push(OutputTold {
            surface: surface.id(),
            entered: true,
            drawn: self.drawn,
        });
    }

    fn surface_leave(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        surface: &wl_surface::WlSurface,
        _output: &wl_output::WlOutput,
    ) {
        self.outputs_told.push(OutputTold {
            surface: surface.id(),
            entered: false,
            drawn: self.drawn,
        });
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
