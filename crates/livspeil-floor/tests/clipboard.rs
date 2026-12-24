// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later
#![cfg(target_os = "linux")]

//! Clipboard tools (`wl-copy`, `wl-paste`, clipboard managers): they have
//! no window, so they never have the keyboard the clipboard follows. The
//! Floor gives them `ext_data_control_manager_v1`; without it `wl-copy` and
//! `wl-paste` open a window for a moment to get the keyboard, and the
//! desktop tiles it. Case ids are those of `docs/test-plan.md`, section N.

use std::io::{PipeReader, Read as _, Write as _};
use std::os::fd::AsFd as _;
use std::os::unix::net::UnixStream;
use std::process::{Command, Stdio};
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

use livspeil_floor::server::{FromFloor, Server, ServerOptions, ToFloor, WindowId};
use livspeil_floor::testclient::{ClientConfig, TestClient};
use smithay_client_toolkit::reexports::protocols::ext::data_control::v1::client::{
    ext_data_control_device_v1::{self, ExtDataControlDeviceV1},
    ext_data_control_manager_v1::ExtDataControlManagerV1,
    ext_data_control_offer_v1::ExtDataControlOfferV1,
    ext_data_control_source_v1::{self, ExtDataControlSourceV1},
};
use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::{wl_registry::WlRegistry, wl_seat::WlSeat};
use wayland_client::{Connection, Dispatch, EventQueue, QueueHandle, delegate_noop};

const TEXT: &str = "text/plain;charset=utf-8";

/// A clipboard tool: a client with a seat and no surface.
#[derive(Default)]
struct Tool {
    clipboard: Option<ExtDataControlOfferV1>,
    primary: Option<ExtDataControlOfferV1>,
}

impl Dispatch<WlRegistry, GlobalListContents> for Tool {
    fn event(
        _: &mut Self,
        _: &WlRegistry,
        _: <WlRegistry as wayland_client::Proxy>::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}
delegate_noop!(Tool: ignore WlSeat);
delegate_noop!(Tool: ExtDataControlManagerV1);
delegate_noop!(Tool: ignore ExtDataControlOfferV1);

impl Dispatch<ExtDataControlDeviceV1, ()> for Tool {
    fn event(
        tool: &mut Self,
        _: &ExtDataControlDeviceV1,
        event: ext_data_control_device_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            ext_data_control_device_v1::Event::Selection { id } => tool.clipboard = id,
            ext_data_control_device_v1::Event::PrimarySelection { id } => tool.primary = id,
            _ => {}
        }
    }

    wayland_client::event_created_child!(Tool, ExtDataControlDeviceV1, [
        ext_data_control_device_v1::EVT_DATA_OFFER_OPCODE => (ExtDataControlOfferV1, ()),
    ]);
}

impl Dispatch<ExtDataControlSourceV1, Vec<u8>> for Tool {
    fn event(
        _: &mut Self,
        _: &ExtDataControlSourceV1,
        event: ext_data_control_source_v1::Event,
        bytes: &Vec<u8>,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let ext_data_control_source_v1::Event::Send { fd, .. } = event {
            let _ = std::fs::File::from(fd).write_all(bytes);
        }
    }
}

/// The server, an app with a window, and a clipboard tool.
struct Fx {
    server: Server,
    rx: Receiver<FromFloor>,
    opened: Vec<WindowId>,
    app: TestClient,
    app_queue: EventQueue<TestClient>,
    tool: Tool,
    tool_queue: EventQueue<Tool>,
    manager: ExtDataControlManagerV1,
    device: ExtDataControlDeviceV1,
}

fn server(listen: bool) -> (Server, Receiver<FromFloor>) {
    let options = ServerOptions {
        output: (800, 600),
        listen,
        xwayland: false,
        ..ServerOptions::default()
    };
    Server::start(options, || {}).expect("server")
}

fn connect(server: &Server) -> Connection {
    let (ours, theirs) = UnixStream::pair().expect("socket pair");
    server.send(ToFloor::AddClient(ours));
    Connection::from_socket(theirs).expect("connection")
}

fn fx() -> Fx {
    let (server, rx) = server(false);
    let (app, app_queue) =
        TestClient::new(&connect(&server), ClientConfig::default()).expect("app");
    let (globals, tool_queue) = registry_queue_init::<Tool>(&connect(&server)).expect("tool");
    let qh = tool_queue.handle();
    let seat: WlSeat = globals.bind(&qh, 1..=9, ()).expect("a seat");
    let manager: ExtDataControlManagerV1 = globals
        .bind(&qh, 1..=1, ())
        .expect("clipboard tools are served");
    let device = manager.get_data_device(&seat, &qh, ());
    let mut fx = Fx {
        server,
        rx,
        opened: Vec::new(),
        app,
        app_queue,
        tool: Tool::default(),
        tool_queue,
        manager,
        device,
    };
    // The app's window has the keyboard; the tool never does.
    fx.until(|fx| !fx.opened.is_empty());
    let window = fx.opened[0];
    fx.server.send(ToFloor::KeyboardFocus {
        window,
        focused: true,
    });
    fx.until(|fx| fx.app.keyboard_focus);
    fx
}

impl Fx {
    /// Let both clients and the server talk once.
    fn step(&mut self) {
        self.tool_queue.roundtrip(&mut self.tool).expect("tool");
        self.app_queue.roundtrip(&mut self.app).expect("app");
        while let Ok(message) = self.rx.try_recv() {
            if let FromFloor::Opened { window, .. } = message {
                self.opened.push(window);
            }
        }
    }

    fn until(&mut self, done: impl Fn(&Fx) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !done(self) {
            assert!(Instant::now() < deadline, "never got there");
            self.step();
        }
    }

    /// What `reader` gives, once the owner of the selection wrote it.
    fn read(&mut self, mut reader: PipeReader) -> Vec<u8> {
        for _ in 0..4 {
            self.step();
        }
        let mut out = Vec::new();
        reader.read_to_end(&mut out).expect("read the pipe");
        out
    }
}

/// N180: what a tool copies is offered to the app with the keyboard, with
/// no window opened for it.
#[test]
fn n180_a_tool_without_a_window_copies_for_the_focused_app() {
    for primary in [false, true] {
        let mut fx = fx();
        let qh = fx.tool_queue.handle();
        let source = fx.manager.create_data_source(&qh, b"copied".to_vec());
        source.offer(TEXT.to_owned());
        if primary {
            fx.device.set_primary_selection(Some(&source));
            fx.until(|fx| fx.app.primary.is_some());
        } else {
            fx.device.set_selection(Some(&source));
            fx.until(|fx| fx.app.selection.is_some());
        }
        let reader = fx.app.receive(primary, TEXT).expect("an offer");
        assert_eq!(fx.read(reader), b"copied", "primary: {primary}");
        assert_eq!(fx.opened.len(), 1, "only the app has a window");
    }
}

/// N181: what an app copied is read by a tool that never has the keyboard.
#[test]
fn n181_a_tool_without_a_window_pastes_what_an_app_copied() {
    for primary in [false, true] {
        let mut fx = fx();
        let qh = fx.app_queue.handle();
        assert!(fx.app.offer(&qh, primary, TEXT, b"from the app".to_vec()));
        let offer = move |fx: &Fx| {
            let tool = &fx.tool;
            if primary {
                tool.primary.clone()
            } else {
                tool.clipboard.clone()
            }
        };
        fx.until(|fx| offer(fx).is_some());
        let (reader, writer) = std::io::pipe().expect("pipe");
        let offered = offer(&fx).expect("an offer");
        offered.receive(TEXT.to_owned(), writer.as_fd());
        drop(writer);
        assert_eq!(fx.read(reader), b"from the app", "primary: {primary}");
        assert_eq!(fx.opened.len(), 1, "only the app has a window");
    }
}

/// N182: the real `wl-copy` and `wl-paste`, on a socket of the test's own
/// with nothing of the desktop's environment.
#[test]
#[ignore = "runs wl-clipboard; cargo test -p livspeil-floor --test clipboard -- --ignored"]
fn n182_wl_copy_and_wl_paste_open_no_window() {
    let (server, rx) = server(true);
    let tool = |name: &str| {
        let mut command = Command::new(name);
        command
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env(
                "XDG_RUNTIME_DIR",
                std::env::var_os("XDG_RUNTIME_DIR").unwrap(),
            )
            .env("WAYLAND_DISPLAY", server.socket_name().expect("a socket"));
        command
    };
    let mut copy = tool("wl-copy")
        .args(["--foreground", "hello"])
        .stdin(Stdio::null())
        .spawn()
        .expect("wl-copy is installed");
    std::thread::sleep(Duration::from_millis(500));
    let pasted = tool("timeout")
        .args(["5", "wl-paste", "--no-newline"])
        .output();
    let _ = copy.kill();
    let _ = copy.wait();
    let pasted = pasted.expect("wl-paste is installed");
    assert_eq!(String::from_utf8_lossy(&pasted.stdout), "hello");
    let opened = rx
        .try_iter()
        .filter(|m| matches!(m, FromFloor::Opened { .. }))
        .count();
    assert_eq!(opened, 0, "a clipboard tool opened a window");
}
