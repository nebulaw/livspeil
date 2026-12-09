// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Live nested in another compositor, with real Wayland clients (D87,
//! D89, desk spec slice N1). Linux only.
//!
//! The Floor serves the Wayland socket on a thread of its own
//! ([`livspeil_floor::server`]); everything between it and Live is
//! messages. [`Nested`] reads the Floor's messages on the UI thread (the
//! host wakes it) and hands each Wayland client's to a [`Client`] of its
//! own, which asks the desktop through the same requests as a sample
//! client, so policy, limits, rules, tiling and motion apply unchanged.
//! The desktop's answers go back as messages: a window's rect becomes a
//! configure of its content (the rect without the title bar), focus
//! becomes `activated` and the keyboard, close becomes
//! `xdg_toplevel.close`, filled and tiled become `maximized` and
//! `tiled_*`, fullscreen becomes `fullscreen` (an app asks for it with a
//! request the desktop's policy checks: only the focused window).
//!
//! Pointer constraints (desk spec slice N3): when the Floor says a
//! window's lock or confinement is active, Live asks its host to hold the
//! real pointer ([`App::grab_pointer`]); the host's raw motion goes to the
//! focused window's client as [`ToFloor::RelativeMotion`] (winit reports
//! it before acceleration on Linux, so both values are that), and when
//! the host lets the pointer go (Live's window lost the focus) the Floor
//! hears the pointer left, which ends the constraint. On the seat every
//! other move is relative motion too (the session host sends it): X11
//! games under XWayland read their raw mouse input from it. Live's own keys work
//! as ever meanwhile.
//!
//! Pictures do not go through the desktop: each committed buffer is put
//! in a [`Store`] that [`Pictures`], the host's [`SurfaceSource`], uploads
//! to a texture when a frame shows the window; that frame is the window's
//! "frame done", so clients draw in step with Live's frames.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet, VecDeque};
use std::rc::Rc;
use std::sync::mpsc::Receiver;

use livspeil_desk::{ClientId, Launch, Refused, Reply, Request, Size, SurfaceId, limits};
use livspeil_floor::{
    common::configure_client_environment,
    server::{
        ClientKey, Constraint, Edges, FloorSender, FromFloor, LayerSurfaceKind, Mods, Server,
        ServerError, ServerOptions, ToFloor, WindowId,
    },
};
use livspeil_ui_core::{
    App, Element, EventCx, GrabEvent, KeyEvent, Model, Modifiers, MouseButton, PointerEvent,
    PointerGrab, PointerKind, ScrollDelta, div,
};
use livspeil_ui_theme::Theme;

use crate::client::{Client, ClientEvent, Configure, Outbox};
use crate::frame::TITLE_BAR;
use crate::launcher::command_for_log;
use crate::live::{Live, OverlayLayer};

pub use crate::pictures::{Counts, Pictures, Store};
pub use livspeil_floor::server;

/// Programs started for the nested desktop; stopped when the last handle
/// to them goes (clones share them).
#[derive(Clone, Debug, Default)]
pub struct Children(Rc<RefCell<Running>>);

/// The X display owned by this nested compositor, once XWayland is ready.
pub type XDisplay = Rc<Cell<Option<u32>>>;

#[derive(Clone, Debug)]
pub(crate) struct LaunchGate(Rc<RefCell<LaunchGateState>>);

#[derive(Debug)]
struct LaunchGateState {
    socket: String,
    children: Children,
    pending: Vec<Vec<String>>,
    resolved: bool,
    display: Option<u32>,
}

impl LaunchGate {
    fn new(socket: String, children: Children) -> Self {
        Self(Rc::new(RefCell::new(LaunchGateState {
            socket,
            children,
            pending: Vec::new(),
            resolved: false,
            display: None,
        })))
    }

    fn launch(&self, argv: &[String]) -> std::io::Result<()> {
        let mut state = self.0.borrow_mut();
        if !state.resolved {
            state.pending.push(argv.to_vec());
            return Ok(());
        }
        let socket = state.socket.clone();
        let display = state.display;
        state
            .children
            .spawn_args_with_display(argv, &socket, display)
    }

    pub(crate) fn resolve(&self, display: Option<u32>) {
        let (socket, children, pending) = {
            let mut state = self.0.borrow_mut();
            state.resolved = true;
            state.display = display;
            (
                state.socket.clone(),
                state.children.clone(),
                std::mem::take(&mut state.pending),
            )
        };
        let mut children = children;
        for argv in pending {
            if let Err(error) = children.spawn_args_with_display(&argv, &socket, display) {
                tracing::warn!(command = %command_for_log(&argv), %error, "cannot start queued client");
            }
        }
    }
}

/// The processes started, stopped when the last [`Children`] goes.
#[derive(Debug, Default)]
struct Running(Vec<std::process::Child>);

impl Running {
    /// Reap children that have exited so repeated launches cannot accumulate
    /// zombies until the nested session itself is dropped.
    fn reap_finished(&mut self) {
        self.0
            .retain_mut(|child| !matches!(child.try_wait(), Ok(Some(_))));
    }
}

impl Children {
    /// Start `cmd` through `sh -c` as a client of the socket `socket`:
    /// `WAYLAND_DISPLAY` is set to it, and the parent's display
    /// (`WAYLAND_SOCKET`, the outer `DISPLAY` for X11) is removed so the
    /// program cannot open on the desktop Live runs in. Standard desktop
    /// identity variables describe the client environment as Wayland.
    ///
    /// # Errors
    /// When the shell cannot be started.
    pub fn spawn(&mut self, cmd: &str, socket: &str) -> std::io::Result<()> {
        self.spawn_with_display(cmd, socket, None)
    }

    /// Start `cmd` with an optional display owned by this nested compositor.
    pub fn spawn_with_display(
        &mut self,
        cmd: &str,
        socket: &str,
        display: Option<u32>,
    ) -> std::io::Result<()> {
        let mut command = shell_command(cmd);
        configure_client_environment(&mut command, socket, display);
        let child = command.spawn()?;
        let mut running = self.0.borrow_mut();
        running.reap_finished();
        running.0.push(child);
        Ok(())
    }

    /// Start the program `argv[0]` with the arguments after it, not through
    /// a shell, as a client of the socket `socket`, as [`Children::spawn`]
    /// does; its input is empty. Programs that have ended are let go
    /// first.
    ///
    /// # Errors
    /// When `argv` is empty or the program cannot be started.
    pub fn spawn_args(&mut self, argv: &[String], socket: &str) -> std::io::Result<()> {
        self.spawn_args_with_display(argv, socket, None)
    }

    /// Start `argv` with an optional display owned by this nested compositor.
    pub fn spawn_args_with_display(
        &mut self,
        argv: &[String],
        socket: &str,
        display: Option<u32>,
    ) -> std::io::Result<()> {
        let Some((program, args)) = argv.split_first() else {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "no program to start",
            ));
        };
        let mut command = std::process::Command::new(program);
        command.args(args).stdin(std::process::Stdio::null());
        configure_client_environment(&mut command, socket, display);
        let child = command.spawn()?;
        let mut running = self.0.borrow_mut();
        running.reap_finished();
        running.0.push(child);
        Ok(())
    }
}

/// Build a shell command without allowing a command beginning with `-` to be
/// parsed as another shell option. The argument after `-c` supplies `$0`.
fn shell_command(cmd: &str) -> std::process::Command {
    let mut command = std::process::Command::new("sh");
    command.args(["-c", "--", cmd]);
    command
}

impl Drop for Running {
    fn drop(&mut self) {
        for child in &mut self.0 {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

/// How far one wheel step scrolls a client, in logical pixels.
const WHEEL_STEP: f64 = 15.0;

/// Messages for one Wayland client's adapter.
type Inbox = Rc<RefCell<VecDeque<FromFloor>>>;

/// One Wayland client as Live knows it.
struct Route {
    /// Its desktop client, once it opened a window.
    id: Option<ClientId>,
    inbox: Inbox,
}

/// Live's side of the Floor: reads its messages and routes them.
pub struct Nested {
    server: Server,
    rx: Receiver<FromFloor>,
    live: Model<Live>,
    routes: HashMap<ClientKey, Route>,
    owners: HashMap<WindowId, ClientKey>,
    /// Overlays shown (X11 override-redirect windows), by window: their
    /// Floor client and their desktop client.
    overlays: HashMap<WindowId, (ClientKey, ClientId)>,
    /// Layer-shell surfaces shown without a desktop frame, by window: their
    /// Floor client and their Live route.
    layer_surfaces: HashMap<WindowId, (ClientKey, ClientId)>,
    /// Input-method candidate surfaces shown above all other client-owned
    /// overlays, by window: their Floor client and Live route.
    input_method_popups: HashMap<WindowId, (ClientKey, ClientId)>,
    /// Client drag icons shown above every client-owned surface, by window.
    dnd_icons: HashMap<WindowId, (ClientKey, ClientId)>,
    store: Rc<RefCell<Store>>,
    pointer: Rc<PointerState>,
    xdisplay: XDisplay,
    output: (i32, i32),
    scale: f32,
    /// Whether the physical session has withdrawn the nested protocol seat.
    /// Content is still acknowledged, but it is not admitted into Live's
    /// renderer until the session resumes.
    paused: bool,
    stopped: bool,
}

impl std::fmt::Debug for Nested {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Nested")
            .field("socket", &self.server.socket_name())
            .field("clients", &self.routes.len())
            .finish_non_exhaustive()
    }
}

/// Serve real apps for `mounted`: start the Floor's Wayland server with
/// `options` (`wake` is called after each of its messages), start `spawn`
/// as its clients once the host's GPU is known
/// ([`Nested::start_when_ready`]), and give the launcher a hook that
/// starts apps as clients too (with XWayland's `DISPLAY` once it runs).
/// Nested and session Live both run through this. Returns the server
/// (pump it on wake, give its [`Nested::pictures`] to the renderer) and
/// the programs started.
///
/// # Errors
/// When the server cannot start, or has no socket.
pub fn serve(
    app: &App,
    mounted: crate::Mounted,
    options: ServerOptions,
    spawn: &[String],
    wake: impl Fn() + Send + Sync + 'static,
) -> Result<(Nested, Children), String> {
    let mut nested = Nested::start(app, mounted.live, options, wake)
        .map_err(|e| format!("cannot start the Wayland server: {e}"))?;
    let socket = nested
        .socket_name()
        .ok_or("the Wayland server has no socket")?
        .to_owned();
    println!("WAYLAND_DISPLAY={socket}");
    let children = Children::default();
    nested.start_when_ready(spawn.to_vec(), children.clone());
    let gate = LaunchGate::new(socket, children.clone());
    nested.set_launch_gate(gate.clone());
    mounted
        .launcher
        .set_hook(app, move |argv| gate.launch(argv));
    Ok((nested, children))
}

impl Nested {
    /// Start the Floor for the desktop `live`; `wake` is called from the
    /// Floor's thread whenever it sent something ([`Nested::pump`] reads
    /// it).
    ///
    /// # Errors
    /// When the Floor cannot start (no runtime directory for its socket).
    pub fn start(
        app: &App,
        live: Model<Live>,
        options: ServerOptions,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> Result<Nested, ServerError> {
        let (server, rx) = Server::start(options, wake)?;
        let area = live.read(app).desktop().output();
        let floor = server.sender();
        let mut nested = Nested {
            server,
            rx,
            live,
            routes: HashMap::new(),
            owners: HashMap::new(),
            overlays: HashMap::new(),
            layer_surfaces: HashMap::new(),
            input_method_popups: HashMap::new(),
            dnd_icons: HashMap::new(),
            store: Rc::new(RefCell::new(Store::with_xwayland(
                floor.clone(),
                options.xwayland,
            ))),
            pointer: Rc::new(PointerState::new(floor)),
            xdisplay: Rc::new(Cell::new(None)),
            output: options.output,
            scale: options.scale as f32,
            paused: false,
            stopped: false,
        };
        nested.sync_output(area_size(area), app.scale_factor());
        Ok(nested)
    }

    /// Start `commands` as clients of the socket once the host's picture
    /// source knows what the GPU imports, so that they are offered
    /// `linux-dmabuf-v1` from the start; they are kept in `children`.
    pub fn start_when_ready(&self, commands: Vec<String>, children: Children) {
        if let Some(socket) = self.socket_name() {
            self.store
                .borrow_mut()
                .start_when_ready(commands, socket.to_owned(), children);
        }
    }

    fn set_launch_gate(&mut self, gate: LaunchGate) {
        self.store.borrow_mut().set_ready_gate(gate);
    }

    /// The display number of the XWayland instance owned by this nested
    /// compositor, once it has started.
    #[must_use]
    pub fn xdisplay(&self) -> XDisplay {
        self.xdisplay.clone()
    }

    /// The socket's name for `WAYLAND_DISPLAY`.
    #[must_use]
    pub fn socket_name(&self) -> Option<&str> {
        self.server.socket_name()
    }

    /// A sender for messages to the Floor.
    #[must_use]
    pub fn sender(&self) -> FloorSender {
        self.server.sender()
    }

    /// Where pictures wait for the host; give it [`Pictures`] over it.
    #[must_use]
    pub fn pictures(&self) -> Pictures {
        Pictures::new(self.store.clone())
    }

    /// The pictures waiting, to read.
    #[must_use]
    pub fn store(&self) -> Rc<RefCell<Store>> {
        self.store.clone()
    }

    /// Whether the Floor stopped.
    #[must_use]
    pub fn is_stopped(&self) -> bool {
        self.stopped
    }

    /// Withdraw or restore the nested Floor seat for a physical VT/session
    /// transition. The state change is idempotent because backend callbacks
    /// may repeat while libseat settles.
    pub(crate) fn set_paused(&mut self, paused: bool) {
        if self.paused == paused {
            return;
        }
        self.paused = paused;
        self.server.send(if paused {
            ToFloor::Pause
        } else {
            ToFloor::Resume
        });
    }

    /// Read every message the Floor sent and carry it out.
    pub fn pump(&mut self, app: &mut App) {
        while let Ok(message) = self.rx.try_recv() {
            self.handle(app, message);
        }
        let output = self.live.read(app).desktop().output();
        self.sync_output(area_size(output), app.scale_factor());
    }

    /// Tell the Floor the output's size (all of Live's window, what a
    /// fullscreen app covers) and Live's scale, when they changed: its
    /// clients draw at that scale.
    fn sync_output(&mut self, size: (i32, i32), scale: f32) {
        if (size, scale) != (self.output, self.scale) {
            self.output = size;
            self.scale = scale;
            self.server.send(ToFloor::Output {
                width: size.0,
                height: size.1,
                scale: f64::from(scale),
            });
        }
    }

    fn handle(&mut self, app: &mut App, message: FromFloor) {
        match message {
            FromFloor::Picture {
                window,
                generation,
                picture,
            } => {
                let resized = self.store.borrow_mut().set(window, generation, picture);
                if self.paused {
                    self.store.borrow_mut().discard_pending(window);
                    return;
                }
                // A picture of another size is laid out again at its size.
                let surface = self.store.borrow().surface(window);
                if let (true, Some(surface)) = (resized, surface) {
                    self.live.update(app, |l, cx| {
                        l.redraw(surface);
                        cx.notify();
                    });
                }
                app.request_frame();
            }
            FromFloor::Frame { window, frame } => {
                let resized = self.store.borrow_mut().set_frame(window, frame);
                if self.paused {
                    self.store.borrow_mut().discard_pending(window);
                    return;
                }
                let surface = self.store.borrow().surface(window);
                if let (true, Some(surface)) = (resized, surface) {
                    self.live.update(app, |l, cx| {
                        l.redraw(surface);
                        cx.notify();
                    });
                }
                app.request_frame();
            }
            FromFloor::Opened { window, client, .. } => {
                self.owners.insert(window, client);
                if self.route(app, client).is_none() {
                    // Refused (too many apps): it is asked to go.
                    self.server.send(ToFloor::Close(window));
                    return;
                }
                self.deliver(app, client, message);
            }
            FromFloor::Overlay {
                window,
                client,
                x,
                y,
                size,
            } => {
                let Some(id) = self.route(app, client) else {
                    return;
                };
                self.overlays.insert(window, (client, id));
                #[allow(clippy::cast_precision_loss)]
                let rect =
                    livspeil_desk::Rect::new(x as f32, y as f32, size.0 as f32, size.1 as f32);
                self.live.update(app, |l, cx| {
                    l.set_overlay(id, window.0, rect);
                    cx.notify();
                });
                app.request_frame();
            }
            FromFloor::Layer {
                window,
                client,
                layer,
                x,
                y,
                size,
            } => {
                let Some(id) = self.route(app, client) else {
                    self.server.send(ToFloor::Close(window));
                    return;
                };
                self.layer_surfaces.insert(window, (client, id));
                #[allow(clippy::cast_precision_loss)]
                let rect =
                    livspeil_desk::Rect::new(x as f32, y as f32, size.0 as f32, size.1 as f32);
                let layer = match layer {
                    LayerSurfaceKind::Background => OverlayLayer::Background,
                    LayerSurfaceKind::Bottom => OverlayLayer::Bottom,
                    LayerSurfaceKind::Top => OverlayLayer::Top,
                    LayerSurfaceKind::Overlay => OverlayLayer::Overlay,
                };
                self.live.update(app, |l, cx| {
                    l.set_layer_overlay(id, window.0, rect, layer);
                    cx.notify();
                });
                app.request_frame();
            }
            FromFloor::InputMethodPopup {
                window,
                client,
                x,
                y,
                size,
            } => {
                let Some(id) = self.route(app, client) else {
                    tracing::warn!(?window, ?client, "cannot route input-method popup");
                    return;
                };
                self.input_method_popups.insert(window, (client, id));
                #[allow(clippy::cast_precision_loss)]
                let rect =
                    livspeil_desk::Rect::new(x as f32, y as f32, size.0 as f32, size.1 as f32);
                self.live.update(app, |l, cx| {
                    l.set_layer_overlay(id, window.0, rect, OverlayLayer::InputMethod);
                    cx.notify();
                });
                app.request_frame();
            }
            FromFloor::DndIcon {
                window,
                client,
                x,
                y,
                size,
            } => {
                let Some(id) = self.route(app, client) else {
                    tracing::warn!(?window, ?client, "cannot route drag icon");
                    return;
                };
                self.dnd_icons.insert(window, (client, id));
                #[allow(clippy::cast_precision_loss)]
                let rect =
                    livspeil_desk::Rect::new(x as f32, y as f32, size.0 as f32, size.1 as f32);
                self.live.update(app, |l, cx| {
                    l.set_layer_overlay(id, window.0, rect, OverlayLayer::DragIcon);
                    cx.notify();
                });
                app.request_frame();
            }
            FromFloor::Buffer {
                window,
                generation,
                buffer,
            } => {
                let resized = self.store.borrow_mut().set_gpu(window, generation, buffer);
                if self.paused {
                    self.store.borrow_mut().discard_pending(window);
                    return;
                }
                let surface = self.store.borrow().surface(window);
                if let (true, Some(surface)) = (resized, surface) {
                    self.live.update(app, |l, cx| {
                        l.redraw(surface);
                        cx.notify();
                    });
                }
                app.request_frame();
            }
            FromFloor::Forget(id) => self.store.borrow_mut().forget(id),
            FromFloor::Pointer { window, constraint } => {
                let grab = match constraint {
                    Constraint::Locked => PointerGrab::Locked,
                    Constraint::Confined => PointerGrab::Confined,
                    Constraint::Released => PointerGrab::Free,
                };
                let held = (grab != PointerGrab::Free).then_some(window);
                // A release of another window's constraint than the one
                // held now changes nothing.
                if held.is_some() || self.pointer.held.get() == Some(window) {
                    self.pointer.held.set(held);
                    app.grab_pointer(grab);
                }
            }
            FromFloor::Retitled { window, .. }
            | FromFloor::AppId { window, .. }
            | FromFloor::Fullscreen { window, .. }
            | FromFloor::Attention(window) => {
                if let Some(&client) = self.owners.get(&window) {
                    self.deliver(app, client, message);
                }
            }
            FromFloor::AskSize { window, .. } => {
                if let Some(&client) = self.owners.get(&window) {
                    self.deliver(app, client, message);
                }
            }
            FromFloor::Xwayland(result) => {
                let display = result.ok();
                self.xdisplay.set(display);
                self.store.borrow_mut().xwayland_ready(display);
            }
            FromFloor::Closed(window) => {
                self.store.borrow_mut().remove(window);
                // The desktop may otherwise be visually unchanged (in
                // particular when this was the last client window). A
                // frame gives the host's surface source a chance to run
                // its maintenance hook and release closed-window state.
                app.request_frame();
                if let Some((_, id)) = self.overlays.remove(&window) {
                    self.live.update(app, |l, cx| {
                        l.remove_overlay(id, window.0);
                        cx.notify();
                    });
                    return;
                }
                if let Some((_, id)) = self.layer_surfaces.remove(&window) {
                    self.live.update(app, |l, cx| {
                        l.remove_overlay(id, window.0);
                        cx.notify();
                    });
                    return;
                }
                if let Some((_, id)) = self.input_method_popups.remove(&window) {
                    self.live.update(app, |l, cx| {
                        l.remove_overlay(id, window.0);
                        cx.notify();
                    });
                    return;
                }
                if let Some((_, id)) = self.dnd_icons.remove(&window) {
                    self.live.update(app, |l, cx| {
                        l.remove_overlay(id, window.0);
                        cx.notify();
                    });
                    return;
                }
                if let Some(client) = self.owners.remove(&window) {
                    self.deliver(app, client, message);
                }
            }
            FromFloor::Disconnected(client) => {
                self.owners.retain(|_, c| *c != client);
                self.overlays.retain(|_, (c, _)| *c != client);
                self.dnd_icons.retain(|_, (c, _)| *c != client);
                let input_method_popups: Vec<(WindowId, ClientId)> = self
                    .input_method_popups
                    .extract_if(|_, (c, _)| *c == client)
                    .map(|(window, (_, id))| (window, id))
                    .collect();
                let layers: Vec<(WindowId, ClientId)> = self
                    .layer_surfaces
                    .extract_if(|_, (c, _)| *c == client)
                    .map(|(window, (_, id))| (window, id))
                    .collect();
                let dnd_icons: Vec<(WindowId, ClientId)> = self
                    .dnd_icons
                    .extract_if(|_, (c, _)| *c == client)
                    .map(|(window, (_, id))| (window, id))
                    .collect();
                if !layers.is_empty() {
                    self.live.update(app, |l, cx| {
                        for (window, id) in layers {
                            l.remove_overlay(id, window.0);
                        }
                        cx.notify();
                    });
                }
                if !input_method_popups.is_empty() {
                    self.live.update(app, |l, cx| {
                        for (window, id) in input_method_popups {
                            l.remove_overlay(id, window.0);
                        }
                        cx.notify();
                    });
                }
                if !dnd_icons.is_empty() {
                    self.live.update(app, |l, cx| {
                        for (window, id) in dnd_icons {
                            l.remove_overlay(id, window.0);
                        }
                        cx.notify();
                    });
                }
                if let Some(Route { id: Some(id), .. }) = self.routes.remove(&client) {
                    self.live.update(app, |l, cx| {
                        cx.notify();
                        l.disconnect(id);
                    });
                }
            }
            FromFloor::Stopped(why) => {
                tracing::error!(reason = %why, "Wayland server stopped");
                self.stopped = true;
                for (_, route) in self.routes.drain() {
                    if let Some(id) = route.id {
                        self.live.update(app, |l, cx| {
                            cx.notify();
                            l.disconnect(id);
                        });
                    }
                }
            }
        }
    }

    /// The desktop client of Floor client `client`, launched the first
    /// time (an adapter in front of it); `None` when the desktop refuses
    /// another app.
    fn route(&mut self, app: &mut App, client: ClientKey) -> Option<ClientId> {
        let route = self.routes.entry(client).or_insert_with(|| Route {
            id: None,
            inbox: Inbox::default(),
        });
        if route.id.is_none() {
            let adapter = Wayland::new(
                route.inbox.clone(),
                self.server.sender(),
                self.pointer.clone(),
                self.store.clone(),
            );
            let launched = self.live.update(app, |l, cx| {
                cx.notify();
                l.launch(Launch::User, Box::new(adapter))
            });
            route.id = launched.ok();
        }
        route.id
    }

    /// Put `message` in the inbox of `client`'s adapter and let it act.
    fn deliver(&mut self, app: &mut App, client: ClientKey, message: FromFloor) {
        let Some(route) = self.routes.get(&client) else {
            return;
        };
        let Some(id) = route.id else {
            return;
        };
        route.inbox.borrow_mut().push_back(message);
        self.live.update(app, |l, cx| {
            cx.notify();
            l.poll(id);
        });
    }
}

/// The output's size for the desktop's area.
#[allow(clippy::cast_possible_truncation)]
fn area_size(area: livspeil_desk::Rect) -> (i32, i32) {
    (
        area.width.round().clamp(1.0, 32_768.0) as i32,
        area.height.round().clamp(1.0, 32_768.0) as i32,
    )
}

/// Which window the pointer is in, shared by the adapters (there is one
/// pointer).
#[derive(Debug)]
struct PointerState {
    floor: FloorSender,
    /// The content of `inside` saw the current move.
    claimed: Cell<bool>,
    /// The window the client was last told the pointer is in.
    inside: Cell<Option<WindowId>>,
    /// The window whose constraint has Live's host hold the pointer.
    held: Cell<Option<WindowId>>,
}

impl PointerState {
    fn new(floor: FloorSender) -> Self {
        PointerState {
            floor,
            claimed: Cell::new(false),
            inside: Cell::new(None),
            held: Cell::new(None),
        }
    }

    /// The pointer is at `x`, `y` in `window`'s content, with `held`
    /// modifiers. They go first: the client reads the pointer event that
    /// follows (a move, a click, a scroll) with them, even when one went
    /// down while Live's window was not focused.
    fn at(&self, window: WindowId, x: f32, y: f32, global_x: f32, global_y: f32, held: Modifiers) {
        self.claimed.set(true);
        self.inside.set(Some(window));
        if global_x.is_finite() && global_y.is_finite() {
            self.floor.send(ToFloor::PointerPosition {
                x: f64::from(global_x),
                y: f64::from(global_y),
            });
        }
        self.floor.send(ToFloor::Modifiers(mods(held)));
        self.floor.send(ToFloor::PointerMotion {
            window,
            x: f64::from(x),
            y: f64::from(y),
        });
    }

    /// The desktop saw a move: before the content does, or after.
    fn moved(&self, before: bool) {
        if before {
            self.claimed.set(false);
        } else if !self.claimed.get() && self.inside.take().is_some() {
            self.floor.send(ToFloor::PointerLeave);
        }
    }

    /// Force the protocol-side pointer focus to end without a motion event.
    fn left(&self) {
        self.claimed.set(false);
        if self.inside.take().is_some() {
            self.floor.send(ToFloor::PointerLeave);
        }
    }
}

/// The Floor's modifiers for the host's (Super is `cmd`).
fn mods(m: Modifiers) -> Mods {
    Mods {
        shift: m.shift,
        ctrl: m.ctrl,
        alt: m.alt,
        logo: m.cmd,
    }
}

/// The evdev code of a pointer button.
fn button_code(button: MouseButton) -> Option<u32> {
    Some(match button {
        MouseButton::Left => 0x110,
        MouseButton::Right => 0x111,
        MouseButton::Middle => 0x112,
        // Back and forward, as the winit host numbers them.
        MouseButton::Other(3) => 0x113,
        MouseButton::Other(4) => 0x114,
        MouseButton::Other(_) => return None,
    })
}

/// Cut `text` to the desktop's limit, at a character boundary.
fn fit(mut text: String) -> String {
    if text.len() > limits::TEXT {
        let mut end = limits::TEXT;
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        text.truncate(end);
    }
    text
}

/// What a request of the last outbox was, for its answer.
#[derive(Clone, Copy, Debug)]
enum Sent {
    /// It opens this window.
    Open(WindowId),
    /// It asks for this window to be fullscreen, or not.
    Fullscreen(WindowId, bool),
    /// Anything else.
    Other,
}

/// A Wayland client as a desktop client: its messages become requests,
/// the desktop's events become messages to the Floor.
struct Wayland {
    inbox: Inbox,
    floor: FloorSender,
    pointer: Rc<PointerState>,
    store: Rc<RefCell<Store>>,
    /// The requests of the last outbox.
    sent: Vec<Sent>,
    /// What each window was last configured with.
    configured: HashMap<WindowId, Configure>,
    /// Windows asked for and not answered yet.
    waiting: HashSet<WindowId>,
    windows: HashMap<WindowId, SurfaceId>,
    surfaces: HashMap<SurfaceId, WindowId>,
}

impl Wayland {
    fn new(
        inbox: Inbox,
        floor: FloorSender,
        pointer: Rc<PointerState>,
        store: Rc<RefCell<Store>>,
    ) -> Self {
        Wayland {
            inbox,
            floor,
            pointer,
            store,
            sent: Vec::new(),
            configured: HashMap::new(),
            waiting: HashSet::new(),
            windows: HashMap::new(),
            surfaces: HashMap::new(),
        }
    }

    fn send(&mut self, out: &mut Outbox, request: Request, sent: Sent) {
        self.sent.push(sent);
        out.send(request);
    }

    fn forget(&mut self, surface: SurfaceId) -> Option<WindowId> {
        let window = self.surfaces.remove(&surface)?;
        self.windows.remove(&window);
        self.configured.remove(&window);
        Some(window)
    }
}

impl Client for Wayland {
    fn start(&mut self, _out: &mut Outbox) {}

    fn poll(&mut self, out: &mut Outbox) {
        loop {
            // A message about a window still being opened waits for the
            // desktop's answer (it comes before the next poll).
            let next = {
                let inbox = self.inbox.borrow();
                match inbox.front() {
                    None => return,
                    Some(
                        FromFloor::Retitled { window, .. }
                        | FromFloor::AppId { window, .. }
                        | FromFloor::Attention(window)
                        | FromFloor::Fullscreen { window, .. }
                        | FromFloor::AskSize { window, .. }
                        | FromFloor::Closed(window),
                    ) if self.waiting.contains(window) => {
                        return;
                    }
                    Some(_) => {}
                }
                drop(inbox);
                self.inbox.borrow_mut().pop_front()
            };
            let Some(message) = next else {
                return;
            };
            match message {
                FromFloor::Opened {
                    window,
                    title,
                    app_id,
                    size,
                    ..
                } => {
                    if self.windows.contains_key(&window) {
                        continue;
                    }
                    self.waiting.insert(window);
                    #[allow(clippy::cast_precision_loss)]
                    let size = Size::new(size.0 as f32, size.1 as f32 + TITLE_BAR);
                    let request = Request::OpenWindow {
                        title: fit(title),
                        app_id: fit(app_id),
                        size,
                    };
                    self.send(out, request, Sent::Open(window));
                    // One window per round, so answers match.
                    return;
                }
                FromFloor::Retitled { window, title } => {
                    if let Some(&surface) = self.windows.get(&window) {
                        let title = fit(title);
                        self.send(out, Request::SetTitle { surface, title }, Sent::Other);
                    }
                }
                FromFloor::AppId { window, app_id } => {
                    if let Some(&surface) = self.windows.get(&window) {
                        let app_id = fit(app_id);
                        self.send(out, Request::SetAppId { surface, app_id }, Sent::Other);
                    }
                }
                FromFloor::Attention(window) => {
                    if let Some(&surface) = self.windows.get(&window) {
                        self.send(out, Request::AskAttention(surface), Sent::Other);
                    }
                }
                FromFloor::Fullscreen { window, fullscreen } => {
                    if let Some(&surface) = self.windows.get(&window) {
                        let request = Request::SetFullscreen {
                            surface,
                            fullscreen,
                        };
                        self.send(out, request, Sent::Fullscreen(window, fullscreen));
                    }
                }
                FromFloor::Closed(window) => {
                    if let Some(surface) = self.windows.get(&window).copied() {
                        self.forget(surface);
                        self.send(out, Request::Destroy(surface), Sent::Other);
                    }
                }
                FromFloor::AskSize { window, size } => {
                    // The content's size; the desk's rect has the title bar.
                    if let Some(&surface) = self.windows.get(&window) {
                        #[allow(clippy::cast_precision_loss)]
                        let size = Size::new(size.0 as f32, size.1 as f32 + TITLE_BAR);
                        self.send(out, Request::AskSize { surface, size }, Sent::Other);
                    }
                }
                FromFloor::Picture { .. }
                | FromFloor::Frame { .. }
                | FromFloor::Buffer { .. }
                | FromFloor::Forget(_)
                | FromFloor::Pointer { .. }
                | FromFloor::Overlay { .. }
                | FromFloor::Layer { .. }
                | FromFloor::InputMethodPopup { .. }
                | FromFloor::DndIcon { .. }
                | FromFloor::Xwayland(_)
                | FromFloor::Disconnected(_)
                | FromFloor::Stopped(_) => {}
            }
        }
    }

    fn answered(&mut self, answers: &[Result<Reply, Refused>]) {
        for (sent, answer) in std::mem::take(&mut self.sent).into_iter().zip(answers) {
            let window = match sent {
                Sent::Open(window) => window,
                // The app must be answered: when nothing changes (refused,
                // or the state it has) it is told its state again; a
                // change is told by the desktop's configure.
                Sent::Fullscreen(window, want) => {
                    if let Some(&c) = self.configured.get(&window)
                        && (answer.is_err() || c.fullscreen == want)
                    {
                        configure(&self.floor, window, c);
                    }
                    continue;
                }
                Sent::Other => continue,
            };
            self.waiting.remove(&window);
            match answer {
                Ok(Reply::Opened(surface)) => {
                    self.windows.insert(window, *surface);
                    self.surfaces.insert(*surface, window);
                    self.store.borrow_mut().link(window, *surface);
                }
                // Refused (too many windows, or no room for a tile): the
                // app is asked to close it.
                _ => self.floor.send(ToFloor::Close(window)),
            }
        }
    }

    fn event(&mut self, event: ClientEvent, _out: &mut Outbox) {
        match event {
            ClientEvent::Opened(_) => {}
            ClientEvent::CloseRequested(surface) => {
                if let Some(&window) = self.surfaces.get(&surface) {
                    self.floor.send(ToFloor::Close(window));
                }
            }
            ClientEvent::Closed(surface) => {
                // Gone without the app closing it (forced): ask it to.
                if let Some(window) = self.forget(surface) {
                    self.floor.send(ToFloor::Close(window));
                }
            }
            ClientEvent::Configure(surface, c) => {
                if let Some(&window) = self.surfaces.get(&surface) {
                    self.configured.insert(window, c);
                    configure(&self.floor, window, c);
                }
            }
        }
    }

    fn content(&mut self, surface: SurfaceId, _theme: &Theme) -> Element {
        let Some(&window) = self.surfaces.get(&surface) else {
            return div().w_full().h_full();
        };
        let size = self.store.borrow().size(window);
        content(window, size, &self.pointer, &self.floor)
    }

    fn overlay(&mut self, key: u64, _theme: &Theme) -> Element {
        // An overlay is a Floor window too: drawn and given the pointer
        // as a window's content is.
        let window = WindowId(key);
        let size = self.store.borrow().size(window);
        content(window, size, &self.pointer, &self.floor)
    }

    fn key(&mut self, surface: SurfaceId, key: &KeyEvent) -> bool {
        if !self.surfaces.contains_key(&surface) {
            return false;
        }
        let Some(code) = key.scancode else {
            return false;
        };
        // The client repeats held keys itself.
        if !key.repeat {
            self.floor.send(ToFloor::Key {
                code,
                pressed: key.pressed,
                mods: mods(key.modifiers),
            });
        }
        true
    }

    fn pointer_moved(&mut self, before: bool) {
        self.pointer.moved(before);
    }

    fn pointer_position(&mut self, x: f32, y: f32) {
        if x.is_finite() && y.is_finite() {
            self.floor.send(ToFloor::PointerPosition {
                x: f64::from(x),
                y: f64::from(y),
            });
        }
    }

    fn pointer_left(&mut self) {
        self.pointer.left();
    }

    fn grab(&mut self, _surface: SurfaceId, event: &GrabEvent) {
        match event {
            GrabEvent::Motion(m) if self.pointer.held.get().is_some() => {
                let (dx, dy) = (f64::from(m.delta.x), f64::from(m.delta.y));
                // winit's raw motion on Linux is before acceleration.
                self.floor.send(ToFloor::RelativeMotion {
                    dx,
                    dy,
                    unaccelerated: Some((dx, dy)),
                });
            }
            GrabEvent::Motion(_) => {}
            // Live's window lost the focus and its host let the pointer
            // go: for the Floor the pointer left, which ends the
            // constraint.
            GrabEvent::Ended => {
                if self.pointer.held.take().is_some() {
                    self.pointer.inside.set(None);
                    self.floor.send(ToFloor::PointerLeave);
                }
            }
        }
    }
}

/// Tell the Floor how `window` is shown.
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn configure(floor: &FloorSender, window: WindowId, c: Configure) {
    let side = |v: f32| v.round().clamp(1.0, 32_768.0) as u32;
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let position = (c.position.x.round() as i32, c.position.y.round() as i32);
    floor.send(ToFloor::Position {
        window,
        x: position.0,
        y: position.1,
    });
    floor.send(ToFloor::Configure {
        window,
        size: (side(c.size.width), side(c.size.height)),
        activated: c.focused,
        maximized: c.filled,
        tiled: if c.tiled {
            Edges::ALL
        } else {
            Edges::default()
        },
        resizing: c.resizing,
        fullscreen: c.fullscreen,
    });
    floor.send(ToFloor::KeyboardFocus {
        window,
        focused: c.focused,
    });
}

/// The window's content: its picture, taking the pointer. The picture is
/// shown at its own size (`size`, logical pixels) from the top left,
/// never stretched: while the window is resized faster than the app
/// draws, its last picture stays sharp and the rest of the content is
/// empty, or the picture is cut off at the frame.
fn content(
    window: WindowId,
    size: Option<(u32, u32)>,
    pointer: &Rc<PointerState>,
    floor: &FloorSender,
) -> Element {
    /// Where `ev` is in the content.
    fn positions(ev: &PointerEvent, cx: &EventCx<'_>) -> ((f32, f32), (f32, f32)) {
        let p = cx.layout_position(ev.position);
        let b = cx.bounds();
        ((p.x - b.x, p.y - b.y), (p.x, p.y))
    }
    let (moved, pressed, released, scrolled) = (
        pointer.clone(),
        (pointer.clone(), floor.clone()),
        (pointer.clone(), floor.clone()),
        (pointer.clone(), floor.clone()),
    );
    #[allow(clippy::cast_precision_loss)]
    let picture = match size {
        Some((w, h)) => div().absolute(livspeil_ui_layout::Rect::new(0.0, 0.0, w as f32, h as f32)),
        // Nothing drawn yet: the placeholder fills the content.
        None => div().w_full().h_full(),
    };
    let picture = picture
        .key("picture")
        .surface(livspeil_ui_core::SurfaceId(window.0));
    div()
        .key("wayland")
        .name("wayland")
        .w_full()
        .h_full()
        .clip()
        .child(picture)
        .on_pointer_move(move |ev, cx| {
            let ((x, y), (global_x, global_y)) = positions(ev, cx);
            moved.at(window, x, y, global_x, global_y, ev.modifiers);
        })
        .on_pointer_down(move |ev, cx| {
            let ((x, y), (global_x, global_y)) = positions(ev, cx);
            let (pointer, floor) = &pressed;
            pointer.at(window, x, y, global_x, global_y, ev.modifiers);
            if let PointerKind::Down(b) = ev.kind
                && let Some(button) = button_code(b)
            {
                floor.send(ToFloor::PointerButton {
                    button,
                    pressed: true,
                });
            }
        })
        .on_pointer_up(move |ev, cx| {
            let ((x, y), (global_x, global_y)) = positions(ev, cx);
            let (pointer, floor) = &released;
            pointer.at(window, x, y, global_x, global_y, ev.modifiers);
            if let PointerKind::Up(b) = ev.kind
                && let Some(button) = button_code(b)
            {
                floor.send(ToFloor::PointerButton {
                    button,
                    pressed: false,
                });
            }
        })
        .on_scroll(move |ev, cx| {
            let ((x, y), (global_x, global_y)) = positions(ev, cx);
            let (pointer, floor) = &scrolled;
            pointer.at(window, x, y, global_x, global_y, ev.modifiers);
            if let PointerKind::Scroll(delta) = ev.kind {
                floor.send(axis(delta));
            }
        })
}

/// A scroll as the Floor takes it: Wayland's axes grow right and down,
/// the host's the other way.
#[allow(clippy::cast_possible_truncation)]
fn axis(delta: ScrollDelta) -> ToFloor {
    match delta {
        ScrollDelta::Lines(v) => {
            let (sx, sy) = (-f64::from(v.x), -f64::from(v.y));
            ToFloor::PointerAxis {
                x: sx * WHEEL_STEP,
                y: sy * WHEEL_STEP,
                steps: Some(((sx * 120.0).round() as i32, (sy * 120.0).round() as i32)),
            }
        }
        ScrollDelta::Pixels(v) => ToFloor::PointerAxis {
            x: -f64::from(v.x),
            y: -f64::from(v.y),
            steps: None,
        },
    }
}

#[cfg(test)]
mod tests {
    use std::ffi::OsStr;
    use std::process::Command;
    use std::time::{Duration, Instant};

    use super::{Children, shell_command};
    use livspeil_floor::common::configure_client_environment;

    fn env(command: &Command, name: &str) -> Option<String> {
        command
            .get_envs()
            .find(|(key, _)| *key == OsStr::new(name))
            .and_then(|(_, value)| value)
            .map(|value| value.to_string_lossy().into_owned())
    }

    #[test]
    fn client_environment_isolates_outer_display_and_session_identity() {
        let mut command = Command::new("true");
        command
            .env("DISPLAY", ":99")
            .env("WAYLAND_SOCKET", "outer.sock")
            .env("XDG_SESSION_TYPE", "x11");

        configure_client_environment(&mut command, "wayland-42", None);

        assert_eq!(
            env(&command, "WAYLAND_DISPLAY").as_deref(),
            Some("wayland-42")
        );
        assert_eq!(
            env(&command, "XDG_SESSION_TYPE").as_deref(),
            Some("wayland")
        );
        assert_eq!(
            env(&command, "XDG_CURRENT_DESKTOP").as_deref(),
            Some("Livspeil")
        );
        assert_eq!(
            env(&command, "XDG_SESSION_DESKTOP").as_deref(),
            Some("livspeil")
        );
        assert_eq!(env(&command, "WAYLAND_SOCKET"), None);
        assert_eq!(env(&command, "DISPLAY"), None);

        configure_client_environment(&mut command, "wayland-42", Some(7));
        assert_eq!(env(&command, "DISPLAY").as_deref(), Some(":7"));
    }

    #[test]
    fn shell_command_keeps_a_leading_dash_in_the_script() {
        let command = shell_command("--not-a-shell-option");
        let args: Vec<_> = command.get_args().collect();
        assert_eq!(
            args,
            [
                OsStr::new("-c"),
                OsStr::new("--"),
                OsStr::new("--not-a-shell-option")
            ]
        );
    }

    #[test]
    fn shell_launches_reap_finished_children_before_storing_more() {
        let mut children = Children::default();
        children.spawn("exit 0", "wayland-42").unwrap();

        let deadline = Instant::now() + Duration::from_secs(1);
        while !matches!(children.0.borrow_mut().0[0].try_wait(), Ok(Some(_))) {
            assert!(Instant::now() < deadline, "shell child did not exit");
            std::thread::yield_now();
        }

        children.spawn("sleep 1", "wayland-42").unwrap();
        assert_eq!(children.0.borrow().0.len(), 1);
    }
}
