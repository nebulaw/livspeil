// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later
#![cfg(target_os = "linux")]

//! When a client is told its surface is on the output (`wl_surface.enter`
//! and `leave`), tested with a real Wayland client over a socket pair: a
//! surface is on it exactly while it has content there. Case ids are those
//! of `docs/test-plan.md`, section N.

use std::{
    os::unix::net::UnixStream,
    sync::mpsc::Receiver,
    time::{Duration, Instant},
};

use livspeil_floor::{
    server::{FromFloor, Server, ServerOptions, ToFloor, XwaylandPolicy},
    testclient::{ClientConfig, LayerClientConfig, LayerTestClient, OutputTold, TestClient},
};
use wayland_client::{Connection, EventQueue, Proxy, protocol::wl_surface::WlSurface};

/// A server and one client of it. The receiver is kept so the server's
/// messages have somewhere to go.
struct Fx<C> {
    server: Server,
    _rx: Receiver<FromFloor>,
    client: C,
    queue: EventQueue<C>,
}

/// A server with an output of 1280 by 800 at `scale`, and a client `new`
/// makes on a connection of its own.
fn fx<C>(scale: f64, new: impl FnOnce(&Connection) -> (C, EventQueue<C>)) -> Fx<C> {
    let (server, rx) = Server::start(
        ServerOptions {
            output: (1280, 800),
            scale,
            listen: false,
            xwayland: false,
            xwayland_policy: XwaylandPolicy::default(),
            presentation: false,
            layer_shell: true,
            text_input: false,
            unrefreshed_answer: Duration::from_secs(600),
        },
        || {},
    )
    .expect("server");
    let (ours, theirs) = UnixStream::pair().expect("socket pair");
    server.send(ToFloor::AddClient(ours));
    let conn = Connection::from_socket(theirs).expect("connection");
    let (client, queue) = new(&conn);
    Fx {
        server,
        _rx: rx,
        client,
        queue,
    }
}

fn window_fx(scale: f64, cfg: ClientConfig) -> Fx<TestClient> {
    fx(scale, |conn| TestClient::new(conn, cfg).expect("client"))
}

impl<C> Fx<C> {
    /// Talk until `done` holds of the client; a protocol error fails.
    fn until(&mut self, what: &str, done: impl Fn(&C) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !done(&self.client) {
            assert!(Instant::now() < deadline, "never came: {what}");
            self.queue.roundtrip(&mut self.client).expect("roundtrip");
        }
    }

    /// Talk a few times more, for what must not come.
    fn settle(&mut self) {
        for _ in 0..4 {
            self.queue.roundtrip(&mut self.client).expect("roundtrip");
        }
    }
}

/// What was told of `surface`, as `(entered, drawn)`.
fn told(log: &[OutputTold], surface: &WlSurface) -> Vec<(bool, bool)> {
    log.iter()
        .filter(|told| told.surface == surface.id())
        .map(|told| (told.entered, told.drawn))
        .collect()
}

/// N122 (A44): a window with nothing drawn yet is on no output. mpv takes
/// `enter` before its first size for a change of its size, and sets a
/// viewport of 0 by 0. It still learns its scale before it draws.
#[test]
fn n122_a_window_enters_the_output_with_its_first_content() {
    for fullscreen in [false, true] {
        let mut fx = window_fx(
            1.5,
            ClientConfig {
                fullscreen,
                ..ClientConfig::default()
            },
        );
        let surface = fx.client.window_surface();
        fx.until("enter", |c| !c.outputs_told.is_empty());
        assert_eq!(
            fx.client.fraction_when_drawn,
            Some(180),
            "the scale came before the first picture"
        );
        let qh = fx.queue.handle();
        fx.client.draw_now(&qh);
        fx.settle();
        assert_eq!(
            told(&fx.client.outputs_told, &surface),
            [(true, true)],
            "one enter, after the first content (fullscreen: {fullscreen})"
        );
    }
}

/// N123: an output that changes while a window waits to draw tells it the
/// new scale, not that it is on the output.
#[test]
fn n123_an_output_change_does_not_put_an_empty_window_on_it() {
    let mut fx = window_fx(1.0, ClientConfig::default());
    let qh = fx.queue.handle();
    let empty = fx.client.create_surface(&qh);
    for scale in [2.0, 1.25] {
        fx.server.send(ToFloor::Output {
            width: 1920,
            height: 1080,
            scale,
        });
    }
    fx.until("the last scale", |c| c.fraction_told == Some(150));
    fx.until("enter", |c| !c.outputs_told.is_empty());
    fx.settle();
    let surface = fx.client.window_surface();
    assert_eq!(told(&fx.client.outputs_told, &surface), [(true, true)]);
    assert_eq!(told(&fx.client.outputs_told, &empty), []);
}

/// N124: a window that takes its content away leaves the output, with its
/// open menu, and one whose role is destroyed under its surface does too.
#[test]
fn n124_a_window_without_content_leaves_the_output() {
    let mut unmapped = window_fx(1.0, ClientConfig::default());
    unmapped.until("enter", |c| !c.outputs_told.is_empty());
    unmapped.client.unmap();
    unmapped.until("leave", |c| c.outputs_told.len() == 2);
    unmapped.client.unmap();
    unmapped.settle();
    let surface = unmapped.client.window_surface();
    assert_eq!(
        told(&unmapped.client.outputs_told, &surface),
        [(true, true), (false, true)]
    );

    // Its menu's content goes with the window's.
    let mut with_menu = window_fx(1.0, ClientConfig::default());
    with_menu.until("enter", |c| !c.outputs_told.is_empty());
    let qh = with_menu.queue.handle();
    with_menu
        .client
        .create_popup(&qh, (80, 40), (30, 20))
        .expect("xdg popup");
    with_menu.until("the menu's enter", |c| c.outputs_told.len() == 2);
    with_menu.client.unmap();
    with_menu.until("both leave", |c| c.outputs_told.len() == 4);
    assert!(
        with_menu.client.outputs_told[2..]
            .iter()
            .all(|told| !told.entered)
    );

    let mut roleless = window_fx(
        1.0,
        ClientConfig {
            decorations: false,
            ..ClientConfig::default()
        },
    );
    roleless.until("enter", |c| !c.outputs_told.is_empty());
    roleless.client.drop_role();
    roleless.until("leave", |c| c.outputs_told.len() == 2);
    assert!(!roleless.client.outputs_told[1].entered);
}

/// N125: a menu and a layer surface follow the same rule, also when their
/// role is destroyed and their surface kept; a layer surface mapped again
/// enters again.
#[test]
fn n125_menus_and_layer_surfaces_enter_with_their_content() {
    let mut fx1 = window_fx(1.0, ClientConfig::default());
    fx1.until("enter", |c| !c.outputs_told.is_empty());
    let qh = fx1.queue.handle();
    let menu = fx1
        .client
        .create_popup(&qh, (80, 40), (30, 20))
        .expect("xdg popup");
    fx1.until("the menu's enter", |c| c.outputs_told.len() == 2);
    fx1.settle();
    assert_eq!(told(&fx1.client.outputs_told, &menu), [(true, true)]);
    fx1.client.drop_popup_role().expect("the menu");
    fx1.until("the menu's leave", |c| c.outputs_told.len() == 3);
    menu.attach(None, 0, 0);
    menu.commit();
    fx1.settle();
    let entered: Vec<_> = told(&fx1.client.outputs_told, &menu)
        .into_iter()
        .map(|(entered, _)| entered)
        .collect();
    assert_eq!(entered, [true, false], "one leave");

    let mut layer = fx(1.0, |conn| {
        LayerTestClient::new(conn, LayerClientConfig::default()).expect("layer client")
    });
    layer.until("enter", |c| !c.outputs_told.is_empty());
    layer.client.unmap();
    layer.until("leave", |c| c.outputs_told.len() == 2);
    layer.until("a configure to answer", |c| c.configured);
    let qh = layer.queue.handle();
    layer.client.draw_now(&qh);
    layer.until("enter again", |c| c.outputs_told.len() >= 3);
    let log: Vec<_> = layer
        .client
        .outputs_told
        .iter()
        .map(|told| (told.entered, told.drawn))
        .collect();
    assert_eq!(log, [(true, true), (false, false), (true, true)]);
    layer.client.drop_role();
    layer.until("leave with the role", |c| c.outputs_told.len() == 4);
    assert!(!layer.client.outputs_told[3].entered);
}

/// N128: an output a client binds once its window has content is told of it
/// then; one bound while the window is empty is told with the content.
#[test]
fn n128_an_output_bound_late_is_told_of_the_windows_on_it() {
    let mut fx = window_fx(1.0, ClientConfig::default());
    fx.until("enter", |c| !c.outputs_told.is_empty());
    let qh = fx.queue.handle();
    assert!(fx.client.bind_output_again(&qh));
    fx.until("enter for the new output", |c| c.outputs_told.len() == 2);
    fx.client.unmap();
    fx.until("leave for both", |c| c.outputs_told.len() == 4);
    let surface = fx.client.window_surface();
    let entered: Vec<_> = told(&fx.client.outputs_told, &surface)
        .into_iter()
        .map(|(entered, _)| entered)
        .collect();
    assert_eq!(entered, [true, true, false, false]);

    assert!(fx.client.bind_output_again(&qh));
    fx.settle();
    assert_eq!(
        fx.client.outputs_told.len(),
        4,
        "an empty window is on none"
    );
}
