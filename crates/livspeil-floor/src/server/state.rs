// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The server's state, its protocol handlers and its loop.

use std::os::unix::net::UnixStream;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;
use std::sync::mpsc::SyncSender;
use std::time::Instant;

use smithay::{
    backend::input::{Axis, AxisSource, ButtonState, KeyState},
    delegate_compositor, delegate_data_device, delegate_output, delegate_seat,
    delegate_xdg_activation, delegate_xdg_decoration, delegate_xdg_shell,
    input::{
        Seat, SeatHandler, SeatState,
        keyboard::{KeyboardTarget, Keycode, XkbConfig},
        pointer::{AxisFrame, ButtonEvent, CursorImageStatus, MotionEvent},
    },
    output::{Mode as OutputMode, Output, PhysicalProperties, Subpixel},
    reexports::{
        calloop::{
            EventLoop, Interest, LoopSignal, Mode as PollMode, PostAction,
            channel::{Channel, Event as ChannelEvent},
            generic::Generic,
        },
        wayland_protocols::xdg::{
            decoration::zv1::server::zxdg_toplevel_decoration_v1::Mode as DecorationMode,
            shell::server::xdg_toplevel::State as ToplevelState,
        },
        wayland_server::{
            Client, Display, DisplayHandle, Resource,
            backend::{ClientData, ClientId, DisconnectReason},
            protocol::{wl_buffer::WlBuffer, wl_seat::WlSeat, wl_surface::WlSurface},
        },
    },
    utils::{Serial, SerialCounter, Transform},
    wayland::{
        compositor::{
            BufferAssignment, CompositorClientState, CompositorHandler, CompositorState,
            SurfaceAttributes, TraversalAction, get_parent, with_states,
            with_surface_tree_downward,
        },
        output::OutputHandler,
        selection::{
            SelectionHandler,
            data_device::{
                ClientDndGrabHandler, DataDeviceHandler, DataDeviceState, ServerDndGrabHandler,
            },
        },
        shell::xdg::{
            PopupSurface, PositionerState, SurfaceCachedState, ToplevelSurface, XdgShellHandler,
            XdgShellState, XdgToplevelSurfaceData,
            decoration::{XdgDecorationHandler, XdgDecorationState},
        },
        socket::ListeningSocketSource,
        xdg_activation::{
            XdgActivationHandler, XdgActivationState, XdgActivationToken, XdgActivationTokenData,
        },
    },
};

use super::picture::Picture;
use super::shm::{self, ReadError};
use super::{
    ClientKey, Edges, FromFloor, Mods, Outbox, ServerError, ServerOptions, ToFloor, WindowId,
};

/// Frame callbacks a surface may keep waiting; older ones are answered at
/// once, so a client that asks every commit cannot grow the list forever.
const MAX_CALLBACKS: usize = 16;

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

impl ClientData for ClientState {
    fn initialized(&self, _client: ClientId) {}

    fn disconnected(&self, _client: ClientId, _reason: DisconnectReason) {
        if let Ok(mut gone) = self.gone.lock() {
            gone.push(self.key);
        }
    }
}

/// A toplevel window.
#[derive(Debug)]
struct Window {
    id: WindowId,
    client: ClientKey,
    toplevel: ToplevelSurface,
    /// It has a picture and Live was told it is open.
    mapped: bool,
    /// Where its window geometry starts in its surface, logical pixels.
    offset: (i32, i32),
    /// A picture was sent and no frame showed the window since.
    in_flight: bool,
    /// The newest picture, kept back while one is in flight: a client
    /// that draws faster than Live shows (or while it is hidden) has at
    /// most one picture on its way and one waiting.
    held: Option<Picture>,
}

/// The server's state.
pub(crate) struct ServerState {
    dh: DisplayHandle,
    start: Instant,
    compositor: CompositorState,
    xdg_shell: XdgShellState,
    /// Kept alive: it owns the decoration global.
    _decoration: XdgDecorationState,
    activation: XdgActivationState,
    data_device: DataDeviceState,
    seat_state: SeatState<ServerState>,
    seat: Seat<ServerState>,
    output: Output,
    windows: Vec<Window>,
    next_window: u64,
    next_client: u64,
    gone: Gone,
    out: Outbox,
    signal: LoopSignal,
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
            let _ = ready.try_send(Err(ServerError(e.0.clone())));
            e.0
        }
        Err(_) => "the server failed".to_owned(),
    };
    tracing::info!("floor server: {why}");
    stopped.send(FromFloor::Stopped(why));
}

fn fail(what: &str, e: impl std::fmt::Display) -> ServerError {
    ServerError(format!("{what}: {e}"))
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
    let state = ServerState::new(&dh, options.output, out, event_loop.get_signal());
    let handle = event_loop.handle();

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
            data.state.tell_gone();
        })
        .map_err(|e| fail("event loop", e))
}

fn root_of(surface: &WlSurface) -> WlSurface {
    let mut root = surface.clone();
    while let Some(parent) = get_parent(&root) {
        root = parent;
    }
    root
}

/// The buffer a surface's last commit attached, taken so it is handled
/// once.
fn take_buffer(surface: &WlSurface) -> Option<BufferAssignment> {
    with_states(surface, |states| {
        let mut attributes = states.cached_state.get::<SurfaceAttributes>();
        let current = attributes.current();
        // Keep the frame callbacks bounded.
        let extra = current.frame_callbacks.len().saturating_sub(MAX_CALLBACKS);
        for callback in current.frame_callbacks.drain(..extra) {
            callback.done(0);
        }
        current.buffer.take()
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

impl ServerState {
    fn new(dh: &DisplayHandle, output_size: (i32, i32), out: Outbox, signal: LoopSignal) -> Self {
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
        output.create_global::<ServerState>(dh);
        let mut state = ServerState {
            dh: dh.clone(),
            start: Instant::now(),
            compositor: CompositorState::new::<ServerState>(dh),
            xdg_shell: XdgShellState::new::<ServerState>(dh),
            _decoration: XdgDecorationState::new::<ServerState>(dh),
            activation: XdgActivationState::new::<ServerState>(dh),
            data_device: DataDeviceState::new::<ServerState>(dh),
            seat_state,
            seat,
            output,
            windows: Vec::new(),
            next_window: 1,
            next_client: 1,
            gone: Gone::default(),
            out,
            signal,
        };
        // Our own wl_shm (see `shm`), version 1.
        dh.create_global::<ServerState, smithay::reexports::wayland_server::protocol::wl_shm::WlShm, ()>(1, ());
        state.set_output(output_size.0, output_size.1);
        state
    }

    fn time(&self) -> u32 {
        u32::try_from(self.start.elapsed().as_millis() % u128::from(u32::MAX)).unwrap_or(0)
    }

    fn set_output(&mut self, width: i32, height: i32) {
        let mode = OutputMode {
            size: (width.clamp(1, 32_768), height.clamp(1, 32_768)).into(),
            refresh: 60_000,
        };
        self.output.change_current_state(
            Some(mode),
            Some(Transform::Normal),
            None,
            Some((0, 0).into()),
        );
        self.output.set_preferred(mode);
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
        for key in gone {
            // A window whose destruction was not reported still closes.
            let ids: Vec<WindowId> = self
                .windows
                .iter()
                .filter(|w| w.client == key)
                .map(|w| w.id)
                .collect();
            self.windows.retain(|w| w.client != key);
            for id in ids {
                self.out.send(FromFloor::Closed(id));
            }
            self.out.send(FromFloor::Disconnected(key));
        }
    }

    fn client_key(&self, surface: &WlSurface) -> Option<ClientKey> {
        let client = self.dh.get_client(surface.id()).ok()?;
        client.get_data::<ClientState>().map(|c| c.key)
    }

    fn index_of(&self, surface: &WlSurface) -> Option<usize> {
        self.windows
            .iter()
            .position(|w| w.toplevel.wl_surface() == surface)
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
            } => self.configure(window, size, (activated, maximized, resizing), tiled),
            ToFloor::Close(window) => {
                if let Some(w) = self.window(window) {
                    w.toplevel.send_close();
                }
            }
            ToFloor::KeyboardFocus { window, focused } => self.keyboard_focus(window, focused),
            ToFloor::PointerMotion { window, x, y } => self.pointer_motion(window, x, y),
            ToFloor::PointerLeave => self.pointer_leave(),
            ToFloor::PointerButton { button, pressed } => self.pointer_button(button, pressed),
            ToFloor::PointerAxis { x, y, steps } => self.pointer_axis(x, y, steps),
            ToFloor::Key {
                code,
                pressed,
                mods,
            } => self.key(code, pressed, mods),
            ToFloor::Modifiers(mods) => self.modifiers(mods),
            ToFloor::FrameDone(window) => self.frame_done(window),
            ToFloor::Output { width, height } => self.set_output(width, height),
            ToFloor::AddClient(stream) => self.add_client(stream),
            ToFloor::Shutdown => self.signal.stop(),
        }
    }

    fn configure(
        &mut self,
        window: WindowId,
        size: (u32, u32),
        (activated, maximized, resizing): (bool, bool, bool),
        tiled: Edges,
    ) {
        let Some(w) = self.window(window) else {
            return;
        };
        w.toplevel.with_pending_state(|s| {
            s.size = Some((clamp_size(size.0), clamp_size(size.1)).into());
            set(&mut s.states, ToplevelState::Activated, activated);
            set(&mut s.states, ToplevelState::Maximized, maximized);
            set(&mut s.states, ToplevelState::Resizing, resizing);
            set(&mut s.states, ToplevelState::TiledLeft, tiled.left);
            set(&mut s.states, ToplevelState::TiledRight, tiled.right);
            set(&mut s.states, ToplevelState::TiledTop, tiled.top);
            set(&mut s.states, ToplevelState::TiledBottom, tiled.bottom);
        });
        if w.toplevel.is_initial_configure_sent() {
            w.toplevel.send_pending_configure();
        }
    }

    fn keyboard_focus(&mut self, window: WindowId, focused: bool) {
        let Some(surface) = self.window(window).map(|w| w.toplevel.wl_surface().clone()) else {
            return;
        };
        let Some(keyboard) = self.seat.get_keyboard() else {
            return;
        };
        let serial = SERIALS.next_serial();
        if focused {
            keyboard.set_focus(self, Some(surface), serial);
        } else if keyboard.current_focus().as_ref() == Some(&surface) {
            keyboard.set_focus(self, None, serial);
        }
    }

    fn pointer_motion(&mut self, window: WindowId, x: f64, y: f64) {
        let Some((surface, offset)) = self
            .window(window)
            .filter(|w| w.mapped)
            .map(|w| (w.toplevel.wl_surface().clone(), w.offset))
        else {
            return;
        };
        let Some(pointer) = self.seat.get_pointer() else {
            return;
        };
        if !x.is_finite() || !y.is_finite() {
            return;
        }
        // The surface's origin, in the window's content coordinates.
        let origin = (f64::from(-offset.0), f64::from(-offset.1));
        let event = MotionEvent {
            location: (x, y).into(),
            serial: SERIALS.next_serial(),
            time: self.time(),
        };
        pointer.motion(self, Some((surface, origin.into())), &event);
        pointer.frame(self);
    }

    fn pointer_leave(&mut self) {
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
    }

    fn pointer_button(&mut self, button: u32, pressed: bool) {
        let Some(pointer) = self.seat.get_pointer() else {
            return;
        };
        let event = ButtonEvent {
            button,
            state: if pressed {
                ButtonState::Pressed
            } else {
                ButtonState::Released
            },
            serial: SERIALS.next_serial(),
            time: self.time(),
        };
        pointer.button(self, &event);
        pointer.frame(self);
    }

    fn pointer_axis(&mut self, x: f64, y: f64, steps: Option<(i32, i32)>) {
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

    fn frame_done(&mut self, window: WindowId) {
        let Some(w) = self.windows.iter_mut().find(|w| w.id == window) else {
            return;
        };
        let surface = w.toplevel.wl_surface().clone();
        // Live showed it: the picture kept back goes now.
        w.in_flight = false;
        if let Some(picture) = w.held.take() {
            w.in_flight = true;
            self.out.send(FromFloor::Picture { window, picture });
        }
        let time = self.time();
        with_surface_tree_downward(
            &surface,
            (),
            |_, _, ()| TraversalAction::DoChildren(()),
            |_, states, ()| {
                let mut attributes = states.cached_state.get::<SurfaceAttributes>();
                for callback in attributes.current().frame_callbacks.drain(..) {
                    callback.done(time);
                }
            },
            |_, _, ()| true,
        );
    }

    /// The picture of window `index` from `buffer`, and where its window
    /// geometry starts. A buffer that cannot be read disconnects its
    /// client.
    fn picture(&self, index: usize, buffer: &WlBuffer) -> Option<(Picture, (i32, i32))> {
        let surface = self.windows[index].toplevel.wl_surface();
        let layout = shm::layout(buffer)?;
        let (geometry, scale) = with_states(surface, |states| {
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
            (geometry, scale.clamp(1, 8))
        });
        let geometry = geometry.map(|g| {
            (
                g.loc.x.saturating_mul(scale),
                g.loc.y.saturating_mul(scale),
                g.size.w.saturating_mul(scale),
                g.size.h.saturating_mul(scale),
            )
        });
        let crop = layout.crop(geometry)?;
        match shm::read(buffer, crop) {
            Ok(picture) => {
                let x = i32::try_from(crop.x).unwrap_or(0) / scale;
                let y = i32::try_from(crop.y).unwrap_or(0) / scale;
                Some((picture, (x, y)))
            }
            Err(ReadError::Foreign) => None,
            Err(ReadError::Io(e)) => {
                tracing::info!("floor server: unreadable buffer ({e}): client disconnected");
                buffer.post_error(2u32, format!("the buffer cannot be read: {e}"));
                None
            }
        }
    }

    /// Release every buffer a subsurface or popup of this tree attached:
    /// their pictures are not shown yet.
    fn release_children(root: &WlSurface) {
        with_surface_tree_downward(
            root,
            (),
            |_, _, ()| TraversalAction::DoChildren(()),
            |surface, _, ()| {
                if surface != root
                    && let Some(BufferAssignment::NewBuffer(buffer)) = take_buffer(surface)
                {
                    buffer.release();
                }
            },
            |_, _, ()| true,
        );
    }

    fn opened(&self, index: usize, size: (u32, u32)) -> FromFloor {
        let w = &self.windows[index];
        let surface = w.toplevel.wl_surface();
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
        FromFloor::Opened {
            window: w.id,
            client: w.client,
            title: title.unwrap_or_default(),
            app_id: app_id.unwrap_or_default(),
            size,
            min,
            max,
        }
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

impl CompositorHandler for ServerState {
    fn compositor_state(&mut self) -> &mut CompositorState {
        &mut self.compositor
    }

    fn client_compositor_state<'a>(&self, client: &'a Client) -> &'a CompositorClientState {
        match client.get_data::<ClientState>() {
            Some(data) => &data.compositor,
            // Every client is inserted with a ClientState.
            None => {
                static FALLBACK: std::sync::OnceLock<CompositorClientState> =
                    std::sync::OnceLock::new();
                FALLBACK.get_or_init(CompositorClientState::default)
            }
        }
    }

    fn commit(&mut self, surface: &WlSurface) {
        let root = root_of(surface);
        Self::release_children(&root);
        let Some(index) = self.index_of(&root) else {
            // A popup or a surface with no role: its picture is not shown.
            if let Some(BufferAssignment::NewBuffer(buffer)) = take_buffer(&root) {
                buffer.release();
            }
            return;
        };
        if surface != &root {
            return;
        }
        let toplevel = self.windows[index].toplevel.clone();
        if !toplevel.is_initial_configure_sent() {
            // The client chooses its first size; Live sizes it once open.
            toplevel.send_configure();
        }
        match take_buffer(&root) {
            Some(BufferAssignment::NewBuffer(buffer)) => {
                let picture = self.picture(index, &buffer);
                buffer.release();
                let Some((picture, offset)) = picture else {
                    return;
                };
                let w = &mut self.windows[index];
                w.offset = offset;
                let id = w.id;
                if !w.mapped {
                    w.mapped = true;
                    self.output.enter(&root);
                    let opened = self.opened(index, (picture.width, picture.height));
                    self.out.send(opened);
                }
                let w = &mut self.windows[index];
                if w.in_flight {
                    w.held = Some(picture);
                } else {
                    w.in_flight = true;
                    self.out.send(FromFloor::Picture {
                        window: id,
                        picture,
                    });
                }
            }
            Some(BufferAssignment::Removed) => {
                let w = &mut self.windows[index];
                w.in_flight = false;
                w.held = None;
                if std::mem::take(&mut w.mapped) {
                    self.out.send(FromFloor::Closed(w.id));
                }
            }
            None => {}
        }
    }
}
delegate_compositor!(ServerState);

impl SeatHandler for ServerState {
    type KeyboardFocus = WlSurface;
    type PointerFocus = WlSurface;
    type TouchFocus = WlSurface;

    fn seat_state(&mut self) -> &mut SeatState<Self> {
        &mut self.seat_state
    }

    fn focus_changed(&mut self, _seat: &Seat<Self>, _focused: Option<&WlSurface>) {}

    fn cursor_image(&mut self, _seat: &Seat<Self>, _image: CursorImageStatus) {
        // Live's own cursor shows; client cursors are not drawn yet.
    }
}
delegate_seat!(ServerState);

impl SelectionHandler for ServerState {
    type SelectionUserData = ();
}
impl DataDeviceHandler for ServerState {
    fn data_device_state(&self) -> &DataDeviceState {
        &self.data_device
    }
}
impl ClientDndGrabHandler for ServerState {}
impl ServerDndGrabHandler for ServerState {}
delegate_data_device!(ServerState);

impl OutputHandler for ServerState {}
delegate_output!(ServerState);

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
        self.windows.push(Window {
            id,
            client,
            toplevel: surface,
            mapped: false,
            offset: (0, 0),
            in_flight: false,
            held: None,
        });
    }

    fn new_popup(&mut self, surface: PopupSurface, _positioner: PositionerState) {
        // Popups are not shown yet: dismissed at once, so a menu closes
        // instead of waiting for a configure.
        surface.send_popup_done();
    }

    fn grab(&mut self, _surface: PopupSurface, _seat: WlSeat, _serial: Serial) {}

    fn reposition_request(
        &mut self,
        surface: PopupSurface,
        _positioner: PositionerState,
        _token: u32,
    ) {
        surface.send_popup_done();
    }

    fn toplevel_destroyed(&mut self, surface: ToplevelSurface) {
        if let Some(i) = self.windows.iter().position(|w| w.toplevel == surface) {
            let w = self.windows.remove(i);
            if w.mapped {
                self.out.send(FromFloor::Closed(w.id));
            }
        }
    }

    fn title_changed(&mut self, surface: ToplevelSurface) {
        let title = self.toplevel_text(&surface, true);
        if let Some(w) = self
            .windows
            .iter()
            .find(|w| w.toplevel == surface && w.mapped)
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
            .find(|w| w.toplevel == surface && w.mapped)
        {
            self.out.send(FromFloor::AppId {
                window: w.id,
                app_id,
            });
        }
    }
}
delegate_xdg_shell!(ServerState);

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
        let root = root_of(&surface);
        if let Some(w) = self
            .windows
            .iter()
            .find(|w| w.toplevel.wl_surface() == &root && w.mapped)
        {
            self.out.send(FromFloor::Attention(w.id));
        }
    }
}
delegate_xdg_activation!(ServerState);
