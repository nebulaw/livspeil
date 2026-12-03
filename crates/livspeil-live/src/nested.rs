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
//! `tiled_*`.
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
use livspeil_floor::server::{
    ClientKey, Edges, FloorSender, FromFloor, Mods, Picture, Server, ServerError, ServerOptions,
    ToFloor, WindowId,
};
use livspeil_ui_core::{
    App, Element, EventCx, KeyEvent, Model, Modifiers, MouseButton, PointerEvent, PointerKind,
    ScrollDelta, div,
};
use livspeil_ui_host_winit::wgpu;
use livspeil_ui_host_winit::{SurfaceGpu, SurfaceRequest, SurfaceSource, SurfaceTexture};
use livspeil_ui_theme::Theme;

use crate::client::{Client, ClientEvent, Configure, Outbox};
use crate::frame::TITLE_BAR;
use crate::live::Live;

pub use livspeil_floor::server;

/// Programs started for the nested desktop; stopped when it closes.
#[derive(Debug, Default)]
pub struct Children(Vec<std::process::Child>);

impl Children {
    /// Start `cmd` through `sh -c` as a client of the socket `socket`:
    /// `WAYLAND_DISPLAY` is set to it, and the parent's display
    /// (`WAYLAND_SOCKET`, `DISPLAY` for X11) is removed so the program
    /// cannot open on the desktop Live runs in.
    ///
    /// # Errors
    /// When the shell cannot be started.
    pub fn spawn(&mut self, cmd: &str, socket: &str) -> std::io::Result<()> {
        let child = std::process::Command::new("sh")
            .arg("-c")
            .arg(cmd)
            .env("WAYLAND_DISPLAY", socket)
            .env_remove("WAYLAND_SOCKET")
            .env_remove("DISPLAY")
            .spawn()?;
        self.0.push(child);
        Ok(())
    }
}

impl Drop for Children {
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
    store: Rc<RefCell<Store>>,
    pointer: Rc<PointerState>,
    output: (i32, i32),
    scale: f32,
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
        let area = live.read(app).desktop().area();
        let floor = server.sender();
        let mut nested = Nested {
            server,
            rx,
            live,
            routes: HashMap::new(),
            owners: HashMap::new(),
            store: Rc::new(RefCell::new(Store::new(floor.clone()))),
            pointer: Rc::new(PointerState::new(floor)),
            output: options.output,
            scale: options.scale as f32,
            stopped: false,
        };
        nested.sync_output(area_size(area), app.scale_factor());
        Ok(nested)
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

    /// Read every message the Floor sent and carry it out.
    pub fn pump(&mut self, app: &mut App) {
        while let Ok(message) = self.rx.try_recv() {
            self.handle(app, message);
        }
        let area = self.live.read(app).desktop().area();
        self.sync_output(area_size(area), app.scale_factor());
    }

    /// Tell the Floor the output's size and Live's scale, when they
    /// changed: its clients draw at that scale.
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
            FromFloor::Picture { window, picture } => {
                let resized = self.store.borrow_mut().set(window, picture);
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
            FromFloor::Opened { window, client, .. } => {
                self.owners.insert(window, client);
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
                    match launched {
                        Ok(id) => route.id = Some(id),
                        Err(_) => {
                            // Refused (too many apps): it is asked to go.
                            self.server.send(ToFloor::Close(window));
                            return;
                        }
                    }
                }
                self.deliver(app, client, message);
            }
            FromFloor::Retitled { window, .. }
            | FromFloor::AppId { window, .. }
            | FromFloor::Attention(window) => {
                if let Some(&client) = self.owners.get(&window) {
                    self.deliver(app, client, message);
                }
            }
            FromFloor::Closed(window) => {
                self.store.borrow_mut().remove(window);
                if let Some(client) = self.owners.remove(&window) {
                    self.deliver(app, client, message);
                }
            }
            FromFloor::Disconnected(client) => {
                self.owners.retain(|_, c| *c != client);
                if let Some(Route { id: Some(id), .. }) = self.routes.remove(&client) {
                    self.live.update(app, |l, cx| {
                        cx.notify();
                        l.disconnect(id);
                    });
                }
            }
            FromFloor::Stopped(why) => {
                eprintln!("livspeil-live: the Wayland server stopped: {why}");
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
}

impl PointerState {
    fn new(floor: FloorSender) -> Self {
        PointerState {
            floor,
            claimed: Cell::new(false),
            inside: Cell::new(None),
        }
    }

    /// The pointer is at `x`, `y` in `window`'s content, with `held`
    /// modifiers. They go first: the client reads the pointer event that
    /// follows (a move, a click, a scroll) with them, even when one went
    /// down while Live's window was not focused.
    fn at(&self, window: WindowId, x: f32, y: f32, held: Modifiers) {
        self.claimed.set(true);
        self.inside.set(Some(window));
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

/// A Wayland client as a desktop client: its messages become requests,
/// the desktop's events become messages to the Floor.
struct Wayland {
    inbox: Inbox,
    floor: FloorSender,
    pointer: Rc<PointerState>,
    store: Rc<RefCell<Store>>,
    /// For each request of the last outbox, the window it opens, if any.
    sent: Vec<Option<WindowId>>,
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
            waiting: HashSet::new(),
            windows: HashMap::new(),
            surfaces: HashMap::new(),
        }
    }

    fn send(&mut self, out: &mut Outbox, request: Request, opens: Option<WindowId>) {
        self.sent.push(opens);
        out.send(request);
    }

    fn forget(&mut self, surface: SurfaceId) -> Option<WindowId> {
        let window = self.surfaces.remove(&surface)?;
        self.windows.remove(&window);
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
                    self.send(out, request, Some(window));
                    // One window per round, so answers match.
                    return;
                }
                FromFloor::Retitled { window, title } => {
                    if let Some(&surface) = self.windows.get(&window) {
                        let title = fit(title);
                        self.send(out, Request::SetTitle { surface, title }, None);
                    }
                }
                FromFloor::AppId { window, app_id } => {
                    if let Some(&surface) = self.windows.get(&window) {
                        let app_id = fit(app_id);
                        self.send(out, Request::SetAppId { surface, app_id }, None);
                    }
                }
                FromFloor::Attention(window) => {
                    if let Some(&surface) = self.windows.get(&window) {
                        self.send(out, Request::AskAttention(surface), None);
                    }
                }
                FromFloor::Closed(window) => {
                    if let Some(surface) = self.windows.get(&window).copied() {
                        self.forget(surface);
                        self.send(out, Request::Destroy(surface), None);
                    }
                }
                FromFloor::Picture { .. } | FromFloor::Disconnected(_) | FromFloor::Stopped(_) => {}
            }
        }
    }

    fn answered(&mut self, answers: &[Result<Reply, Refused>]) {
        for (opens, answer) in std::mem::take(&mut self.sent).into_iter().zip(answers) {
            let Some(window) = opens else {
                continue;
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
}

/// Tell the Floor how `window` is shown.
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn configure(floor: &FloorSender, window: WindowId, c: Configure) {
    let side = |v: f32| v.round().clamp(1.0, 32_768.0) as u32;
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
    fn local(ev: &PointerEvent, cx: &EventCx<'_>) -> (f32, f32) {
        let p = cx.layout_position(ev.position);
        let b = cx.bounds();
        (p.x - b.x, p.y - b.y)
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
            let (x, y) = local(ev, cx);
            moved.at(window, x, y, ev.modifiers);
        })
        .on_pointer_down(move |ev, cx| {
            let (x, y) = local(ev, cx);
            let (pointer, floor) = &pressed;
            pointer.at(window, x, y, ev.modifiers);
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
            let (x, y) = local(ev, cx);
            let (pointer, floor) = &released;
            pointer.at(window, x, y, ev.modifiers);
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
            let (x, y) = local(ev, cx);
            let (pointer, floor) = &scrolled;
            pointer.at(window, x, y, ev.modifiers);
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

/// The pictures of Wayland windows lent by the Floor, until the host
/// draws them and gives them back.
#[derive(Debug)]
pub struct Store {
    floor: FloorSender,
    /// Pictures not uploaded yet.
    fresh: HashMap<WindowId, Picture>,
    /// Windows that have had a picture.
    known: HashSet<WindowId>,
    /// Windows gone since the source last looked.
    gone: Vec<WindowId>,
    /// The logical size of each window's latest picture.
    sizes: HashMap<WindowId, (u32, u32)>,
    /// The desktop's surface of each window.
    surfaces: HashMap<WindowId, SurfaceId>,
}

impl Store {
    fn new(floor: FloorSender) -> Self {
        Store {
            floor,
            fresh: HashMap::new(),
            known: HashSet::new(),
            gone: Vec::new(),
            sizes: HashMap::new(),
            surfaces: HashMap::new(),
        }
    }

    /// Keep `picture` for `window`. Returns whether its logical size
    /// changed.
    fn set(&mut self, window: WindowId, mut picture: Picture) -> bool {
        self.known.insert(window);
        let size = picture.logical;
        if let Some(older) = self.fresh.remove(&window) {
            // Not drawn yet: what it changed is still to upload.
            picture.changed = picture.changed.union(older.changed);
        }
        self.fresh.insert(window, picture);
        self.sizes.insert(window, size) != Some(size)
    }

    fn link(&mut self, window: WindowId, surface: SurfaceId) {
        self.surfaces.insert(window, surface);
    }

    fn surface(&self, window: WindowId) -> Option<SurfaceId> {
        self.surfaces.get(&window).copied()
    }

    /// The size of the latest picture of `window` in logical pixels, if
    /// it has had one.
    #[must_use]
    pub fn size(&self, window: WindowId) -> Option<(u32, u32)> {
        self.sizes.get(&window).copied()
    }

    fn remove(&mut self, window: WindowId) {
        self.sizes.remove(&window);
        self.surfaces.remove(&window);
        self.fresh.remove(&window);
        if self.known.remove(&window) {
            self.gone.push(window);
        }
    }

    /// The size of the picture waiting for `window`, if one is.
    #[must_use]
    pub fn waiting(&self, window: WindowId) -> Option<(u32, u32)> {
        self.fresh.get(&window).map(|p| (p.width, p.height))
    }

    /// Whether `window` has had a picture and is not gone.
    #[must_use]
    pub fn has(&self, window: WindowId) -> bool {
        self.known.contains(&window)
    }

    /// Take the picture waiting for `window`.
    pub fn take(&mut self, window: WindowId) -> Option<Picture> {
        self.fresh.remove(&window)
    }

    /// A frame showed `window`: its client may draw again. The picture
    /// taken for that frame, if one was, goes back to the Floor.
    pub fn shown(&self, window: WindowId, picture: Option<Picture>) {
        self.floor.send(ToFloor::FrameDone { window, picture });
    }

    /// Ask the Floor for the pictures of every window that has none
    /// waiting (the textures were lost).
    fn resend_all(&self) {
        for &window in &self.known {
            if !self.fresh.contains_key(&window) {
                self.floor.send(ToFloor::Resend(window));
            }
        }
    }

    fn take_gone(&mut self) -> Vec<WindowId> {
        std::mem::take(&mut self.gone)
    }
}

/// A window's texture.
struct Texture {
    view: wgpu::TextureView,
    size: (u32, u32),
    opaque: bool,
    texture: wgpu::Texture,
}

/// Draws the pictures of Wayland windows for the host: each window has a
/// texture of its own on the UI's device (`Bgra8Unorm`: the pixels are
/// uploaded as the client wrote them), and only the part of a picture
/// that changed is uploaded (`queue.write_texture`), all of it when the
/// texture is new.
pub struct Pictures {
    store: Rc<RefCell<Store>>,
    gpu: Option<(wgpu::Device, wgpu::Queue)>,
    textures: HashMap<WindowId, Texture>,
}

impl std::fmt::Debug for Pictures {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Pictures")
            .field("textures", &self.textures.len())
            .finish_non_exhaustive()
    }
}

impl Pictures {
    fn new(store: Rc<RefCell<Store>>) -> Self {
        Pictures {
            store,
            gpu: None,
            textures: HashMap::new(),
        }
    }

    fn upload(&mut self, window: WindowId, picture: &Picture) {
        let Some((device, queue)) = &self.gpu else {
            return;
        };
        let (w, h) = (picture.width, picture.height);
        let max = device.limits().max_texture_dimension_2d;
        if w == 0 || h == 0 || w > max || h > max {
            self.textures.remove(&window);
            return;
        }
        let reuse = self.textures.get(&window).is_some_and(|t| t.size == (w, h));
        let area = if reuse {
            picture.changed
        } else {
            let texture = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("wayland window"),
                size: wgpu::Extent3d {
                    width: w,
                    height: h,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Bgra8Unorm,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
            });
            let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
            self.textures.insert(
                window,
                Texture {
                    view,
                    size: (w, h),
                    opaque: picture.opaque,
                    texture,
                },
            );
            picture.whole()
        };
        let Some(t) = self.textures.get_mut(&window) else {
            return;
        };
        t.opaque = picture.opaque;
        let Some(copy) = Upload::of(area, (w, h)) else {
            return;
        };
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &t.texture,
                mip_level: 0,
                origin: wgpu::Origin3d {
                    x: copy.x,
                    y: copy.y,
                    z: 0,
                },
                aspect: wgpu::TextureAspect::All,
            },
            &picture.pixels,
            wgpu::TexelCopyBufferLayout {
                offset: copy.offset,
                bytes_per_row: Some(w * 4),
                rows_per_image: Some(copy.height),
            },
            wgpu::Extent3d {
                width: copy.width,
                height: copy.height,
                depth_or_array_layers: 1,
            },
        );
    }
}

/// The part of a picture to upload: where it goes in the texture, its size,
/// and where its first pixel is in the picture's bytes (rows of the whole
/// picture's width).
#[derive(Debug, PartialEq, Eq)]
struct Upload {
    x: u32,
    y: u32,
    width: u32,
    height: u32,
    offset: u64,
}

impl Upload {
    /// `area` of a `size` picture, clipped to it; `None` when nothing is
    /// left.
    fn of(area: livspeil_floor::server::Area, size: (u32, u32)) -> Option<Upload> {
        let (w, h) = size;
        let x = area.x.min(w);
        let y = area.y.min(h);
        let width = area.width.min(w - x);
        let height = area.height.min(h - y);
        (width > 0 && height > 0).then(|| Upload {
            x,
            y,
            width,
            height,
            offset: (u64::from(y) * u64::from(w) + u64::from(x)) * 4,
        })
    }
}

impl SurfaceSource for Pictures {
    fn attach(&mut self, gpu: &SurfaceGpu<'_>) {
        self.gpu = Some((gpu.device.clone(), gpu.queue.clone()));
        self.textures.clear();
        // Every window's picture is uploaded whole again: those waiting
        // when they are drawn, the others when the Floor sends them.
        self.store.borrow().resend_all();
    }

    fn picture(&mut self, _app: &mut App, request: SurfaceRequest) -> Option<SurfaceTexture> {
        let window = WindowId(request.id);
        let (fresh, gone) = {
            let mut store = self.store.borrow_mut();
            if !store.has(window) {
                return None;
            }
            (store.take(window), store.take_gone())
        };
        for w in gone {
            self.textures.remove(&w);
        }
        if let Some(picture) = &fresh {
            self.upload(window, picture);
        }
        self.store.borrow().shown(window, fresh);
        self.textures.get(&window).map(|t| SurfaceTexture {
            view: t.view.clone(),
            opaque: t.opaque,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::Upload;
    use livspeil_floor::server::Area;

    #[test]
    fn only_what_changed_is_uploaded_from_where_it_is() {
        let area = Area {
            x: 10,
            y: 20,
            width: 30,
            height: 5,
        };
        assert_eq!(
            Upload::of(area, (480, 300)),
            Some(Upload {
                x: 10,
                y: 20,
                width: 30,
                height: 5,
                // Row 20 of 480 pixels, then 10 pixels, 4 bytes each.
                offset: (20 * 480 + 10) * 4,
            })
        );
        // Clipped to the picture; nothing when nothing is left.
        let past = Area {
            x: 470,
            y: 295,
            width: 30,
            height: 30,
        };
        assert_eq!(
            Upload::of(past, (480, 300)).map(|u| (u.width, u.height)),
            Some((10, 5))
        );
        assert_eq!(Upload::of(Area::EMPTY, (480, 300)), None);
        assert_eq!(Upload::of(Area { x: 480, ..area }, (480, 300)), None);
    }
}
