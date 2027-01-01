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
//! move of the pointer, free or confined, takes its relative motion along
//! ([`MouseMove`]), and only a locked pointer's raw motion goes alone: X11
//! games under XWayland read their raw mouse input from it. Live's own keys
//! work as ever meanwhile.
//!
//! Pictures do not go through the desktop: each committed buffer is put
//! in a [`Store`] that [`Pictures`], the host's [`SurfaceSource`], uploads
//! to a texture when a frame shows the window; that frame is the window's
//! "frame done", so clients draw in step with Live's frames.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet, VecDeque};
use std::rc::Rc;
use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::{Duration, Instant};

use livspeil_desk::{
    ClientId, Launch, MenuPlace, Refused, Reply, Request, Size, SurfaceId, limits,
};
use livspeil_floor::{
    common::configure_client_environment,
    open_files::{program_command, shell_command},
    server::{
        ClientKey, Constraint, Edges, FloorSender, FromFloor, LayerSurfaceKind, Mods, RelativeMove,
        Server, ServerError, ServerOptions, ToFloor, WindowId, XwaylandDown,
    },
};
use livspeil_ui_core::{
    App, Element, EventCx, GrabEvent, KeyEvent, Model, Modifiers, MouseButton, PointerEvent,
    PointerGrab, PointerKind, RawMotion, ScrollDelta, div,
};
use livspeil_ui_theme::Theme;

use crate::client::{Client, ClientEvent, Configure, Outbox};
use crate::frame::bar_height;

use crate::live::{Live, OverlayLayer, Popup, PopupOver};
use crate::log_text::command_for_log;
use crate::no_room::no_room_notice;

use crate::floor_report::{FloorAnswer, FloorReport};
pub use crate::pictures::{
    Counts, MemoryFault, Pictures, PicturesReport, Store, Withheld, WithheldCounts,
};
pub use livspeil_floor::server;

/// The style of a Wayland client's window: Live draws its bar (until the
/// Client style, A136).
const STYLE: livspeil_desk::WindowStyle = livspeil_desk::WindowStyle::Framed;

/// Programs started for the nested desktop (clones share them). They end with
/// it, asked first ([`Nested`]'s drop).
#[derive(Clone, Debug, Default)]
pub struct Children(Rc<RefCell<Running>>);

/// The X display owned by this nested compositor, once XWayland is ready.
pub type XDisplay = Rc<Cell<Option<u32>>>;

#[derive(Clone, Debug)]
pub(crate) struct LaunchGate(Rc<RefCell<LaunchGateState>>);

/// How long a launch waits for XWayland's display before it starts
/// without one. XWayland is ready in well under a second, and its first
/// restart waits 0.5 s: three seconds covers both with room for a loaded
/// machine. Past that X11 is struggling (the Floor's own limits run to a
/// minute), and a person who launched something must see it start: a
/// Wayland app loses nothing, an X11 one fails as it would with no X11.
const LAUNCH_WAIT: Duration = Duration::from_secs(3);

#[derive(Debug)]
struct LaunchGateState {
    socket: String,
    children: Children,
    pending: Vec<Vec<String>>,
    /// When the oldest pending launch was asked for.
    waiting_since: Option<Instant>,
    /// The wait ran out: until XWayland says again, launches start at once
    /// without a display.
    overdue: bool,
    resolved: bool,
    display: Option<u32>,
}

impl LaunchGate {
    fn new(socket: String, children: Children) -> Self {
        Self(Rc::new(RefCell::new(LaunchGateState {
            socket,
            children,
            pending: Vec::new(),
            waiting_since: None,
            overdue: false,
            resolved: false,
            display: None,
        })))
    }

    fn launch(&self, argv: &[String]) -> std::io::Result<()> {
        let mut state = self.0.borrow_mut();
        if !state.resolved && !state.overdue {
            state.waiting_since.get_or_insert_with(Instant::now);
            state.pending.push(argv.to_vec());
            return Ok(());
        }
        let socket = state.socket.clone();
        let display = state.display;
        state
            .children
            .spawn_args_with_display(argv, &socket, display)
    }

    /// XWayland is starting again (A78): launches wait for the new
    /// display, as at the session's start (the wait is bounded by the
    /// Floor's restart wait and start limit, after which it says).
    pub(crate) fn unresolve(&self) {
        let mut state = self.0.borrow_mut();
        state.resolved = false;
        state.overdue = false;
        state.display = None;
    }

    /// Start the launches that waited longer than [`LAUNCH_WAIT`], without
    /// a display (logged once per wait). Called from the pump.
    pub(crate) fn release_overdue(&self, now: Instant) {
        let overdue = {
            let state = self.0.borrow();
            !state.resolved
                && state
                    .waiting_since
                    .is_some_and(|since| now.saturating_duration_since(since) >= LAUNCH_WAIT)
        };
        if overdue {
            tracing::warn!(
                waited = ?LAUNCH_WAIT,
                "XWayland is not ready; launching without DISPLAY"
            );
            self.start_pending(None);
            self.0.borrow_mut().overdue = true;
        }
    }

    pub(crate) fn resolve(&self, display: Option<u32>) {
        {
            let mut state = self.0.borrow_mut();
            state.resolved = true;
            state.overdue = false;
            state.display = display;
        }
        self.start_pending(display);
    }

    /// Start every pending launch with `display`.
    fn start_pending(&self, display: Option<u32>) {
        let (socket, children, pending) = {
            let mut state = self.0.borrow_mut();
            state.waiting_since = None;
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

/// How long the programs still running when the desktop ends have to stop
/// after they are asked: long enough to save what they hold, short enough that
/// one that hangs does not keep the person from leaving.
const STOP_WAIT: Duration = Duration::from_secs(5);

/// The programs started, each a process group of its own under the process that
/// was started: a wrapper or a launcher may end long before the app it started.
/// That process is reaped only once its group has ended, which keeps the group's
/// number from being given to another.
#[derive(Debug, Default)]
struct Running(Vec<std::process::Child>);

/// The process groups with a member that still runs (is not a zombie), as
/// `/proc` has them; `None` when it cannot be read.
fn running_groups() -> Option<HashSet<u32>> {
    let processes = std::fs::read_dir("/proc").ok()?;
    let group = |process: std::fs::DirEntry| {
        let name = process.file_name();
        if !name.to_str()?.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        // "pid (name) state parent group ...", and the name may hold anything.
        let stat = std::fs::read_to_string(process.path().join("stat")).ok()?;
        let mut fields = stat.rsplit_once(')')?.1.split_ascii_whitespace();
        let ended = matches!(fields.next()?, "Z" | "X");
        let group = fields.nth(1)?.parse().ok()?;
        (!ended).then_some(group)
    };
    Some(processes.flatten().filter_map(group).collect())
}

impl Running {
    /// Let go of the programs that have ended, so that repeated launches do not
    /// accumulate zombies.
    fn reap_finished(&mut self) {
        let running = running_groups();
        self.0.retain_mut(|child| match &running {
            Some(groups) if groups.contains(&child.id()) => true,
            // Its group has ended, itself included: this does not wait.
            Some(_) => child.wait().is_err(),
            None => !matches!(child.try_wait(), Ok(Some(_))),
        });
    }

    /// Start `command` in a process group of its own, so that what it starts
    /// is asked to stop with it. It reads nothing: a group in the background
    /// that reads the console is stopped by the kernel.
    fn start(&mut self, mut command: std::process::Command) -> std::io::Result<()> {
        use std::os::unix::process::CommandExt as _;
        let child = command
            .stdin(std::process::Stdio::null())
            .process_group(0)
            .spawn()?;
        self.reap_finished();
        self.0.push(child);
        Ok(())
    }

    /// Send `signal` to every program still running and what it started.
    fn signal(&self, signal: rustix::process::Signal) {
        for child in &self.0 {
            let group = rustix::process::Pid::from_child(child);
            if let Err(error) = rustix::process::kill_process_group(group, signal) {
                tracing::debug!(pid = child.id(), %error, "cannot signal a program");
            }
        }
    }

    /// Ask every program to stop, and kill what still runs after `wait`.
    fn end(&mut self, wait: Duration) {
        self.reap_finished();
        if self.0.is_empty() {
            return;
        }
        let (asked, start) = (self.0.len(), Instant::now());
        self.signal(rustix::process::Signal::TERM);
        // One that is stopped (Ctrl+Z) hears it only once it goes on.
        self.signal(rustix::process::Signal::CONT);
        while !self.0.is_empty() && start.elapsed() < wait {
            std::thread::sleep(Duration::from_millis(10));
            self.reap_finished();
        }
        let killed = self.0.len();
        self.signal(rustix::process::Signal::KILL);
        for mut child in self.0.drain(..) {
            let _ = child.wait();
        }
        tracing::info!(asked, killed, waited = ?start.elapsed(), "the desktop's programs ended");
    }
}

/// For programs of no desktop: nothing is left running.
impl Drop for Running {
    fn drop(&mut self) {
        self.end(STOP_WAIT);
    }
}

impl Children {
    /// Ask every program to stop while its display still answers, and wait for
    /// them; what still runs after a few seconds is killed.
    pub fn end(&self) {
        self.0.borrow_mut().end(STOP_WAIT);
    }

    /// Start `cmd` through `sh -c` as a client of the socket `socket`:
    /// `WAYLAND_DISPLAY` is set to it, and the parent's display
    /// (`WAYLAND_SOCKET`, the outer `DISPLAY` for X11) is removed so the
    /// program cannot open on the desktop Live runs in. Standard desktop
    /// identity variables describe the client environment as Wayland. It
    /// runs with the open-files limit the session started with
    /// ([`livspeil_floor::open_files`]).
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
        self.0.borrow_mut().start(command)
    }

    /// Start the program `argv[0]` with the arguments after it, never read
    /// by a shell, as a client of the socket `socket`, as [`Children::spawn`]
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
        let mut command = program_command(program)?;
        command.args(args);
        configure_client_environment(&mut command, socket, display);
        self.0.borrow_mut().start(command)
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
    /// The programs started for it.
    children: Children,
    server: Server,
    rx: Receiver<FromFloor>,
    live: Model<Live>,
    /// The shell, to hear of the menus of its apps.
    shell: Option<livspeil_shell::Shell>,
    routes: HashMap<ClientKey, Route>,
    owners: HashMap<WindowId, ClientKey>,
    /// Windows shown as desk overlays, not as windows (popups, X11 override-redirect
    /// menus, layer-shell surfaces, input-method popups and drag icons), by
    /// window: their Floor client and Live route. They differ only in the
    /// layer they are drawn in.
    overlays: HashMap<WindowId, (ClientKey, ClientId)>,
    store: Rc<RefCell<Store>>,
    /// The Floor's latest answer to the Debug mode ([`Nested::floor_report`]).
    floor_answer: Rc<RefCell<FloorAnswer>>,
    pointer: Rc<PointerState>,
    keys: Rc<KeysDown>,
    xdisplay: XDisplay,
    output: (i32, i32),
    scale: f32,
    /// Whether the physical session has withdrawn the nested protocol seat.
    /// Frames still arrive and wait in the store until the host draws.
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
/// ([`Nested::start_when_ready`]), and have Live start apps as clients
/// too (with XWayland's `DISPLAY` once it runs).
/// Nested and session Live both run through this. Returns the server
/// (pump it on wake, give its [`Nested::pictures`] to the renderer) and
/// the programs started.
///
/// # Errors
/// When the server cannot start, or has no socket.
pub fn serve(
    app: &mut App,
    mounted: crate::Mounted,
    options: ServerOptions,
    spawn: &[String],
    wake: impl Fn() + Send + Sync + 'static,
) -> Result<Nested, String> {
    let mut nested = Nested::start(app, mounted.live, options, wake)
        .map_err(|e| format!("cannot start the Wayland server: {e}"))?;
    let socket = nested
        .socket_name()
        .ok_or("the Wayland server has no socket")?
        .to_owned();
    println!("WAYLAND_DISPLAY={socket}");
    nested.shell = Some(mounted.shell);
    let children = nested.children.clone();
    nested.start_when_ready(spawn.to_vec(), children.clone());
    let gate = LaunchGate::new(socket, children);
    nested.set_launch_gate(gate.clone());
    mounted
        .live
        .update(app, |l, _| l.start_apps_with(move |argv| gate.launch(argv)));
    let pictures = Rc::new(PicturesReport::new(nested.store()));
    mounted.modes.add("Pictures", pictures.clone());
    mounted.modes.set_locator(pictures);
    if let Some(ring) = crate::log_ring::LogRing::installed() {
        mounted
            .modes
            .add("Log", Rc::new(crate::log_ring::LogReport(ring.clone())));
        mounted.modes.on_debug(move |open| ring.set_detail(open));
    }
    mounted.modes.add("Floor", Rc::new(nested.floor_report()));
    Ok(nested)
}

/// The programs end before the Floor does, however the desktop ends: asked while
/// their display still answers, they can save and close in order. A program
/// whose display goes first is cut off instead.
impl Drop for Nested {
    fn drop(&mut self) {
        self.children.end();
    }
}

impl Nested {
    /// The programs started for it.
    #[must_use]
    pub fn children(&self) -> Children {
        self.children.clone()
    }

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
            children: Children::default(),
            server,
            rx,
            live,
            shell: None,
            routes: HashMap::new(),
            owners: HashMap::new(),
            overlays: HashMap::new(),
            store: Rc::new(RefCell::new(Store::with_xwayland(
                floor.clone(),
                options.xwayland,
            ))),
            floor_answer: Rc::default(),
            pointer: Rc::new(PointerState::new(floor.clone())),
            keys: Rc::new(KeysDown::new(floor)),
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

    /// Where a host says which move of the mouse it dispatches.
    pub(crate) fn mouse(&self) -> MouseMove {
        self.pointer.mouse.clone()
    }

    /// Where pictures wait for the host; give it [`Pictures`] over it.
    #[must_use]
    pub fn pictures(&self) -> Pictures {
        Pictures::new(self.store.clone())
    }

    /// The Floor's report for the Debug mode.
    #[must_use]
    pub fn floor_report(&self) -> FloorReport {
        FloorReport::new(self.server.sender(), self.floor_answer.clone())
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
    pub fn set_paused(&mut self, paused: bool) {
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

    /// Read every message the Floor sent and carry it out. A Floor says
    /// [`FromFloor::Stopped`] before its thread ends; one whose channel closed
    /// without it stopped too.
    pub fn pump(&mut self, app: &mut App) {
        loop {
            match self.rx.try_recv() {
                Ok(message) => self.handle(app, message),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    if !self.stopped {
                        self.handle(app, FromFloor::Stopped("its thread ended".to_owned()));
                    }
                    break;
                }
            }
        }
        if let Some(shell) = self.shell {
            shell.hear_app_menus(app);
        }
        self.store.borrow().release_overdue_launches(Instant::now());
        let live = self.live.read(app);
        let output = live.desktop().output();
        // Clients draw at the desktop's scale: the emulated one in the
        // Debug mode.
        let scale = live.screen(app.viewport(), app.scale_factor()).1;
        self.sync_output(area_size(output), scale);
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
            FromFloor::Frame { window, frame } => self.frame(app, window, frame),
            FromFloor::Content { window, kind } => {
                self.store.borrow_mut().set_content(window, kind)
            }
            FromFloor::Opened {
                window,
                client,
                new_app,
                ..
            } => {
                self.owners.insert(window, client);
                // A client's connection is its first launch; a new app
                // behind a client already here (an X11 app) is another.
                let launch = new_app && self.routes.get(&client).is_some_and(|r| r.id.is_some());
                let Some(id) = self.route(app, client) else {
                    // Refused (too many apps): it is asked to go.
                    self.server.send(ToFloor::Close(window));
                    return;
                };
                if launch {
                    self.live.update(app, |l, _| l.launched(id));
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
                self.show_overlay(app, window, client, (x, y, size), OverlayLayer::External);
            }
            FromFloor::Popup {
                window,
                client,
                over,
                x,
                y,
                size,
            } => {
                if !self.show_popup(app, window, client, over, (x, y, size)) {
                    self.server.send(ToFloor::Close(window));
                }
            }
            FromFloor::Layer {
                window,
                client,
                layer,
                x,
                y,
                size,
            } => {
                let layer = overlay_layer(layer);
                if !self.show_overlay(app, window, client, (x, y, size), layer) {
                    self.server.send(ToFloor::Close(window));
                }
            }
            FromFloor::InputMethodPopup {
                window,
                client,
                x,
                y,
                size,
            } => {
                let place = (x, y, size);
                if !self.show_overlay(app, window, client, place, OverlayLayer::InputMethod) {
                    tracing::warn!(?window, ?client, "cannot route input-method popup");
                }
            }
            FromFloor::DndIcon {
                window,
                client,
                x,
                y,
                size,
            } => {
                let place = (x, y, size);
                if !self.show_overlay(app, window, client, place, OverlayLayer::DragIcon) {
                    tracing::warn!(?window, ?client, "cannot route drag icon");
                }
            }
            FromFloor::Inspection(answer) => self.floor_answer.borrow_mut().answered(answer),
            FromFloor::Forget(id) => self.store.borrow_mut().forget(id),
            FromFloor::NoRoom {
                memory,
                title,
                app_id,
                of_app,
                ..
            } => self.live.update(app, |l, cx| {
                cx.notify();
                l.notify(no_room_notice(memory, &title, &app_id, of_app));
            }),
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
            | FromFloor::Menu { window, .. }
            | FromFloor::Fullscreen { window, .. }
            | FromFloor::Minimized { window, .. }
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
            FromFloor::Xwayland(result) => match result {
                // A new server's number replaces the old one (A78).
                Ok(display) => {
                    self.xdisplay.set(Some(display));
                    self.store.borrow_mut().xwayland_ready(Some(display));
                }
                // Launches wait for the new server. The published DISPLAY
                // stays until a new one replaces it (usually the same
                // number), so it is published once per new display.
                Err(down @ XwaylandDown::Restarting { .. }) => {
                    tracing::warn!(reason = %down, "XWayland starts again");
                    self.store.borrow_mut().xwayland_restarting();
                }
                // None for the session: programs start without a DISPLAY.
                Err(down) => {
                    tracing::warn!(reason = %down, "no XWayland");
                    self.xdisplay.set(None);
                    self.store.borrow_mut().xwayland_ready(None);
                }
            },
            FromFloor::Closed(window) => self.closed(app, window, message),
            FromFloor::Disconnected(client) => {
                self.owners.retain(|_, c| *c != client);
                // Disconnecting the route removes all of its overlays from
                // the desk.
                self.overlays.retain(|_, (c, _)| *c != client);
                if let Some(Route { id: Some(id), .. }) = self.routes.remove(&client) {
                    self.live.update(app, |l, cx| {
                        cx.notify();
                        l.disconnect(id);
                    });
                }
                if self.routes.values().all(|route| route.id.is_none()) {
                    self.keys.release_all();
                    self.pointer.release_all();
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

    /// A frame of `window` arrived: it waits in the store for the host's
    /// next frame (while the session is paused too, so Live holds every part
    /// a later frame keeps), and a window whose size changed is laid out
    /// again.
    fn frame(
        &mut self,
        app: &mut App,
        window: WindowId,
        frame: livspeil_floor::server::SurfaceFrame,
    ) {
        let resized = self.store.borrow_mut().set_frame(window, frame);
        let surface = self.store.borrow().surface(window);
        if let (true, Some(surface)) = (resized, surface) {
            self.live.update(app, |l, cx| {
                l.redraw(surface);
                cx.notify();
            });
            // A size change changes the UI scene's geometry. Keep it on the
            // normal UI-frame path even though the new client content also
            // arrived with this commit.
            app.request_frame();
        }
        // A content commit is an output wake, not a request to rebuild the
        // desktop scene. The session host can consume this with its retained
        // frame when layout and policy are otherwise unchanged.
        app.request_picture_frame();
    }

    /// `window` closed: its pictures go, and the desk drops its overlay or
    /// tells its desktop client (`message`).
    fn closed(&mut self, app: &mut App, window: WindowId, message: FromFloor) {
        self.store.borrow_mut().remove(window);
        self.pointer.closed(window);
        // The desktop may otherwise be visually unchanged (in particular
        // when this was the last client window). A frame gives the host's
        // surface source a chance to run its maintenance hook and release
        // closed-window state.
        app.request_frame();
        if let Some((_, id)) = self.overlays.remove(&window) {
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

    /// Show Floor window `window` of `client` as a desk overlay in
    /// `layer`, at `x`, `y` and `size` on the output. Returns false when the
    /// client cannot be routed (the desktop refused it).
    fn show_overlay(
        &mut self,
        app: &mut App,
        window: WindowId,
        client: ClientKey,
        (x, y, size): (i32, i32, (u32, u32)),
        layer: OverlayLayer,
    ) -> bool {
        let Some(id) = self.route(app, client) else {
            return false;
        };
        self.overlays.insert(window, (client, id));
        #[allow(clippy::cast_precision_loss)]
        let rect = livspeil_desk::Rect::new(x as f32, y as f32, size.0 as f32, size.1 as f32);
        self.live.update(app, |l, cx| {
            l.set_layer_overlay(id, window.0, rect, layer);
            cx.notify();
        });
        app.request_frame();
        true
    }

    /// Show Floor window `window` of `client` as a popup of its window `over`,
    /// from whose content it is at `x`, `y`. Returns false when that is not
    /// shown (the desktop refused it).
    fn show_popup(
        &mut self,
        app: &mut App,
        window: WindowId,
        client: ClientKey,
        over: WindowId,
        (x, y, size): (i32, i32, (u32, u32)),
    ) -> bool {
        let surface = self.store.borrow().surface(over).map(PopupOver::Window);
        let overlay = || {
            let shown = self.overlays.contains_key(&over);
            shown.then_some(PopupOver::Overlay(over.0))
        };
        let (Some(over), Some(id)) = (surface.or_else(overlay), self.route(app, client)) else {
            return false;
        };
        self.overlays.insert(window, (client, id));
        #[allow(clippy::cast_precision_loss)]
        let rect = livspeil_desk::Rect::new(x as f32, y as f32, size.0 as f32, size.1 as f32);
        self.live.update(app, |l, cx| {
            l.set_popup(Popup {
                client: id,
                key: window.0,
                over,
                rect,
            });
            cx.notify();
        });
        app.request_frame();
        true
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
                self.keys.clone(),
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

/// The move of the mouse being dispatched to the desktop, shared by the
/// host that dispatches it and the windows' contents: the window that the
/// pointer is over sends it with the pointer's new place.
#[derive(Clone, Debug, Default)]
pub(crate) struct MouseMove(Rc<Cell<Option<RelativeMove>>>);

impl MouseMove {
    /// Run `dispatch` for a move of the mouse `by`. What no window took is
    /// sent alone, for the app that has the pointer (the Floor drops it
    /// over Live's own parts).
    pub(crate) fn dispatch(
        &self,
        floor: &FloorSender,
        by: Option<RelativeMove>,
        dispatch: impl FnOnce(),
    ) {
        self.0.set(by);
        dispatch();
        if let Some(by) = self.0.take() {
            floor.send(ToFloor::RelativeMotion(by));
        }
    }
}

/// The keys the Floor was told are down, by evdev code, shared by the adapters
/// (there is one keyboard): it hears of each that it is up again, whichever
/// window that finds with the keyboard.
#[derive(Debug)]
struct KeysDown {
    floor: FloorSender,
    down: RefCell<Vec<u32>>,
}

impl KeysDown {
    fn new(floor: FloorSender) -> Self {
        KeysDown {
            floor,
            down: RefCell::default(),
        }
    }

    fn pressed(&self, code: u32, held: Modifiers) {
        let mut down = self.down.borrow_mut();
        if !down.contains(&code) {
            down.push(code);
        }
        self.tell(code, true, held);
    }

    /// `code` was let go; one that no app was told of is Live's own business.
    fn released(&self, code: u32, held: Modifiers) {
        let mut down = self.down.borrow_mut();
        if let Some(at) = down.iter().position(|&other| other == code) {
            down.swap_remove(at);
            self.tell(code, false, held);
        }
    }

    /// No client is left to tell of a key let go, and the next one to come
    /// must not find it down.
    fn release_all(&self) {
        for code in self.down.take() {
            self.tell(code, false, Modifiers::NONE);
        }
    }

    fn tell(&self, code: u32, pressed: bool, held: Modifiers) {
        self.floor.send(ToFloor::Key {
            code,
            pressed,
            mods: mods(held),
        });
    }
}

/// Which window the pointer is in, shared by the adapters (there is one
/// pointer).
#[derive(Debug)]
struct PointerState {
    floor: FloorSender,
    /// The move of the mouse that the next place is for.
    mouse: MouseMove,
    /// The content of `inside` saw the current move.
    claimed: Cell<bool>,
    /// The window the client was last told the pointer is in.
    inside: Cell<Option<WindowId>>,
    /// The window whose constraint has Live's host hold the pointer.
    held: Cell<Option<WindowId>>,
    /// The buttons the Floor was told are down.
    down: RefCell<Vec<u32>>,
}

impl PointerState {
    fn new(floor: FloorSender) -> Self {
        PointerState {
            floor,
            mouse: MouseMove::default(),
            claimed: Cell::new(false),
            inside: Cell::new(None),
            held: Cell::new(None),
            down: RefCell::default(),
        }
    }

    /// The pointer is at `x`, `y` in `window`'s content, with `held`
    /// modifiers. They go first: the client reads the pointer event that
    /// follows (a move, a click, a scroll) with them, even when one went
    /// down while Live's window was not focused.
    fn at(&self, window: WindowId, (x, y): (f32, f32), held: Modifiers) {
        self.claimed.set(true);
        self.inside.set(Some(window));
        self.floor.send(ToFloor::Modifiers(mods(held)));
        self.floor.send(ToFloor::PointerMotion {
            window,
            x: f64::from(x),
            y: f64::from(y),
            relative: self.mouse.0.take(),
        });
    }

    /// The host's raw motion while it holds the pointer for a constraint:
    /// relative motion alone, unless the move goes with its place (a
    /// confined pointer on the seat; see [`MouseMove`]).
    fn raw(&self, raw: &RawMotion) {
        if self.held.get().is_none() || self.mouse.0.get().is_some() {
            return;
        }
        let (dx, dy) = (f64::from(raw.delta.x), f64::from(raw.delta.y));
        // Raw motion on Linux is before acceleration.
        self.floor.send(ToFloor::RelativeMotion(RelativeMove {
            dx,
            dy,
            unaccelerated: Some((dx, dy)),
        }));
    }

    /// `button` was pressed or let go in the content the pointer is in.
    fn button(&self, button: u32, pressed: bool) {
        let mut down = self.down.borrow_mut();
        down.retain(|&other| other != button);
        if pressed {
            down.push(button);
        }
        self.floor.send(ToFloor::PointerButton { button, pressed });
    }

    /// `button` was let go: the Floor is told even if the content that was
    /// pressed is gone (a menu its client closed), or it would take the button
    /// for held.
    fn released(&self, button: u32) {
        if self.down.borrow().contains(&button) {
            self.button(button, false);
        }
    }

    /// As [`KeysDown::release_all`], for the buttons.
    fn release_all(&self) {
        for button in self.down.take() {
            self.floor.send(ToFloor::PointerButton {
                button,
                pressed: false,
            });
        }
    }

    /// `window` closed: the pointer is in it no more, wherever it is.
    fn closed(&self, window: WindowId) {
        if self.inside.get() == Some(window) {
            self.inside.set(None);
        }
    }

    /// The desktop saw a move: before the content does, or after.
    fn moved(&self, before: bool) {
        if before {
            self.claimed.set(false);
        } else if !self.claimed.get() && self.inside.take().is_some() {
            self.floor.send(ToFloor::PointerLeave);
        }
    }

    /// A press on the stage, after the content under it saw it: one on no
    /// client window (Live's own UI, the empty desktop) is the Floor's to
    /// close every menu with. A press in a window reached the Floor as a
    /// button, which closes the other windows' menus there.
    fn pressed(&self) {
        if self.inside.get().is_none() {
            self.floor.send(ToFloor::CloseMenus);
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

/// The Floor's word on where menus are, in the desktop's.
fn menu_place(place: livspeil_floor::server::MenuPlace) -> MenuPlace {
    use livspeil_floor::server::MenuPlace as Told;
    match place {
        Told::Address { service, path } => MenuPlace::Address { service, path },
        Told::Process(pid) => MenuPlace::Process(pid),
        Told::X11 { window, process } => MenuPlace::X11 { window, process },
    }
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
    keys: Rc<KeysDown>,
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
        keys: Rc<KeysDown>,
        store: Rc<RefCell<Store>>,
    ) -> Self {
        Wayland {
            inbox,
            floor,
            pointer,
            keys,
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
                        | FromFloor::Menu { window, .. }
                        | FromFloor::Attention(window)
                        | FromFloor::Fullscreen { window, .. }
                        | FromFloor::Minimized { window, .. }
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
                    let size = Size::new(size.0 as f32, size.1 as f32 + bar_height(STYLE));
                    let request = Request::OpenWindow {
                        title: fit(title),
                        app_id: fit(app_id),
                        size,
                        style: STYLE,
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
                FromFloor::Menu { window, menu } => {
                    if let Some(&surface) = self.windows.get(&window) {
                        let menu = menu.map(menu_place);
                        self.send(out, Request::SetMenu { surface, menu }, Sent::Other);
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
                FromFloor::Minimized { window, minimized } => {
                    if let Some(&surface) = self.windows.get(&window) {
                        let request = Request::SetMinimized { surface, minimized };
                        self.send(out, request, Sent::Other);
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
                        let size = Size::new(size.0 as f32, size.1 as f32 + bar_height(STYLE));
                        self.send(out, Request::AskSize { surface, size }, Sent::Other);
                    }
                }
                FromFloor::Frame { .. }
                | FromFloor::Content { .. }
                | FromFloor::Forget(_)
                | FromFloor::NoRoom { .. }
                | FromFloor::Pointer { .. }
                | FromFloor::Popup { .. }
                | FromFloor::Overlay { .. }
                | FromFloor::Layer { .. }
                | FromFloor::InputMethodPopup { .. }
                | FromFloor::DndIcon { .. }
                | FromFloor::Xwayland(_)
                | FromFloor::Disconnected(_)
                | FromFloor::Inspection(_)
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
            self.keys.pressed(code, key.modifiers);
        }
        true
    }

    fn key_released(&mut self, key: &KeyEvent) {
        if let Some(code) = key.scancode {
            self.keys.released(code, key.modifiers);
        }
    }

    fn close_menus(&mut self) {
        self.floor.send(ToFloor::CloseMenus);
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

    fn pointer_pressed(&mut self) {
        self.pointer.pressed();
    }

    fn pointer_released(&mut self, button: MouseButton) {
        if let Some(button) = button_code(button) {
            self.pointer.released(button);
        }
    }

    fn grab(&mut self, _surface: SurfaceId, event: &GrabEvent) {
        match event {
            GrabEvent::Motion(raw) => self.pointer.raw(raw),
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
    floor.send(ToFloor::Minimized {
        window,
        minimized: c.minimized,
    });
    // An app without the keyboard cannot hold the pointer either.
    floor.send(ToFloor::KeyboardFocus {
        window,
        focused: c.keyboard,
    });
}

/// The window's content: its picture, taking the pointer. The picture is
/// shown at its own size (`size`, logical pixels) from the top left, never
/// stretched, and cut off at the frame. While the desktop takes a window to
/// another size its app is asked once for a size that covers the window all
/// the way (D119); resized by hand faster than the app draws, its last
/// picture stays sharp and the rest of the content is empty.
fn content(
    window: WindowId,
    size: Option<(u32, u32)>,
    pointer: &Rc<PointerState>,
    floor: &FloorSender,
) -> Element {
    /// Where `ev` is in the content, as the app drew it. Where it is on the
    /// desktop the root says ([`Client::pointer_position`]).
    fn position(ev: &PointerEvent, cx: &EventCx<'_>) -> (f32, f32) {
        let p = cx.layout_position(ev.position);
        let b = cx.bounds();
        (p.x - b.x, p.y - b.y)
    }
    let (moved, pressed, released, scrolled) = (
        pointer.clone(),
        pointer.clone(),
        pointer.clone(),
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
            moved.at(window, position(ev, cx), ev.modifiers);
        })
        .on_pointer_down(move |ev, cx| {
            let pointer = &pressed;
            pointer.at(window, position(ev, cx), ev.modifiers);
            if let PointerKind::Down(b) = ev.kind
                && let Some(button) = button_code(b)
            {
                pointer.button(button, true);
            }
        })
        .on_pointer_up(move |ev, cx| {
            let pointer = &released;
            pointer.at(window, position(ev, cx), ev.modifiers);
            if let PointerKind::Up(b) = ev.kind
                && let Some(button) = button_code(b)
            {
                pointer.button(button, false);
            }
        })
        .on_scroll(move |ev, cx| {
            let (pointer, floor) = &scrolled;
            pointer.at(window, position(ev, cx), ev.modifiers);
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
        ScrollDelta::Pixels(v, _) => ToFloor::PointerAxis {
            x: -f64::from(v.x),
            y: -f64::from(v.y),
            steps: None,
        },
    }
}

/// The desk layer a layer-shell surface of `kind` is drawn in.
fn overlay_layer(kind: LayerSurfaceKind) -> OverlayLayer {
    match kind {
        LayerSurfaceKind::Background => OverlayLayer::Background,
        LayerSurfaceKind::Bottom => OverlayLayer::Bottom,
        LayerSurfaceKind::Top => OverlayLayer::Top,
        LayerSurfaceKind::Overlay => OverlayLayer::Overlay,
    }
}

#[cfg(test)]
mod tests {
    use std::ffi::OsStr;
    use std::process::Command;
    use std::time::{Duration, Instant};

    use super::{Children, LAUNCH_WAIT, LaunchGate, MouseMove, Nested, PointerState, STOP_WAIT};
    use crate::Live;
    use livspeil_floor::common::configure_client_environment;
    use livspeil_floor::server::{FloorSender, RelativeMove, ServerOptions, ToFloor, WindowId};
    use livspeil_ui_core::{App, Modifiers, RawMotion};
    use livspeil_ui_layout::Vec2;

    /// Live's side of a Floor with no socket.
    fn nested(app: &mut App) -> Nested {
        started(app, false)
    }

    /// As [`nested`], with a socket for programs.
    fn listening(app: &mut App) -> Nested {
        started(app, true)
    }

    fn started(app: &mut App, listen: bool) -> Nested {
        let live = app.new_model(Live::new(livspeil_desk::Rect::new(0.0, 0.0, 800.0, 600.0)));
        let options = ServerOptions {
            listen,
            xwayland: false,
            ..ServerOptions::default()
        };
        Nested::start(app, live, options, || {}).expect("a Floor")
    }

    /// What a sender from [`FloorSender::detached`] sent about the pointer:
    /// each place's relative motion, and each relative motion alone.
    #[derive(Debug, PartialEq)]
    enum Told {
        Place(Option<RelativeMove>),
        Alone(RelativeMove),
    }

    #[test]
    fn a_move_of_the_mouse_goes_with_the_place_it_led_to_or_else_alone() {
        let (floor, receiver) = FloorSender::detached();
        let pointer = PointerState::new(floor.clone());
        let mouse: MouseMove = pointer.mouse.clone();
        let by = RelativeMove {
            dx: 1.0,
            dy: 0.0,
            unaccelerated: None,
        };
        let at = |x| pointer.at(WindowId(1), (x, 0.0), Modifiers::NONE);
        // Over a window; then a turn of the wheel, which is no move; then
        // over Live's own parts, or over a window that locked the pointer.
        mouse.dispatch(&floor, Some(by), || at(5.0));
        mouse.dispatch(&floor, None, || at(5.0));
        mouse.dispatch(&floor, Some(by), || ());
        let told: Vec<Told> = std::iter::from_fn(|| receiver.try_recv().ok())
            .filter_map(|message| match message {
                ToFloor::PointerMotion { relative, .. } => Some(Told::Place(relative)),
                ToFloor::RelativeMotion(by) => Some(Told::Alone(by)),
                _ => None,
            })
            .collect();
        assert_eq!(
            told,
            [Told::Place(Some(by)), Told::Place(None), Told::Alone(by)]
        );
    }

    #[test]
    fn raw_motion_is_sent_alone_only_for_a_move_that_has_no_place() {
        let (floor, receiver) = FloorSender::detached();
        let pointer = PointerState::new(floor.clone());
        let mouse: MouseMove = pointer.mouse.clone();
        let raw = RawMotion {
            delta: Vec2::new(4.0, 2.0),
            time: Duration::ZERO,
        };
        let by = RelativeMove {
            dx: 6.0,
            dy: 3.0,
            unaccelerated: Some((4.0, 2.0)),
        };
        let relative = || -> Vec<ToFloor> {
            std::iter::from_fn(|| receiver.try_recv().ok())
                .filter(|message| {
                    matches!(
                        message,
                        ToFloor::PointerMotion { .. } | ToFloor::RelativeMotion(_)
                    )
                })
                .collect()
        };
        // Nothing holds the pointer: raw motion is not the app's.
        pointer.raw(&raw);
        assert!(relative().is_empty());
        // Confined on the seat: the move has a place and takes it along.
        pointer.held.set(Some(WindowId(1)));
        mouse.dispatch(&floor, Some(by), || {
            pointer.raw(&raw);
            pointer.at(WindowId(1), (5.0, 0.0), Modifiers::NONE);
        });
        let told = relative();
        assert!(
            matches!(told[..], [ToFloor::PointerMotion { relative: Some(r), .. }] if r == by),
            "{told:?}"
        );
        // Locked, or held by a window's host: raw motion is all there is.
        mouse.dispatch(&floor, None, || pointer.raw(&raw));
        let told = relative();
        let alone = RelativeMove {
            dx: 4.0,
            dy: 2.0,
            unaccelerated: Some((4.0, 2.0)),
        };
        assert!(
            matches!(told[..], [ToFloor::RelativeMotion(r)] if r == alone),
            "{told:?}"
        );
    }

    /// N226 (A15): a button is let go once for the Floor, by the content that
    /// was pressed or, if that is gone, by the desktop; and a window that
    /// closed under the pointer has it no more.
    #[test]
    fn n226_a_release_reaches_the_floor_once_whatever_became_of_the_content() {
        let (floor, receiver) = FloorSender::detached();
        let pointer = PointerState::new(floor);
        let told = || -> Vec<bool> {
            std::iter::from_fn(|| receiver.try_recv().ok())
                .filter_map(|message| match message {
                    ToFloor::PointerButton { pressed, .. } => Some(pressed),
                    _ => None,
                })
                .collect()
        };
        pointer.button(0x110, true);
        pointer.button(0x110, false);
        pointer.released(0x110);
        assert_eq!(told(), [true, false], "the content let it go");
        pointer.button(0x110, true);
        pointer.released(0x110);
        pointer.released(0x110);
        assert_eq!(told(), [true, false], "the content is gone");

        pointer.at(WindowId(2), (5.0, 5.0), Modifiers::NONE);
        pointer.closed(WindowId(2));
        while receiver.try_recv().is_ok() {}
        pointer.pressed();
        let outside = receiver.try_recv();
        assert!(matches!(outside, Ok(ToFloor::CloseMenus)), "{outside:?}");
    }

    #[test]
    fn the_pump_sees_a_floor_that_stopped() {
        let mut app = App::new();
        let mut nested = nested(&mut app);
        nested.pump(&mut app);
        assert!(!nested.is_stopped());
        nested.sender().send(ToFloor::Shutdown);
        let deadline = Instant::now() + Duration::from_secs(5);
        while !nested.is_stopped() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
            nested.pump(&mut app);
        }
        assert!(nested.is_stopped());
    }

    #[test]
    fn the_pump_sees_a_floor_whose_thread_died_without_a_word() {
        let mut app = App::new();
        let mut nested = nested(&mut app);
        // The channel as a dead thread leaves it.
        nested.rx = std::sync::mpsc::channel().1;
        nested.pump(&mut app);
        assert!(nested.is_stopped());
    }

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

    /// A78: every word from the Floor about XWayland replaces the display
    /// the launcher hands out, so a dead server's is never given again.
    #[test]
    fn the_launcher_hands_out_only_the_newest_xwayland_display() {
        let gate = LaunchGate::new("wayland-42".to_owned(), Children::default());
        gate.resolve(Some(7));
        assert_eq!(gate.0.borrow().display, Some(7));
        // XWayland starts again: a launch meanwhile waits for the new
        // display instead of starting without one.
        gate.unresolve();
        assert_eq!(gate.0.borrow().display, None, "the dead server's display");
        gate.launch(&["true".to_owned()]).expect("queued");
        assert_eq!(gate.0.borrow().pending.len(), 1, "it waits");
        gate.resolve(Some(8));
        assert_eq!(gate.0.borrow().display, Some(8));
        assert!(gate.0.borrow().pending.is_empty(), "started on the new one");
        // Given up: launches start without a display.
        gate.unresolve();
        gate.resolve(None);
        assert_eq!(gate.0.borrow().display, None);
    }

    /// A78: a launch waits for XWayland at most `LAUNCH_WAIT`, then starts
    /// without a display, and so do launches after it until XWayland says
    /// again.
    #[test]
    fn a_launch_waits_for_xwayland_no_longer_than_its_cap() {
        let gate = LaunchGate::new("wayland-42".to_owned(), Children::default());
        gate.launch(&["true".to_owned()]).expect("queued");
        let asked = gate.0.borrow().waiting_since.expect("waiting");
        gate.release_overdue(asked + LAUNCH_WAIT - Duration::from_millis(1));
        assert_eq!(gate.0.borrow().pending.len(), 1, "still waits");
        gate.release_overdue(asked + LAUNCH_WAIT);
        assert!(gate.0.borrow().pending.is_empty(), "started without one");
        gate.launch(&["true".to_owned()]).expect("started");
        assert!(gate.0.borrow().pending.is_empty(), "no new wait");
        // A restart: launches wait again.
        gate.resolve(Some(3));
        gate.unresolve();
        gate.launch(&["true".to_owned()]).expect("queued");
        assert_eq!(gate.0.borrow().pending.len(), 1);
    }

    /// N228 (A100): a desktop that ends asks its programs to stop while their
    /// display still answers, and waits for one that saves; what a program
    /// started is asked too.
    #[test]
    fn n228_programs_are_asked_to_stop_before_their_display_goes() {
        let dir = tempfile::tempdir().expect("a directory");
        let (ready, saved) = (dir.path().join("ready"), dir.path().join("saved"));
        let mut app = App::new();
        let nested = listening(&mut app);
        let socket = nested.socket_name().expect("listening").to_owned();
        // In a shell below the one started, which ends at once when asked: an
        // app behind a wrapper. It saves only if its display outlives that.
        let save = format!(
            "sleep 0.3; test -S \"$XDG_RUNTIME_DIR/$WAYLAND_DISPLAY\" && echo yes > {}; exit",
            saved.display()
        );
        let app_script = dir.path().join("app.sh");
        let script = format!(
            "trap '{save}' TERM; echo > {}; while :; do sleep 0.02; done",
            ready.display()
        );
        std::fs::write(&app_script, script).expect("written");
        let wrapped = format!("sh {} & wait", app_script.display());
        let mut children = nested.children();
        children.spawn(&wrapped, &socket).expect("started");
        let deadline = Instant::now() + Duration::from_secs(5);
        while !ready.exists() {
            assert!(Instant::now() < deadline, "never started");
            std::thread::sleep(Duration::from_millis(5));
        }
        let start = Instant::now();
        drop(nested);
        assert!(saved.exists(), "it was not waited for");
        assert!(start.elapsed() < STOP_WAIT, "{:?}", start.elapsed());
    }

    /// N228: a launcher that ends once it started its app: the app is still the
    /// desktop's, after other launches too, and is asked. One that is stopped
    /// goes on to hear it.
    #[test]
    fn n228_an_app_whose_launcher_ended_is_asked_too() {
        let dir = tempfile::tempdir().expect("a directory");
        let mut children = Children::default();
        for (name, first) in [("left", ""), ("stopped", "kill -STOP $$;")] {
            let app = format!(
                "trap 'echo > {0}/{name}.saved; exit' TERM; echo > {0}/{name}; {first} \
                 while :; do sleep 0.02; done",
                dir.path().display()
            );
            let script = dir.path().join(format!("{name}.sh"));
            std::fs::write(&script, app).expect("written");
            let launcher = format!("sh {} & exit 0", script.display());
            children.spawn(&launcher, "wayland-42").expect("started");
            let deadline = Instant::now() + Duration::from_secs(5);
            while !dir.path().join(name).exists() {
                assert!(Instant::now() < deadline, "{name} never started");
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        std::thread::sleep(Duration::from_millis(50));
        children.spawn("true", "wayland-42").expect("started");
        let start = Instant::now();
        children.end();
        assert!(start.elapsed() < STOP_WAIT, "{:?}", start.elapsed());
        for name in ["left", "stopped"] {
            let saved = dir.path().join(format!("{name}.saved"));
            assert!(saved.exists(), "{name} was not asked");
        }
        assert!(children.0.borrow().0.is_empty());
    }

    /// N228: one that does not stop is killed after the wait.
    #[test]
    fn n228_a_program_that_will_not_stop_is_killed() {
        let mut children = Children::default();
        let stubborn = "trap '' TERM; while :; do sleep 0.02; done";
        children.spawn(stubborn, "wayland-42").expect("started");
        std::thread::sleep(Duration::from_millis(100));
        let wait = Duration::from_millis(300);
        let start = Instant::now();
        children.0.borrow_mut().end(wait);
        assert!(start.elapsed() >= wait, "it had its time");
        assert!(start.elapsed() < wait * 5, "it was waited for");
        assert!(children.0.borrow().0.is_empty());
    }

    #[test]
    fn shell_launches_reap_finished_children_before_storing_more() {
        let mut children = Children::default();
        children.spawn("exit 0", "wayland-42").unwrap();

        let deadline = Instant::now() + Duration::from_secs(1);
        while !children.0.borrow().0.is_empty() {
            assert!(Instant::now() < deadline, "shell child did not exit");
            std::thread::sleep(Duration::from_millis(5));
            children.0.borrow_mut().reap_finished();
        }

        children.spawn("sleep 1", "wayland-42").unwrap();
        assert_eq!(children.0.borrow().0.len(), 1);
    }
}
