// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later
#![cfg(target_os = "linux")]

//! Where a window's menus are, as Live is told it (N256, N257): the real
//! server and a real client over a socket pair, with no display.

use std::os::unix::net::UnixStream;
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

use livspeil_floor::server::{FromFloor, MenuPlace, Server, ServerOptions, ToFloor};
use livspeil_floor::testclient::{ClientConfig, TestClient};
use wayland_client::{Connection, EventQueue};

struct Fx {
    server: Server,
    told: Receiver<FromFloor>,
    client: TestClient,
    queue: EventQueue<TestClient>,
    opened: bool,
    /// The menus Live was told of, in order.
    menus: Vec<Option<MenuPlace>>,
}

impl Fx {
    fn new() -> Fx {
        let options = ServerOptions {
            listen: false,
            xwayland: false,
            ..ServerOptions::default()
        };
        let (server, told) = Server::start(options, || {}).expect("server");
        let (ours, theirs) = UnixStream::pair().expect("pair");
        server.send(ToFloor::AddClient(ours));
        let conn = Connection::from_socket(theirs).expect("connection");
        let (client, queue) = TestClient::new(&conn, ClientConfig::default()).expect("client");
        Fx {
            server,
            told,
            client,
            queue,
            opened: false,
            menus: Vec::new(),
        }
    }

    /// The client and the server have heard each other, and Live both.
    fn settle(&mut self) {
        for _ in 0..3 {
            self.queue.roundtrip(&mut self.client).expect("alive");
        }
        for told in self.told.try_iter() {
            match told {
                FromFloor::Opened { .. } => self.opened = true,
                FromFloor::Menu { menu, .. } => {
                    assert!(self.opened, "told of a window Live does not know");
                    self.menus.push(menu);
                }
                _ => {}
            }
        }
    }

    fn open(&mut self) {
        let start = Instant::now();
        while !self.opened {
            assert!(start.elapsed() < Duration::from_secs(5), "no window");
            self.settle();
        }
    }

    fn add(&mut self) {
        assert!(self.client.add_menu(&self.queue.handle()), "offered");
    }

    /// What Live heard since the last time.
    fn heard(&mut self) -> Vec<Option<MenuPlace>> {
        self.settle();
        std::mem::take(&mut self.menus)
    }
}

fn at(path: &str) -> Option<MenuPlace> {
    Some(MenuPlace::Address {
        service: ":1.7".into(),
        path: path.into(),
    })
}

/// N256: said before the window is open, it is told once it is; then each
/// change is, once, and that it is gone.
#[test]
fn n256_where_a_windows_menus_are_reaches_live_once_open_and_on_each_change() {
    let mut fx = Fx::new();
    fx.add();
    fx.client.set_menu(0, ":1.7", "/first");
    fx.open();
    assert_eq!(fx.heard(), [at("/first")]);

    fx.client.set_menu(0, ":1.7", "/first");
    assert_eq!(fx.heard(), [], "nothing new");
    fx.client.set_menu(0, ":1.7", "/second");
    assert_eq!(fx.heard(), [at("/second")]);
    // Hidden and shown again, it is another window to Live.
    fx.client.unmap();
    fx.settle();
    fx.opened = false;
    fx.client.commit_surface_state();
    fx.settle();
    let qh = fx.queue.handle();
    fx.client.draw_scaled(&qh, (320, 240), 1, None);
    fx.open();
    assert_eq!(fx.heard(), [at("/second")]);
    fx.client.remove_menu(0);
    assert_eq!(fx.heard(), [None]);
    drop(fx.server);
}

/// N257: the object made last speaks for the window, as Qt makes a new one
/// before or after it takes the old one back; an address no bus could have is
/// none.
#[test]
fn n257_the_last_object_speaks_for_the_window_and_nonsense_for_none() {
    let mut fx = Fx::new();
    fx.open();
    assert_eq!(fx.heard(), [], "it said nothing");
    fx.add();
    fx.client.set_menu(0, ":1.7", "/old");
    assert_eq!(fx.heard(), [at("/old")]);

    fx.add();
    fx.client.set_menu(1, ":1.7", "/new");
    assert_eq!(fx.heard(), [None, at("/new")]);
    fx.client.set_menu(0, ":1.7", "/old");
    fx.client.remove_menu(0);
    assert_eq!(fx.heard(), [], "the old object has no say");

    for (service, path) in [("", "/x"), (":1.7", ""), (":1.7", &*"/x".repeat(200))] {
        fx.client.set_menu(0, ":1.7", "/new");
        fx.settle();
        fx.menus.clear();
        fx.client.set_menu(0, service, path);
        assert_eq!(fx.heard(), [None], "{service:?} {path:.9}");
    }
}
