// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later
#![cfg(target_os = "linux")]

//! The DMA-BUF budget (A77), with a real Wayland client over a socket
//! pair: its limits follow the graphics memory Live gives. Case ids are
//! those of `docs/test-plan.md`, section N.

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
use wayland_client::{Connection, EventQueue, protocol::wl_buffer::WlBuffer};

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

/// A server, one client of it, and the GPU buffers Live was sent.
struct Fx {
    server: Server,
    rx: Receiver<FromFloor>,
    client: TestClient,
    queue: EventQueue<TestClient>,
    window: Option<WindowId>,
    /// The number of each GPU buffer sent, in order.
    sent: Vec<u64>,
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
        server.send(ToFloor::Dmabuf {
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
        let (ours, theirs) = UnixStream::pair().expect("socket pair");
        server.send(ToFloor::AddClient(ours));
        let conn = Connection::from_socket(theirs).expect("connection");
        let (client, queue) = TestClient::new(&conn, ClientConfig::default()).expect("client");
        let mut fx = Fx {
            server,
            rx,
            client,
            queue,
            window: None,
            sent: Vec::new(),
        };
        fx.until("the window opens", |fx| {
            fx.window.is_some() && fx.client.dmabuf.is_some()
        });
        fx
    }

    /// Take what the server said; Live gives every frame back at once.
    fn receive(&mut self) {
        while let Ok(message) = self.rx.try_recv() {
            match message {
                FromFloor::Opened { window, .. } => self.window = Some(window),
                FromFloor::Frame { window, frame } => {
                    if let SurfaceContent::Buffer(buffer) = &frame.parts[0].content {
                        self.sent.push(buffer.id);
                    }
                    self.server
                        .send(ToFloor::SurfaceFrameDone { window, frame });
                }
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

    /// Talk a while, for what should not come.
    fn settle(&mut self) {
        for _ in 0..20 {
            self.queue.roundtrip(&mut self.client).expect("roundtrip");
            std::thread::sleep(Duration::from_millis(1));
            self.receive();
        }
    }

    /// A new full-size GPU buffer on its own file, committed to the window.
    fn commit_new(&mut self, plane: &File) -> WlBuffer {
        let qh = self.queue.handle();
        self.client
            .attach_dmabuf(&qh, plane.as_fd(), WIDTH, HEIGHT, STRIDE, ARGB, LINEAR)
            .expect("dmabuf buffer")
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
    let (first, second) = (plane(), plane());
    fx.commit_new(&first);
    fx.until("the first buffer", |fx| fx.sent.len() == 1);
    fx.commit_new(&second);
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
