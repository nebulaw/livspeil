// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Which surfaces the Floor holds to be on the output, read from the state
//! itself: what a client is told cannot show an entry kept for a surface
//! that is gone, nor what XWayland was told.

use std::os::unix::net::UnixStream;
use std::sync::mpsc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use wayland_client::{Connection, EventQueue};
use x11rb::connection::Connection as _;
use x11rb::protocol::xproto::{ConnectionExt as _, CreateWindowAux, WindowClass};
use x11rb::rust_connection::RustConnection;

use super::*;
use crate::server::{XwaylandDown, XwaylandPolicy};
use crate::testclient::{ClientConfig, LayerClientConfig, LayerTestClient, TestClient};

type Job = Box<dyn FnOnce(&mut ServerState) + Send>;

/// The server's own loop on a thread of its own, its state open to jobs.
pub(super) struct Floor {
    pub(super) messages: smithay::reexports::calloop::channel::Sender<ToFloor>,
    jobs: Option<mpsc::Sender<Job>>,
    pub(super) told: mpsc::Receiver<FromFloor>,
    thread: Option<JoinHandle<()>>,
}

impl Floor {
    pub(super) fn start() -> Self {
        Self::with_xwayland(XwaylandPolicy::default())
    }

    /// The Floor, keeping its XWayland as `policy` says.
    pub(super) fn with_xwayland(policy: XwaylandPolicy) -> Self {
        let (messages, channel) = smithay::reexports::calloop::channel::channel();
        let (jobs, todo) = mpsc::channel::<Job>();
        let (tx, told) = mpsc::channel();
        let options = ServerOptions {
            listen: false,
            layer_shell: true,
            presentation: true,
            unrefreshed_answer: Duration::from_secs(600),
            xwayland_policy: policy,
            ..ServerOptions::default()
        };
        let thread = std::thread::spawn(move || {
            let out = Outbox {
                tx,
                wake: Arc::new(|| {}),
            };
            let (mut event_loop, mut data, _) = open(options, out, channel).expect("server");
            loop {
                event_loop
                    .dispatch(Some(Duration::from_millis(1)), &mut data)
                    .expect("turn");
                data.settle();
                match todo.try_recv() {
                    Ok(job) => job(&mut data.state),
                    Err(mpsc::TryRecvError::Empty) => {}
                    Err(mpsc::TryRecvError::Disconnected) => break,
                }
            }
            // End XWayland as the server's shutdown does, and turn until
            // its source (and the display's files) is gone: the loop
            // itself is never dropped (Smithay's window manager keeps a
            // handle to it), so nothing else would remove them.
            data.state.end_xwayland();
            let deadline = Instant::now() + Duration::from_secs(2);
            while data.state.xwayland.has_grave() && Instant::now() < deadline {
                let _ = event_loop.dispatch(Some(Duration::from_millis(1)), &mut data);
                data.settle();
            }
        });
        Self {
            messages,
            jobs: Some(jobs),
            told,
            thread: Some(thread),
        }
    }

    /// What `job` finds in the state, between two turns of the loop.
    pub(super) fn ask<T: Send + 'static>(
        &self,
        job: impl FnOnce(&mut ServerState) -> T + Send + 'static,
    ) -> T {
        let (tx, rx) = mpsc::channel();
        self.jobs
            .as_ref()
            .expect("running")
            .send(Box::new(move |state| {
                let _ = tx.send(job(state));
            }))
            .expect("the server runs");
        rx.recv_timeout(Duration::from_secs(5)).expect("answer")
    }

    pub(super) fn until(
        &self,
        what: &str,
        done: impl Fn(&mut ServerState) -> bool + Copy + Send + 'static,
    ) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !self.ask(done) {
            assert!(Instant::now() < deadline, "never came: {what}");
        }
    }

    /// The next frame, as Live gives it back.
    pub(super) fn frame(&self) -> ToFloor {
        loop {
            let told = self.told.recv_timeout(Duration::from_secs(5));
            if let FromFloor::Frame { window, frame } = told.expect("a frame") {
                return ToFloor::SurfaceFrameDone { window, frame };
            }
        }
    }

    /// An X11 app's connection to the Floor's XWayland, started for it;
    /// `None` (said) if it does not start.
    pub(super) fn x11(&self) -> Option<RustConnection> {
        self.x11_display().map(x11_app)
    }

    /// The Floor's XWayland, started; its display, or `None` (said) if it
    /// does not start.
    pub(super) fn x11_display(&self) -> Option<u32> {
        self.messages.send(ToFloor::StartXwayland).expect("sent");
        self.xwayland_said()
            .inspect_err(|e| eprintln!("SKIPPING: XWayland did not start: {e}"))
            .ok()
    }

    /// The next word about XWayland, other messages passed over.
    pub(super) fn xwayland_said(&self) -> Result<u32, XwaylandDown> {
        loop {
            match self.told.recv_timeout(Duration::from_secs(10)) {
                Ok(FromFloor::Xwayland(said)) => return said,
                Ok(_) => {}
                Err(e) => panic!("XWayland said nothing: {e}"),
            }
        }
    }

    pub(super) fn connect(&self) -> Connection {
        let (ours, theirs) = UnixStream::pair().expect("socket pair");
        self.messages.send(ToFloor::AddClient(ours)).expect("sent");
        Connection::from_socket(theirs).expect("connection")
    }

    pub(super) fn client(&self) -> (TestClient, EventQueue<TestClient>) {
        TestClient::new(&self.connect(), ClientConfig::default()).expect("client")
    }
}

impl Drop for Floor {
    fn drop(&mut self) {
        self.jobs.take();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// How many surfaces, alive or not, the output holds. Smithay keeps the set
/// to itself; its debug form names each entry's object.
fn on_output(state: &mut ServerState) -> usize {
    let all = format!("{:?}", state.output);
    let (_, surfaces) = all.split_once("surfaces: {").expect("the output's set");
    surfaces.matches("ObjectId(wl_surface@").count()
}

pub(super) fn until<C>(client: &mut C, queue: &mut EventQueue<C>, done: impl Fn(&C) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !done(client) {
        assert!(Instant::now() < deadline, "the client never got there");
        queue.roundtrip(client).expect("roundtrip");
    }
}

/// How a client takes a menu away.
#[derive(Clone, Copy, Debug)]
enum Close {
    /// Role, then surface, as toolkits do.
    InOrder,
    /// The role alone; the surface stays.
    RoleOnly,
    /// The surface under its role.
    SurfaceFirst,
    /// The connection, with the menu open.
    Disconnect,
}

/// N126 (A44): menus opened and closed eight times by `close`, each by a
/// client of its own, leave nothing behind on the output.
fn menus_leave_nothing(close: Close) {
    let floor = Floor::start();
    for _ in 0..8 {
        let (mut client, mut queue) = floor.client();
        until(&mut client, &mut queue, |c| !c.outputs_told.is_empty());
        let qh = queue.handle();
        client
            .create_popup(&qh, (80, 40), (30, 20))
            .expect("xdg popup");
        until(&mut client, &mut queue, |c| c.popup_configured);
        queue.roundtrip(&mut client).expect("roundtrip");
        assert_eq!(floor.ask(on_output), 2, "a window and its menu");
        match close {
            Close::InOrder => client.destroy_popup(),
            Close::RoleOnly => drop(client.drop_popup_role()),
            Close::SurfaceFirst => client.destroy_popup_surface_first(),
            Close::Disconnect => {}
        }
        if !matches!(close, Close::Disconnect) {
            // An order xdg-shell refuses may end the client here.
            let _ = queue.roundtrip(&mut client);
            assert!(floor.ask(on_output) <= 1, "the menu stayed");
        }
        drop((client, queue));
        floor.until("the client's end", |state| state.windows.is_empty());
        assert_eq!(floor.ask(on_output), 0, "left behind by a gone client");
    }
}

#[test]
fn n126_a_menu_closed_in_order_leaves_nothing_on_the_output() {
    menus_leave_nothing(Close::InOrder);
}

#[test]
fn n126_a_menu_closed_by_its_role_leaves_nothing_on_the_output() {
    menus_leave_nothing(Close::RoleOnly);
}

#[test]
fn n126_a_menu_closed_surface_first_leaves_nothing_on_the_output() {
    menus_leave_nothing(Close::SurfaceFirst);
}

#[test]
fn n126_a_menu_of_a_gone_client_leaves_nothing_on_the_output() {
    menus_leave_nothing(Close::Disconnect);
}

/// N126: a menu taken away under its open submenu, which xdg-shell asks a
/// client not to do, takes the submenu off the output with it.
#[test]
fn n126_a_menu_closed_before_its_submenu_takes_it_off_the_output() {
    let floor = Floor::start();
    let (mut client, mut queue) = floor.client();
    until(&mut client, &mut queue, |c| !c.outputs_told.is_empty());
    let qh = queue.handle();
    client
        .create_popup(&qh, (80, 40), (30, 20))
        .expect("xdg popup");
    until(&mut client, &mut queue, |c| c.popup_configured);
    client
        .create_submenu(&qh, (60, 30), (70, 10))
        .expect("submenu");
    until(&mut client, &mut queue, |c| c.submenus_configured == 1);
    queue.roundtrip(&mut client).expect("roundtrip");
    assert_eq!(floor.ask(on_output), 3, "a window, its menu and submenu");
    client.drop_popup_role().expect("the menu");
    queue.roundtrip(&mut client).expect("roundtrip");
    assert_eq!(floor.ask(on_output), 1, "the window alone");
    drop((client, queue));
    floor.until("the client's end", |state| state.windows.is_empty());
    assert_eq!(floor.ask(on_output), 0, "left behind by a gone client");
}

/// N126: a layer surface's menu follows the same rule: closed by itself, and
/// open when the layer surface's role is destroyed under it.
#[test]
fn n126_a_layer_surfaces_menu_leaves_nothing_on_the_output() {
    let floor = Floor::start();
    for _ in 0..8 {
        let (mut client, mut queue) =
            LayerTestClient::new(&floor.connect(), LayerClientConfig::default())
                .expect("layer client");
        until(&mut client, &mut queue, |c| !c.outputs_told.is_empty());
        let qh = queue.handle();
        for _ in 0..2 {
            client.popup_configured = false;
            assert!(client.create_popup(&qh, (80, 40), (30, 20)));
            until(&mut client, &mut queue, |c| c.popup_configured);
            queue.roundtrip(&mut client).expect("roundtrip");
            assert_eq!(floor.ask(on_output), 2, "a layer surface and its menu");
            client.destroy_popup();
            queue.roundtrip(&mut client).expect("roundtrip");
            assert_eq!(floor.ask(on_output), 1, "the menu stayed");
        }
        client.popup_configured = false;
        assert!(client.create_popup(&qh, (80, 40), (30, 20)));
        until(&mut client, &mut queue, |c| c.popup_configured);
        queue.roundtrip(&mut client).expect("roundtrip");
        client.drop_role();
        queue.roundtrip(&mut client).expect("roundtrip");
        assert_eq!(floor.ask(on_output), 0, "its menu stayed without it");
    }
}

/// Make and map `window`, an X11 window of XWayland's.
/// An X11 app's connection to display `display`.
pub(super) fn x11_app(display: u32) -> RustConnection {
    let (conn, _) = x11rb::connect(Some(&format!(":{display}"))).expect("X11 connection");
    conn
}

pub(super) fn x11_window(conn: &RustConnection, window: u32) {
    x11_window_with(conn, window, CreateWindowAux::new());
}

fn x11_window_with(conn: &RustConnection, window: u32, aux: CreateWindowAux) {
    let root = conn.setup().roots[0].root;
    let aux = aux.background_pixel(0x0040_4040);
    conn.create_window(
        0,
        window,
        root,
        0,
        0,
        300,
        200,
        0,
        WindowClass::INPUT_OUTPUT,
        0,
        &aux,
    )
    .expect("create");
    conn.map_window(window).expect("map");
    conn.flush().expect("flush");
}

/// N127 (A44): an X11 window's surface leaves the output when the window is
/// unmapped, and when another surface takes its place while it is open.
/// The handlers are called as XWayland's events call them, so no later
/// destruction of the surface hides a missed one.
#[test]
fn n127_an_x11_window_leaves_the_output_with_its_surface() {
    use smithay::{wayland::xwayland_shell::XWaylandShellHandler, xwayland::XwmHandler};

    let floor = Floor::start();
    let Some(conn) = floor.x11() else {
        return;
    };
    x11_window(&conn, conn.generate_id().expect("id"));
    x11_window(&conn, conn.generate_id().expect("id"));
    floor.until("both windows", |state| {
        state.windows.iter().filter(|w| w.mapped).count() == 2
    });
    assert_eq!(floor.ask(on_output), 2);

    let [replaced, unmapped] = floor.ask(|state| {
        let first = state.windows[0].x11().cloned().expect("X11");
        let xwm = first.xwm_id().expect("window manager");
        let second = state.windows[1].surface.clone().expect("surface");
        // The second window's surface becomes the first's too: the one the
        // first had is no window's any more.
        XWaylandShellHandler::surface_associated(state, xwm, second, first.clone());
        let replaced = on_output(state);
        XwmHandler::unmapped_window(state, xwm, first);
        [replaced, on_output(state)]
    });
    assert_eq!(replaced, 1, "the replaced surface stayed on the output");
    assert_eq!(unmapped, 0, "the unmapped window stayed on the output");
}

/// N265 (A120): an X11 window that takes no clicks (an overlay) still has the
/// pointer as far as the Floor goes: XWayland finds the X11 window that takes
/// them, which may be the one below, and cannot without the pointer.
#[test]
fn n265_an_x11_window_without_input_leaves_the_choice_to_xwayland() {
    use x11rb::protocol::shape::{ConnectionExt as _, SK, SO};
    use x11rb::protocol::xproto::ClipOrdering;

    let floor = Floor::start();
    let Some(conn) = floor.x11() else {
        return;
    };
    let window = conn.generate_id().expect("id");
    // Without a frame of the window manager's, as overlays are: XWayland
    // tells only of the outermost window's shape.
    x11_window_with(&conn, window, CreateWindowAux::new().override_redirect(1));
    floor.until("the window", |state| state.windows.iter().any(|w| w.mapped));
    let (order, kind) = (ClipOrdering::UNSORTED, SK::INPUT);
    conn.shape_rectangles(SO::SET, kind, order, window, 0, 0, &[])
        .expect("shaped");
    // XWayland says its shape with the window's next picture.
    conn.clear_area(false, window, 0, 0, 0, 0).expect("drawn");
    conn.flush().expect("flush");
    floor.until("a window that takes nothing", |state| {
        let window = state.windows.iter().find(|w| w.mapped);
        window.is_some_and(|w| {
            with_states(w.surface.as_ref().expect("surface"), |states| {
                let mut attributes = states.cached_state.get::<SurfaceAttributes>();
                let region = attributes.current().input_region.as_ref();
                region.is_some_and(|region| !region.contains((5, 5)))
            })
        })
    });
    let has_it = floor.ask(|state| {
        let window = state.windows.iter().position(|w| w.mapped);
        state
            .pointer_target(window.expect("open"), (5.0, 5.0))
            .is_some()
    });
    assert!(has_it);
}
