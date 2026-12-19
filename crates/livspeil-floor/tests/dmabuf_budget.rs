// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later
#![cfg(target_os = "linux")]

//! The DMA-BUF budget (A77), with a real Wayland client over a socket
//! pair: its limits follow the graphics memory Live gives, Live is told
//! once when an app has no room, and what was refused shows once there is.
//! Case ids are those of `docs/test-plan.md`, section N.

use std::{
    fs::File,
    os::{fd::AsFd, unix::net::UnixStream},
    sync::mpsc::Receiver,
    time::{Duration, Instant},
};

use livspeil_floor::{
    DmabufLayout,
    server::{FromFloor, Server, ServerOptions, SurfaceContent, ToFloor, WindowId, XwaylandPolicy},
    testclient::{ClientConfig, TestClient},
};
use wayland_client::{
    Connection, EventQueue, Proxy,
    protocol::{wl_buffer::WlBuffer, wl_surface::WlSurface},
};

/// The render node the fixture offers as Live's, and the one layout it
/// imports: DRM `ARGB8888`, linear, up to 4096 pixels a side.
const RENDER_DEV: u64 = (226 << 8) | 128;
const ARGB: u32 = 0x3432_5241;
const LINEAR: u64 = 0;

/// A buffer of 4096 by 4096 pixels: 64 MiB, the share of one app when the
/// GPU has [`SMALL_GPU`], and half of the total.
const WIDTH: i32 = 4096;
const HEIGHT: i32 = 4096;
const STRIDE: u32 = 4096 * 4;
const SMALL_GPU: u64 = 256 << 20;

/// A client and its queue.
struct App {
    client: TestClient,
    queue: EventQueue<TestClient>,
}

impl App {
    fn roundtrip(&mut self) {
        self.queue.roundtrip(&mut self.client).expect("roundtrip");
    }

    /// A new full-size GPU buffer on its own file, committed to the window.
    fn commit_new(&mut self) -> WlBuffer {
        let surface = self.client.window_surface().clone();
        self.commit_new_to(&surface)
    }

    /// As [`App::commit_new`], to `surface`.
    fn commit_new_to(&mut self, surface: &WlSurface) -> WlBuffer {
        let qh = self.queue.handle();
        let plane = plane();
        self.client
            .attach_dmabuf_to(
                &qh,
                surface,
                plane.as_fd(),
                WIDTH,
                HEIGHT,
                STRIDE,
                ARGB,
                LINEAR,
            )
            .expect("dmabuf buffer")
    }

    /// Whether the server gave `buffer` back.
    fn has_back(&self, buffer: &WlBuffer) -> bool {
        self.client.released.contains(&buffer.id())
    }
}

/// What Live was told of a refused window: its title and application id,
/// and whether the app's own share was full.
type Refused = (String, String, bool);

/// A server, its clients, and what Live was told.
struct Fx {
    server: Server,
    rx: Receiver<FromFloor>,
    apps: Vec<App>,
    /// The windows open, in the order they opened.
    open: Vec<WindowId>,
    /// The number of each GPU buffer sent, in the order first sent.
    sent: Vec<u64>,
    refused: Vec<Refused>,
}

impl Fx {
    /// A server whose Live's GPU has `memory` (or does not say), and a
    /// client with its window open.
    fn new(memory: Option<u64>) -> Self {
        let (server, rx) = Server::start(
            ServerOptions {
                output: (1280, 800),
                scale: 1.0,
                listen: false,
                xwayland: false,
                xwayland_policy: XwaylandPolicy::default(),
                presentation: false,
                layer_shell: false,
                text_input: false,
                unrefreshed_answer: Duration::from_secs(600),
            },
            || {},
        )
        .expect("server");
        let mut fx = Fx {
            server,
            rx,
            apps: Vec::new(),
            open: Vec::new(),
            sent: Vec::new(),
            refused: Vec::new(),
        };
        fx.offer(memory);
        fx.connect("first");
        fx
    }

    /// Live's GPU is made (again), with `memory`.
    fn offer(&self, memory: Option<u64>) {
        self.server.send(ToFloor::Dmabuf {
            render_node: RENDER_DEV,
            layouts: vec![DmabufLayout {
                format: ARGB,
                modifier: LINEAR,
                plane_count: 1,
                max_width: 4096,
                max_height: 4096,
            }],
            memory,
        });
    }

    /// A [`SMALL_GPU`] whose whole budget two apps hold, a share each.
    fn full() -> Self {
        let mut fx = Fx::new(Some(SMALL_GPU));
        fx.fill(0);
        let second = fx.connect("second");
        fx.fill(second);
        fx
    }

    /// One more client, its window titled `title` and open.
    fn connect(&mut self, title: &str) -> usize {
        let (ours, theirs) = UnixStream::pair().expect("socket pair");
        self.server.send(ToFloor::AddClient(ours));
        let conn = Connection::from_socket(theirs).expect("connection");
        let config = ClientConfig {
            title: title.to_owned(),
            ..ClientConfig::default()
        };
        let (client, queue) = TestClient::new(&conn, config).expect("client");
        self.apps.push(App { client, queue });
        let windows = self.apps.len();
        self.until("the window opens", |fx| {
            fx.open.len() == windows && fx.apps[windows - 1].client.dmabuf.is_some()
        });
        windows - 1
    }

    /// Take what the server said; Live gives every frame back at once.
    fn receive(&mut self) {
        while let Ok(message) = self.rx.try_recv() {
            match message {
                FromFloor::Opened { window, .. } => self.open.push(window),
                FromFloor::Closed(window) => self.open.retain(|w| *w != window),
                FromFloor::NoRoom {
                    title,
                    app_id,
                    of_app,
                    ..
                } => self.refused.push((title, app_id, of_app)),
                FromFloor::Frame { window, frame } => {
                    for part in &frame.parts {
                        if let SurfaceContent::Buffer(buffer) = &part.content
                            && !self.sent.contains(&buffer.id)
                        {
                            self.sent.push(buffer.id);
                        }
                    }
                    self.server
                        .send(ToFloor::SurfaceFrameDone { window, frame });
                }
                _ => {}
            }
        }
    }

    fn step(&mut self) {
        for app in &mut self.apps {
            app.roundtrip();
        }
        self.receive();
    }

    /// Talk until `done` holds; a protocol error fails.
    fn until(&mut self, what: &str, done: impl Fn(&Self) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !done(self) {
            assert!(Instant::now() < deadline, "never came: {what}");
            self.step();
        }
    }

    /// Talk a while, for what should not come.
    fn settle(&mut self) {
        for _ in 0..20 {
            self.step();
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    /// App `i`'s window shows a full-size buffer: its whole share of a
    /// [`SMALL_GPU`].
    fn fill(&mut self, i: usize) -> WlBuffer {
        let sent = self.sent.len();
        let buffer = self.apps[i].commit_new();
        self.until("the buffer that fills the share", |fx| {
            fx.sent.len() == sent + 1
        });
        buffer
    }
}

/// A sparse file as large as one buffer's plane, already unlinked.
fn plane() -> File {
    static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let name = format!("livspeil-dmabuf-budget-{}-{n}", std::process::id());
    let path = std::env::temp_dir().join(name);
    let file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .open(&path)
        .expect("temp file");
    let _ = std::fs::remove_file(&path);
    file.set_len(u64::from(STRIDE) * HEIGHT as u64)
        .expect("size");
    file
}

/// Whether a second full-size buffer of one window reaches Live while the
/// first is still the app's, on a GPU with `memory`.
fn second_buffer_shown(memory: Option<u64>) -> bool {
    let mut fx = Fx::new(memory);
    fx.fill(0);
    fx.apps[0].commit_new();
    fx.settle();
    fx.sent.len() == 2
}

/// N183 (A77): the DMA-BUF budget follows the GPU's memory. With 256 MiB
/// an app's share is 64 MiB, one buffer of 4096 by 4096; without a word
/// on the memory it is 512 MiB, and the second buffer fits too.
#[test]
fn n183_the_budget_follows_the_gpus_memory() {
    assert!(
        second_buffer_shown(None),
        "unknown memory keeps room for two"
    );
    assert!(
        !second_buffer_shown(Some(SMALL_GPU)),
        "a small GPU's share holds one"
    );
}

/// What Live was told of window `title`.
fn refused(title: &str, of_app: bool) -> Refused {
    const APP_ID: &str = "org.livspeil.floor-test-client";
    (title.to_owned(), APP_ID.to_owned(), of_app)
}

/// N185 (A77): Live is told once that an app's share is full, however many
/// buffers it commits after.
#[test]
fn n185_an_app_past_its_share_is_told_once() {
    let mut fx = Fx::new(Some(SMALL_GPU));
    fx.fill(0);
    for _ in 0..30 {
        fx.apps[0].commit_new();
        fx.step();
    }
    fx.settle();
    assert_eq!(fx.refused, [refused("first", true)]);
    assert_eq!(fx.sent.len(), 1, "none of them fits");
}

/// N185: Live is told once that the total is full, whichever apps are
/// refused.
#[test]
fn n185_a_full_total_is_told_once_for_all_apps() {
    let mut fx = Fx::full();
    for title in ["third", "fourth"] {
        let app = fx.connect(title);
        for _ in 0..30 {
            fx.apps[app].commit_new();
            fx.step();
        }
    }
    fx.settle();
    assert_eq!(fx.refused, [refused("third", false)]);
    assert_eq!(fx.sent.len(), 2, "none of them fits");
}

/// N190 (A77): a client that connects, is refused and leaves, over and
/// over, is a new app each time; Live is told once all the same.
#[test]
fn n190_connecting_again_does_not_repeat_the_message() {
    let mut fx = Fx::new(Some(SMALL_GPU));
    for _ in 0..10 {
        let app = fx.connect("again");
        fx.fill(app);
        fx.apps[app].commit_new();
        fx.settle();
        drop(fx.apps.remove(app));
        fx.until("its window closes", |fx| fx.open.len() == 1);
    }
    assert_eq!(fx.refused, [refused("again", true)]);
}

/// N186 (A77): the buffer a window was refused shows once there is room,
/// without another commit, as an app that drew once would never send one.
#[test]
fn n186_a_refused_buffer_shows_once_there_is_room() {
    let mut fx = Fx::new(Some(SMALL_GPU));
    let first = fx.fill(0);
    let refused = fx.apps[0].commit_new();
    fx.settle();
    assert_eq!(fx.sent.len(), 1);
    assert!(!fx.apps[0].has_back(&refused), "it waits");
    first.destroy();
    fx.until("the refused buffer shows", |fx| fx.sent.len() == 2);
}

/// N186: a window that had no picture yet opens once another app leaves
/// the room.
#[test]
fn n186_a_window_refused_before_it_opened_opens_once_an_app_leaves() {
    let mut fx = Fx::full();
    let third = fx.connect("third");
    fx.apps[third].client.unmap();
    fx.until("it closes", |fx| fx.open.len() == 2);
    fx.apps[third].commit_new();
    fx.settle();
    assert_eq!((fx.open.len(), fx.sent.len()), (2, 2), "no room for it");

    drop(fx.apps.remove(0));
    fx.until("the window opens with its buffer", |fx| fx.sent.len() == 3);
    assert_eq!(fx.open.len(), 2, "one left, one opened");
}

/// N186: a child surface's refused buffer shows once there is room too.
#[test]
fn n186_a_refused_child_surface_shows_once_there_is_room() {
    let mut fx = Fx::full();
    let third = fx.connect("third");
    let qh = fx.apps[third].queue.handle();
    let child = fx.apps[third]
        .client
        .create_subsurface(&qh, (0, 0))
        .expect("subsurface");
    fx.settle();
    fx.apps[third].commit_new_to(&child);
    fx.settle();
    assert_eq!(fx.sent.len(), 2, "no room for the child");
    drop(fx.apps.remove(0));
    fx.until("the child's buffer shows", |fx| fx.sent.len() == 3);
}

/// N186: it shows once the limits are raised too (Live's GPU was made
/// again and has more memory).
#[test]
fn n186_a_refused_buffer_shows_once_the_limits_are_raised() {
    let mut fx = Fx::new(Some(SMALL_GPU));
    fx.fill(0);
    fx.apps[0].commit_new();
    fx.settle();
    assert_eq!(fx.sent.len(), 1, "no room for the second");
    fx.offer(Some(2 * SMALL_GPU));
    fx.until("the refused buffer shows", |fx| fx.sent.len() == 2);
}

/// N186: a buffer waiting on two surfaces goes back to its app once both
/// are past it, and once only.
#[test]
fn n186_a_buffer_waiting_on_two_surfaces_stays_for_the_other() {
    let mut fx = Fx::new(Some(SMALL_GPU));
    fx.fill(0);
    let qh = fx.apps[0].queue.handle();
    let child = fx.apps[0]
        .client
        .create_subsurface(&qh, (0, 0))
        .expect("subsurface");
    let both = fx.apps[0].commit_new();
    child.attach(Some(&both), 0, 0);
    child.damage_buffer(0, 0, WIDTH, HEIGHT);
    child.commit();
    fx.settle();

    let child_only = fx.apps[0].commit_new_to(&child);
    fx.settle();
    assert!(!fx.apps[0].has_back(&both), "the root still waits for it");
    fx.apps[0].commit_new();
    fx.until("it is back", |fx| fx.apps[0].has_back(&both));

    // Both surfaces go at once.
    let root = fx.apps[0].client.window_surface().clone();
    for surface in [&root, &child] {
        surface.attach(Some(&child_only), 0, 0);
        surface.damage_buffer(0, 0, WIDTH, HEIGHT);
        surface.commit();
    }
    fx.settle();
    assert!(!fx.apps[0].has_back(&child_only), "it waits again");
    root.destroy();
    fx.settle();
    let back = &fx.apps[0].client.released;
    let times = back.iter().filter(|&id| *id == child_only.id()).count();
    assert_eq!(times, 1, "back once");
}

/// N186: only the newest refused buffer waits, and nothing waits for a
/// window that shows something else, or nothing, since.
#[test]
fn n186_a_buffer_out_of_date_goes_back_to_its_app() {
    let mut fx = Fx::new(Some(SMALL_GPU));
    let first = fx.fill(0);
    let older = fx.apps[0].commit_new();
    let newer = fx.apps[0].commit_new();
    fx.until("the older is back", |fx| fx.apps[0].has_back(&older));
    assert!(!fx.apps[0].has_back(&newer), "the newest waits");

    // The window shows shared memory: what waited is out of date.
    let qh = fx.apps[0].queue.handle();
    fx.apps[0].client.draw_now(&qh);
    fx.until("the newer is back", |fx| fx.apps[0].has_back(&newer));

    // The window closes.
    let last = fx.apps[0].commit_new();
    fx.apps[0].client.unmap();
    fx.until("the last is back", |fx| fx.apps[0].has_back(&last));

    // The app destroys the one that waits: nothing of it is left to show.
    let destroyed = fx.apps[0].commit_new();
    fx.settle();
    destroyed.destroy();
    first.destroy();
    fx.settle();
    assert_eq!(fx.sent.len(), 1, "none of them showed");
}
