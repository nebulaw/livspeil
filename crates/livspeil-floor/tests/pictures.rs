// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later
#![cfg(target_os = "linux")]

//! What a client's shared-memory pictures are charged to its budget, read
//! from the server's own report ([`ToFloor::Inspect`]) with a real Wayland client
//! over a socket pair: a picture lent to Live is charged until Live gives it
//! back, once, whatever happened to what it showed. Case ids are those of
//! `docs/test-plan.md`, section N.

use std::{
    os::fd::AsFd,
    os::unix::net::UnixStream,
    sync::mpsc::Receiver,
    time::{Duration, Instant},
};

use livspeil_floor::{
    DmabufLayout,
    server::{
        FromFloor, MAX_SHM_BYTES_PER_APP, Server, ServerOptions, SurfaceContent, SurfaceFrame,
        SurfacePart, SurfacePartId, ToFloor, WindowId, XwaylandPolicy,
    },
    testclient::{ClientConfig, LayerClientConfig, LayerTestClient, TestClient},
};
use wayland_client::{
    Connection, Dispatch, EventQueue, Proxy, QueueHandle, delegate_noop,
    globals::{GlobalListContents, registry_queue_init},
    protocol::{
        wl_buffer::WlBuffer,
        wl_compositor::WlCompositor,
        wl_registry::{self, WlRegistry},
        wl_seat::WlSeat,
        wl_shm::{self, WlShm},
        wl_shm_pool::WlShmPool,
        wl_surface::WlSurface,
    },
};
use wayland_protocols_misc::zwp_input_method_v2::client::{
    zwp_input_method_manager_v2::ZwpInputMethodManagerV2,
    zwp_input_method_v2::{self, ZwpInputMethodV2},
    zwp_input_popup_surface_v2::ZwpInputPopupSurfaceV2,
};

/// The render node the fixture offers as Live's (226:128, `dev_t`), and the
/// one layout it imports: DRM `ARGB8888`, linear.
const RENDER_DEV: u64 = (226 << 8) | 128;
const ARGB: u32 = 0x3432_5241;
const LINEAR: u64 = 0;

/// A server, one client of it, and the frames its Live holds: none goes back
/// unless a test gives it back.
struct Fx<C> {
    server: Server,
    rx: Receiver<FromFloor>,
    client: C,
    queue: EventQueue<C>,
    held: Vec<(WindowId, SurfaceFrame)>,
    closed: Vec<WindowId>,
    gone: usize,
    report: Option<livspeil_inspect::Inspection>,
}

/// What the server reports it holds in shared memory.
#[derive(Debug, PartialEq, Eq)]
struct Charged {
    /// The pictures lent to Live.
    lent: usize,
    /// What each client with any is charged, as reported. A client charged
    /// nothing is not listed, however little it is charged otherwise.
    clients: Vec<String>,
}

impl Charged {
    const NOTHING: Charged = Charged {
        lent: 0,
        clients: Vec::new(),
    };
}

fn connect(server: &Server) -> Connection {
    let (ours, theirs) = UnixStream::pair().expect("socket pair");
    server.send(ToFloor::AddClient(ours));
    Connection::from_socket(theirs).expect("connection")
}

fn fx<C>(new: impl FnOnce(&Connection) -> (C, EventQueue<C>)) -> Fx<C> {
    let (server, rx) = Server::start(
        ServerOptions {
            output: (1280, 800),
            scale: 1.0,
            listen: false,
            xwayland: false,
            xwayland_policy: XwaylandPolicy::default(),
            presentation: false,
            layer_shell: true,
            text_input: true,
            unrefreshed_answer: Duration::from_secs(600),
        },
        || {},
    )
    .expect("server");
    server.send(ToFloor::Dmabuf {
        render_node: RENDER_DEV,
        layouts: vec![DmabufLayout {
            format: ARGB,
            modifier: LINEAR,
            plane_count: 1,
            max_width: 4096,
            max_height: 4096,
        }],
        memory: None,
    });
    let (client, queue) = new(&connect(&server));
    Fx {
        server,
        rx,
        client,
        queue,
        held: Vec::new(),
        closed: Vec::new(),
        gone: 0,
        report: None,
    }
}

/// A client without decorations, so its window's role can be destroyed alone.
fn window_fx() -> Fx<TestClient> {
    let cfg = ClientConfig {
        decorations: false,
        ..ClientConfig::default()
    };
    fx(|conn| TestClient::new(conn, cfg).expect("client"))
}

/// An unlinked file as large as the fixture's window.
fn tempfile() -> std::fs::File {
    static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let name = format!("livspeil-pictures-{}-{n}", std::process::id());
    let path = std::env::temp_dir().join(name);
    let file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .open(&path)
        .expect("temp file");
    let _ = std::fs::remove_file(&path);
    file.set_len(480 * 300 * 4).expect("size");
    file
}

/// How many of `frame`'s parts carry a picture.
fn pictures(frame: &SurfaceFrame) -> usize {
    let is_picture = |part: &&SurfacePart| matches!(part.content, SurfaceContent::Picture(_));
    frame.parts.iter().filter(is_picture).count()
}

/// The size of `frame`'s root picture.
fn root_size(frame: &SurfaceFrame) -> (u32, u32) {
    match &frame.parts[0].content {
        SurfaceContent::Picture(picture) => (picture.width, picture.height),
        other => panic!("the root carries no picture: {other:?}"),
    }
}

/// `frame` once more, as a Live that gives it back twice would hold it.
fn again(frame: &SurfaceFrame) -> SurfaceFrame {
    let part = |part: &SurfacePart| SurfacePart {
        id: part.id,
        offset: part.offset,
        layout: part.layout,
        content: match &part.content {
            SurfaceContent::Picture(picture) => SurfaceContent::Picture(picture.clone()),
            SurfaceContent::Buffer(_) | SurfaceContent::Keep => SurfaceContent::Keep,
        },
    };
    SurfaceFrame {
        generation: frame.generation,
        root: frame.root,
        parts: frame.parts.iter().map(part).collect(),
        aside: Vec::new(),
    }
}

impl<C> Fx<C> {
    fn receive(&mut self) {
        while let Ok(message) = self.rx.try_recv() {
            match message {
                FromFloor::Frame { window, frame } => self.held.push((window, frame)),
                FromFloor::Closed(window) => self.closed.push(window),
                FromFloor::Disconnected(_) => self.gone += 1,
                FromFloor::Inspection(report) => self.report = Some(report),
                _ => {}
            }
        }
    }

    /// Talk until `done` holds; a protocol error fails.
    fn until(&mut self, what: &str, done: impl Fn(&Self) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !done(self) {
            assert!(Instant::now() < deadline, "never came: {what}");
            self.queue.roundtrip(&mut self.client).expect("roundtrip");
            self.receive();
        }
    }

    /// Wait until `done` holds of what the server said, without the client.
    fn told(&mut self, what: &str, done: impl Fn(&Self) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !done(self) {
            assert!(Instant::now() < deadline, "never told: {what}");
            std::thread::sleep(Duration::from_millis(1));
            self.receive();
        }
    }

    /// The first frame with `parts` parts and a picture, taken from Live's
    /// hands. Live gives back the smaller ones it got meanwhile (a tree's
    /// first frame waits for the root's picture).
    fn frame(&mut self, parts: usize) -> (WindowId, SurfaceFrame) {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let held = std::mem::take(&mut self.held);
            for (window, frame) in held {
                if frame.parts.len() == parts && pictures(&frame) > 0 {
                    return (window, frame);
                }
                assert!(frame.parts.len() <= parts, "a larger frame: {frame:?}");
                self.give_back((window, frame));
            }
            assert!(Instant::now() < deadline, "no frame of {parts} parts");
            self.queue.roundtrip(&mut self.client).expect("roundtrip");
            self.receive();
        }
    }

    fn give_back(&self, (window, frame): (WindowId, SurfaceFrame)) {
        self.server
            .send(ToFloor::SurfaceFrameDone { window, frame });
    }

    /// Give back every frame held.
    fn give_back_all(&mut self) {
        for frame in std::mem::take(&mut self.held) {
            self.give_back(frame);
        }
    }

    /// What the server reports, after everything sent to it so far.
    fn charged(&mut self) -> Charged {
        self.report = None;
        self.server.send(ToFloor::Inspect);
        self.told("the report", |fx| fx.report.is_some());
        let report = self.report.take().expect("a report");
        let rows = report.rows();
        let at = |label: &str| {
            rows.iter()
                .position(|row| row.label == label)
                .unwrap_or_else(|| panic!("no row {label:?}"))
        };
        let shared = at("shared memory held");
        Charged {
            lent: rows[at("pictures lent to Live")]
                .value
                .parse()
                .expect("a count"),
            clients: rows[shared + 1..]
                .iter()
                .take_while(|row| row.depth > rows[shared].depth)
                .map(|row| row.value.clone())
                .collect(),
        }
    }
}

impl Fx<TestClient> {
    /// Open a menu of `size` and return the frame that shows it first.
    fn menu(&mut self, size: (u32, u32)) -> (WindowId, SurfaceFrame) {
        let qh = self.queue.handle();
        self.client
            .create_popup(&qh, size, (30, 20))
            .expect("xdg popup");
        // The window drew nothing new: the next picture is the menu's.
        self.frame(1)
    }
}

/// N140 (A69): a menu closed while Live holds the frame that shows it. The
/// frame's return leaves nothing lent, and the window's own picture is all
/// its client is charged: nothing once that window is unmapped.
fn a_closed_menu_settles(close: impl FnOnce(&mut TestClient)) {
    let mut fx = window_fx();
    let root = fx.frame(1);
    fx.give_back(root);
    let shown = fx.menu((80, 40));
    close(&mut fx.client);
    fx.until("the menu closed", |fx| fx.closed == [shown.0]);
    fx.give_back(shown);
    fx.give_back_all();
    assert_eq!(
        fx.charged().lent,
        0,
        "the closed menu's picture is still lent"
    );
    fx.closed.clear();
    fx.client.unmap();
    fx.until("the window closed", |fx| !fx.closed.is_empty());
    assert_eq!(fx.charged(), Charged::NOTHING);
}

#[test]
fn n140_a_menu_closed_while_its_picture_is_out_is_charged_until_the_return() {
    a_closed_menu_settles(TestClient::destroy_popup);
}

#[test]
fn n140_a_menu_closed_by_its_role_while_its_picture_is_out_is_settled() {
    a_closed_menu_settles(|client| drop(client.drop_popup_role()));
}

/// N141 (A69): a window unmapped while Live holds its picture.
#[test]
fn n141_a_window_unmapped_while_its_picture_is_out_is_charged_until_the_return() {
    let mut fx = window_fx();
    let out = fx.frame(1);
    fx.client.unmap();
    fx.until("the window closed", |fx| !fx.closed.is_empty());
    let while_out = fx.charged();
    assert_eq!(while_out.lent, 1);
    assert_eq!(while_out.clients.len(), 1, "Live still holds the picture");
    fx.give_back(out);
    assert_eq!(fx.charged(), Charged::NOTHING);
}

/// N142 (A69): a subsurface unmapped, or destroyed, while Live holds the
/// frame with its picture.
fn a_lost_child_settles(
    lose: impl FnOnce(&mut TestClient, &wayland_client::protocol::wl_surface::WlSurface),
) {
    let mut fx = window_fx();
    let root = fx.frame(1);
    fx.give_back(root);
    let qh = fx.queue.handle();
    let child = fx
        .client
        .create_subsurface(&qh, (16, 12))
        .expect("wl_subcompositor");
    fx.client.draw_subsurface(&child, &qh, (220, 140), 190);
    let shown = fx.frame(2);
    lose(&mut fx.client, &child);
    fx.until("the window without it", |fx| {
        fx.held.iter().any(|(_, frame)| frame.parts.len() == 1)
    });
    fx.give_back(shown);
    fx.give_back_all();
    assert_eq!(fx.charged().lent, 0);
    fx.client.unmap();
    fx.until("the window closed", |fx| !fx.closed.is_empty());
    assert_eq!(fx.charged(), Charged::NOTHING);
}

#[test]
fn n142_a_subsurface_unmapped_while_its_picture_is_out_is_settled() {
    a_lost_child_settles(|client, child| client.unmap_subsurface(child));
}

#[test]
fn n142_a_subsurface_destroyed_while_its_picture_is_out_is_settled() {
    a_lost_child_settles(TestClient::destroy_subsurface);
}

/// N143 (A69): the role alone is destroyed, the surface stays, and the server
/// has the picture: the window is gone, and so is its charge.
#[test]
fn n143_a_toplevel_destroyed_under_a_returned_picture_is_charged_nothing() {
    let mut fx = window_fx();
    let root = fx.frame(1);
    fx.give_back(root);
    assert_eq!(
        fx.charged().clients.len(),
        1,
        "the server keeps the picture"
    );
    fx.client.drop_role();
    fx.until("the window closed", |fx| !fx.closed.is_empty());
    assert_eq!(fx.charged(), Charged::NOTHING);
}

#[test]
fn n143_a_layer_surface_destroyed_under_a_returned_picture_is_charged_nothing() {
    let mut fx =
        fx(|conn| LayerTestClient::new(conn, LayerClientConfig::default()).expect("layer client"));
    let root = fx.frame(1);
    fx.give_back(root);
    assert_eq!(
        fx.charged().clients.len(),
        1,
        "the server keeps the picture"
    );
    fx.client.drop_role();
    fx.until("the layer surface closed", |fx| !fx.closed.is_empty());
    assert_eq!(fx.charged(), Charged::NOTHING);
}

/// N143: the same with the picture out: charged until it is back.
#[test]
fn n143_a_toplevel_destroyed_while_its_picture_is_out_is_charged_until_the_return() {
    let mut fx = window_fx();
    let out = fx.frame(1);
    fx.client.drop_role();
    fx.until("the window closed", |fx| !fx.closed.is_empty());
    assert_eq!(fx.charged().lent, 1);
    assert_eq!(
        fx.charged().clients.len(),
        1,
        "Live still holds the picture"
    );
    fx.give_back(out);
    assert_eq!(fx.charged(), Charged::NOTHING);
}

/// N144 (A69): a frame given back twice settles once: the second return
/// neither frees the picture lent since nor lets the next commit by it.
#[test]
fn n144_a_picture_returned_twice_is_settled_once() {
    let mut fx = window_fx();
    let first = fx.frame(1);
    fx.give_back((first.0, again(&first.1)));
    let qh = fx.queue.handle();
    fx.client.paint(&qh, (0, 0, 480, 300), |_, _| 50);
    let second = fx.frame(1);
    let before = fx.charged();
    assert_eq!(before.lent, 1);
    fx.give_back(first);
    assert_eq!(
        fx.charged(),
        before,
        "the old return settled the new lending"
    );
    fx.give_back(second);
    fx.client.unmap();
    fx.until("the window closed", |fx| !fx.closed.is_empty());
    assert_eq!(fx.charged(), Charged::NOTHING);
}

/// N144: a lending is given back by the window it was lent for: a frame that
/// names another leaves it out.
#[test]
fn n144_a_picture_returned_for_another_window_stays_lent() {
    let mut fx = window_fx();
    let (window, frame) = fx.frame(1);
    fx.give_back((WindowId(window.0 + 1), again(&frame)));
    assert_eq!(fx.charged().lent, 1);
    fx.give_back((window, frame));
    assert_eq!(fx.charged().lent, 0);
}

/// N145 (A69): a client that disconnects with the pictures of its six
/// subsurfaces out. They stay charged to the total while
/// Live holds them, and nothing is charged once they are back.
#[test]
fn n145_a_gone_clients_pictures_are_charged_until_each_is_back() {
    let mut fx = window_fx();
    let root = fx.frame(1);
    let qh = fx.queue.handle();
    for at in 0..6 {
        let child = fx
            .client
            .create_subsurface(&qh, (at * 20, 10))
            .expect("wl_subcompositor");
        fx.client.draw_subsurface(&child, &qh, (200, 200), 190);
    }
    fx.queue.roundtrip(&mut fx.client).expect("roundtrip");
    fx.give_back(root);
    let tree = fx.frame(7);
    let out = pictures(&tree.1);
    assert!(out >= 6, "every subsurface's picture is out");

    // The client goes; another keeps the fixture talking.
    let (client, queue) =
        TestClient::new(&connect(&fx.server), ClientConfig::default()).expect("client");
    drop(std::mem::replace(&mut fx.queue, queue));
    drop(std::mem::replace(&mut fx.client, client));
    fx.told("the client's end", |fx| fx.gone == 1);
    let other = fx.frame(1);
    fx.give_back(other);
    let held = fx.charged();
    assert_eq!(held.lent, out);
    assert_eq!(held.clients.len(), 2, "the gone client's and the other's");
    fx.give_back(tree);
    let left = fx.charged();
    assert_eq!(left.lent, 0);
    assert_eq!(left.clients.len(), 1, "the other client's alone");
}

/// N146 (A69): a window unmapped and mapped again while its old picture is
/// out, at another size. The late return settles the old picture alone: the
/// new one stays lent, and it is what the window goes on with.
#[test]
fn n146_a_late_return_leaves_the_window_mapped_since_alone() {
    let mut fx = window_fx();
    let old = fx.frame(1);
    fx.client.unmap();
    fx.until("the window closed", |fx| !fx.closed.is_empty());
    let qh = fx.queue.handle();
    // Mapped again, smaller.
    fx.client.size = (100, 60);
    fx.client.paint(&qh, (0, 0, 100, 60), |_, _| 80);
    let new = fx.frame(1);
    assert_eq!(new.0, old.0, "the same window");
    assert_eq!(root_size(&new.1), (100, 60));
    assert_eq!(fx.charged().lent, 2);
    fx.give_back(old);
    assert_eq!(fx.charged().lent, 1, "the new picture is still out");

    // The next commit waits for the new picture, not for the old one.
    fx.client.paint(&qh, (0, 0, 8, 8), |_, _| 90);
    for _ in 0..4 {
        fx.queue.roundtrip(&mut fx.client).expect("roundtrip");
    }
    fx.receive();
    assert!(fx.held.is_empty(), "sent while the new picture is out");
    fx.give_back(new);
    let next = fx.frame(1);
    let SurfaceContent::Picture(picture) = &next.1.parts[0].content else {
        panic!("a picture");
    };
    assert_eq!((picture.width, picture.height), (100, 60));
    // Only its damage was read into the new picture, not the old one's.
    let grey = |x: usize, y: usize| picture.pixels[(y * 100 + x) * 4];
    assert_eq!((grey(1, 1), grey(50, 50)), (90, 80));
    fx.give_back(next);
    fx.client.unmap();
    fx.until("closed again", |fx| fx.closed.len() == 2);
    assert_eq!(fx.charged(), Charged::NOTHING);
}

/// N147 (A69): menus opened and closed while out, more of them than the
/// client's whole budget would hold at once: the client is never ended, and
/// nothing is left charged.
#[test]
fn n147_menus_opened_and_closed_for_ever_stay_within_the_budget() {
    const SIDE: u32 = 2000;
    let each = (SIDE * SIDE * 4) as usize;
    let mut fx = window_fx();
    let root = fx.frame(1);
    fx.give_back(root);
    for _ in 0..=MAX_SHM_BYTES_PER_APP / each + 1 {
        let shown = fx.menu((SIDE, SIDE));
        fx.client.destroy_popup();
        fx.until("the menu closed", |fx| fx.closed == [shown.0]);
        fx.closed.clear();
        fx.give_back(shown);
        fx.give_back_all();
    }
    assert_eq!(fx.charged().lent, 0);
    fx.client.unmap();
    fx.until("the window closed", |fx| !fx.closed.is_empty());
    assert_eq!(fx.charged(), Charged::NOTHING);
}

/// N148 (A69): a window resized while its picture is out: the return settles
/// what that picture was charged, and the next is charged its own size.
#[test]
fn n148_a_resize_while_the_picture_is_out_settles_each_at_its_size() {
    let mut fx = window_fx();
    let small = fx.frame(1);
    let qh = fx.queue.handle();
    // 1024 by 1024: 4 MiB.
    fx.client.size = (1024, 1024);
    fx.client.paint(&qh, (0, 0, 1024, 1024), |_, _| 70);
    fx.queue.roundtrip(&mut fx.client).expect("roundtrip");
    fx.give_back(small);
    let large = fx.frame(1);
    assert_eq!(root_size(&large.1), (1024, 1024));
    assert_eq!(
        fx.charged(),
        Charged {
            lent: 1,
            clients: vec!["4.0 MiB".to_owned()],
        }
    );
    fx.client.size = (64, 64);
    fx.client.paint(&qh, (0, 0, 64, 64), |_, _| 70);
    fx.queue.roundtrip(&mut fx.client).expect("roundtrip");
    fx.give_back(large);
    let tiny = fx.frame(1);
    assert_eq!(root_size(&tiny.1), (64, 64));
    assert_eq!(fx.charged().clients, vec!["0.0 MiB".to_owned()]);
    fx.client.unmap();
    fx.until("the window closed", |fx| !fx.closed.is_empty());
    fx.give_back(tiny);
    assert_eq!(fx.charged(), Charged::NOTHING);
}

/// N149 (A69): a drag icon dismissed while its picture is out: Live holds
/// those bytes, so they are charged until it gives them back.
#[test]
fn n149_a_dismissed_drag_icon_is_charged_until_the_return() {
    let mut fx = window_fx();
    let root = fx.frame(1);
    let window = root.0;
    fx.give_back(root);
    let qh = fx.queue.handle();
    let at = (320.0, 240.0);
    fx.server
        .send(ToFloor::PointerPosition { x: at.0, y: at.1 });
    fx.server.send(ToFloor::PointerMotion {
        window,
        x: at.0,
        y: at.1,
        relative: None,
    });
    fx.server.send(ToFloor::PointerButton {
        button: 0x110,
        pressed: true,
    });
    fx.until("the press", |fx| fx.client.pointer_serial != 0);
    let serial = fx.client.pointer_serial;
    assert!(fx.client.start_drag(&qh, serial, (7, 9)));
    let icon = fx.frame(1);
    assert_ne!(icon.0, window);
    fx.server.send(ToFloor::PointerButton {
        button: 0x110,
        pressed: false,
    });
    fx.until("the icon closed", |fx| fx.closed.contains(&icon.0));
    assert_eq!(fx.charged().lent, 1, "Live still holds the icon's picture");
    fx.give_back(icon);
    fx.client.unmap();
    fx.until("the window closed", |fx| fx.closed.contains(&window));
    assert_eq!(fx.charged(), Charged::NOTHING);
}

/// An input method with a candidate popup.
struct Ime {
    active: bool,
}

impl Dispatch<ZwpInputMethodV2, ()> for Ime {
    fn event(
        ime: &mut Self,
        _: &ZwpInputMethodV2,
        event: zwp_input_method_v2::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if matches!(event, zwp_input_method_v2::Event::Activate) {
            ime.active = true;
        }
    }
}

impl Dispatch<WlRegistry, GlobalListContents> for Ime {
    fn event(
        _: &mut Self,
        _: &WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

delegate_noop!(Ime: ignore WlSeat);
delegate_noop!(Ime: ignore WlShm);
delegate_noop!(Ime: WlShmPool);
delegate_noop!(Ime: ignore WlBuffer);
delegate_noop!(Ime: WlCompositor);
delegate_noop!(Ime: ignore WlSurface);
delegate_noop!(Ime: ZwpInputMethodManagerV2);
delegate_noop!(Ime: ignore ZwpInputPopupSurfaceV2);

/// N155 (A69): an input method's popup dismissed, its parent having lost the
/// keyboard, while its picture is out: charged until Live gives it back.
#[test]
fn n155_a_dismissed_input_method_popup_is_charged_until_the_return() {
    let mut fx = window_fx();
    let root = fx.frame(1);
    let window = root.0;
    fx.give_back(root);
    let focus = |focused| ToFloor::KeyboardFocus { window, focused };
    fx.server.send(focus(true));
    fx.until("the keyboard", |fx| fx.client.keyboard_focus);

    let (globals, mut queue) =
        registry_queue_init::<Ime>(&connect(&fx.server)).expect("the globals");
    let qh = queue.handle();
    let seat: WlSeat = globals.bind(&qh, 1..=5, ()).expect("a seat");
    let compositor: WlCompositor = globals.bind(&qh, 1..=4, ()).expect("a compositor");
    let shm: WlShm = globals.bind(&qh, 1..=1, ()).expect("wl_shm");
    let manager: ZwpInputMethodManagerV2 = globals.bind(&qh, 1..=1, ()).expect("a manager");
    let method = manager.get_input_method(&seat, &qh, ());
    let mut ime = Ime { active: false };
    queue.roundtrip(&mut ime).expect("roundtrip");
    assert!(fx.client.enable_text_input());
    fx.queue.roundtrip(&mut fx.client).expect("roundtrip");
    let deadline = Instant::now() + Duration::from_secs(5);
    while !ime.active {
        assert!(Instant::now() < deadline, "never active");
        queue.roundtrip(&mut ime).expect("roundtrip");
    }
    let surface = compositor.create_surface(&qh, ());
    let _popup = method.get_input_popup_surface(&surface, &qh, ());
    let pool = shm.create_pool(tempfile().as_fd(), 32 * 16 * 4, &qh, ());
    let buffer = pool.create_buffer(0, 32, 16, 32 * 4, wl_shm::Format::Argb8888, &qh, ());
    surface.attach(Some(&buffer), 0, 0);
    surface.commit();
    queue.roundtrip(&mut ime).expect("roundtrip");

    let shown = fx.frame(1);
    assert_eq!(root_size(&shown.1), (32, 16));
    fx.server.send(focus(false));
    fx.until("the popup closed", |fx| fx.closed.contains(&shown.0));
    let while_out = fx.charged();
    assert_eq!(while_out.lent, 1, "Live still holds the popup's picture");
    assert_eq!(
        while_out.clients.len(),
        2,
        "the input method's and the app's"
    );
    fx.give_back(shown);
    let after = fx.charged();
    assert_eq!((after.lent, after.clients.len()), (0, 1), "the app's alone");
}

/// N151 (A69): a window goes over to GPU buffers while its picture is out.
/// Nothing shows that picture once it is back, so it is not kept, and not
/// charged.
#[test]
fn n151_a_picture_replaced_by_a_gpu_buffer_is_not_kept_on_its_return() {
    let mut fx = window_fx();
    let (window, picture) = fx.frame(1);
    let qh = fx.queue.handle();
    let plane = tempfile();
    fx.client
        .attach_dmabuf(&qh, plane.as_fd(), 480, 300, 480 * 4, ARGB, LINEAR)
        .expect("linux-dmabuf");
    fx.until("the GPU buffer", |fx| {
        fx.held
            .iter()
            .any(|(_, frame)| matches!(frame.parts[0].content, SurfaceContent::Buffer(_)))
    });
    fx.give_back((window, picture));
    assert_eq!(fx.charged(), Charged::NOTHING);
}

/// The window's picture is out, then a GPU buffer is committed. Returns the
/// frame with the picture.
fn gpu_commit_while_out(fx: &mut Fx<TestClient>) -> (WindowId, SurfaceFrame) {
    let out = fx.frame(1);
    let plane = tempfile();
    let qh = fx.queue.handle();
    fx.client
        .attach_dmabuf(&qh, plane.as_fd(), 480, 300, 480 * 4, ARGB, LINEAR)
        .expect("linux-dmabuf");
    fx.queue.roundtrip(&mut fx.client).expect("roundtrip");
    out
}

/// N153 (A69): a GPU buffer, then a shared-memory one that changes a corner
/// of it, both committed while the window's picture is out. That picture is
/// older than the GPU buffer, so the corner cannot be read into it: the
/// window's next picture is read whole.
#[test]
fn n153_a_picture_older_than_a_gpu_buffer_is_not_drawn_on() {
    let mut fx = window_fx();
    let out = gpu_commit_while_out(&mut fx);
    let qh = fx.queue.handle();
    fx.client.paint(&qh, (0, 0, 8, 8), |_, _| 60);
    fx.queue.roundtrip(&mut fx.client).expect("roundtrip");
    fx.receive();
    fx.held.clear();
    fx.give_back(out);
    let (_, next) = fx.frame(1);
    let SurfaceContent::Picture(picture) = &next.parts[0].content else {
        panic!("a picture");
    };
    let grey = |x: usize, y: usize| picture.pixels[(y * 480 + x) * 4];
    assert_eq!((grey(1, 1), grey(200, 200)), (60, 60));
}

/// N153: a shared-memory buffer waits for the picture that is out, then a
/// GPU buffer is committed. The GPU buffer is the window's content: the one
/// before it goes back at once, and is not shown when the picture returns.
#[test]
fn n153_a_gpu_buffer_replaces_the_buffer_that_waited() {
    let mut fx = window_fx();
    let out = fx.frame(1);
    let qh = fx.queue.handle();
    let waiting = fx
        .client
        .raw_buffer(&qh, &tempfile(), 480 * 300 * 4, 480, 300, 480 * 4);
    fx.client.attach(&waiting, 480, 300);
    let plane = tempfile();
    fx.client
        .attach_dmabuf(&qh, plane.as_fd(), 480, 300, 480 * 4, ARGB, LINEAR)
        .expect("linux-dmabuf");
    fx.until("the GPU buffer", |fx| !fx.held.is_empty());
    fx.held.clear();
    fx.give_back(out);
    assert_eq!(fx.charged(), Charged::NOTHING, "the older buffer was read");
    assert!(fx.held.is_empty(), "the older buffer is shown");
    fx.until("its release", |fx| {
        fx.client.released.contains(&waiting.id())
    });
}

/// N154 (A69): a buffer waits for the window's picture when the window's role
/// is destroyed: its client has it back.
#[test]
fn n154_a_buffer_that_waited_is_released_with_the_toplevel() {
    let mut fx = window_fx();
    let out = fx.frame(1);
    let qh = fx.queue.handle();
    let waiting = fx
        .client
        .raw_buffer(&qh, &tempfile(), 480 * 300 * 4, 480, 300, 480 * 4);
    fx.client.attach(&waiting, 480, 300);
    fx.queue.roundtrip(&mut fx.client).expect("roundtrip");
    assert!(!fx.client.released.contains(&waiting.id()), "it waits");
    fx.client.drop_role();
    fx.until("its release", |fx| {
        fx.client.released.contains(&waiting.id())
    });
    fx.give_back(out);
    assert_eq!(fx.charged(), Charged::NOTHING);
}

/// The part ids of a returned frame are not what settles it: the lending is.
#[test]
fn n144_a_returned_frame_with_wrong_part_ids_is_settled_by_its_lending() {
    let mut fx = window_fx();
    let (window, mut frame) = fx.frame(1);
    frame.parts[0].id = SurfacePartId(9_999);
    fx.give_back((window, frame));
    assert_eq!(fx.charged().lent, 0);
}
