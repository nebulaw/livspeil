// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later
#![cfg(target_os = "linux")]

//! The Floor as Live's protocol-only server (`server`), tested through
//! its messages with a real Wayland client over a socket pair: no display,
//! GPU or compositor. Case ids are those of `docs/desk-test-plan.md`,
//! section N.

use std::{
    fs::{File, OpenOptions},
    os::unix::net::UnixStream,
    sync::mpsc::Receiver,
    time::{Duration, Instant},
};

use livspeil_floor::{
    server::{Edges, FromFloor, MAX_SIDE, Mods, Server, ServerOptions, ToFloor, WindowId},
    testclient::{ClientConfig, TestClient},
};
use smithay_client_toolkit::reexports::csd_frame::WindowState;
use wayland_client::{Connection, EventQueue};

struct Fx {
    server: Server,
    rx: Receiver<FromFloor>,
    log: Vec<FromFloor>,
    client: TestClient,
    queue: EventQueue<TestClient>,
    /// The client's connection broke (it was disconnected).
    broken: bool,
}

fn server() -> (Server, Receiver<FromFloor>) {
    Server::start(
        ServerOptions {
            output: (1280, 800),
            listen: false,
        },
        || {},
    )
    .expect("server")
}

fn client_of(server: &Server, cfg: ClientConfig) -> (TestClient, EventQueue<TestClient>) {
    let (ours, theirs) = UnixStream::pair().expect("socket pair");
    server.send(ToFloor::AddClient(ours));
    let conn = Connection::from_socket(theirs).expect("connection");
    TestClient::new(&conn, cfg).expect("client")
}

fn fx() -> Fx {
    let (server, rx) = server();
    let (client, queue) = client_of(&server, ClientConfig::default());
    Fx {
        server,
        rx,
        log: Vec::new(),
        client,
        queue,
        broken: false,
    }
}

impl Fx {
    /// Let the client and the server talk once.
    fn step(&mut self) {
        if !self.broken && self.queue.roundtrip(&mut self.client).is_err() {
            self.broken = true;
        }
        while let Ok(m) = self.rx.try_recv() {
            self.log.push(m);
        }
        if self.broken {
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// Talk until `done` holds of the client, or five seconds pass.
    fn until(&mut self, mut done: impl FnMut(&TestClient) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !done(&self.client) && Instant::now() < deadline {
            self.step();
        }
        assert!(done(&self.client), "the client never got there");
    }

    /// Talk until the server said something `f` picks, and return it.
    fn expect<T>(&mut self, mut f: impl FnMut(&FromFloor) -> Option<T>) -> T {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if let Some(found) = self.log.iter().find_map(&mut f) {
                return found;
            }
            assert!(
                Instant::now() < deadline,
                "not said; the server said {:?}",
                self.log
            );
            self.step();
        }
    }

    /// The client's window, once it is open.
    fn opened(&mut self) -> WindowId {
        self.expect(|m| match m {
            FromFloor::Opened { window, .. } => Some(*window),
            _ => None,
        })
    }
}

/// A file of `len` bytes, already unlinked.
fn file(len: u64) -> File {
    static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let path = std::env::temp_dir().join(format!("livspeil-floor-test-{}-{n}", std::process::id()));
    let f = OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .open(&path)
        .expect("temp file");
    let _ = std::fs::remove_file(&path);
    f.set_len(len).expect("size");
    f
}

#[test]
fn n01_a_toplevel_opens_with_its_title_size_and_picture() {
    let mut fx = fx();
    let (title, app_id, size) = fx.expect(|m| match m {
        FromFloor::Opened {
            title,
            app_id,
            size,
            ..
        } => Some((title.clone(), app_id.clone(), *size)),
        _ => None,
    });
    assert_eq!(title, "floor-test-client");
    assert_eq!(app_id, "org.livspeil.floor-test-client");
    assert_eq!(size, (480, 300));
    let picture = fx.expect(|m| match m {
        FromFloor::Picture { picture, .. } => Some(picture.clone()),
        _ => None,
    });
    assert_eq!((picture.width, picture.height), (480, 300));
    assert_eq!(picture.pixels.len(), 480 * 300 * 4);
    // The light block of the fixture, opaque.
    let at = |x: usize, y: usize| {
        let i = (y * 480 + x) * 4;
        picture.pixels[i..i + 4].to_vec()
    };
    assert_eq!(at(30, 30), vec![200, 200, 200, 255]);
    // Server-side decorations: Live draws the frame.
    assert_eq!(
        fx.client.decoration_mode,
        Some(smithay_client_toolkit::shell::xdg::window::DecorationMode::Server)
    );
}

#[test]
fn n02_a_new_title_is_told() {
    let mut fx = fx();
    let window = fx.opened();
    fx.client.set_title("hello");
    let title = fx.expect(|m| match m {
        FromFloor::Retitled { window: w, title } if *w == window => Some(title.clone()),
        _ => None,
    });
    assert_eq!(title, "hello");
}

#[test]
fn n03_a_configure_sizes_the_client_with_its_states() {
    let mut fx = fx();
    let window = fx.opened();
    let before = fx.client.configures;
    fx.server.send(ToFloor::Configure {
        window,
        size: (600, 400),
        activated: true,
        maximized: false,
        tiled: Edges::ALL,
        resizing: false,
    });
    fx.until(|c| c.configures > before);
    assert_eq!(fx.client.asked, (Some(600), Some(400)));
    let state = fx.client.state.expect("state");
    assert!(state.contains(WindowState::ACTIVATED));
    assert!(state.contains(WindowState::TILED));
    assert!(!state.contains(WindowState::MAXIMIZED));
    // The client draws at the new size when its frame is done.
    fx.server.send(ToFloor::FrameDone(window));
    let size = fx.expect(|m| match m {
        FromFloor::Picture { picture, .. } if picture.width == 600 => {
            Some((picture.width, picture.height))
        }
        _ => None,
    });
    assert_eq!(size, (600, 400));

    fx.server.send(ToFloor::Configure {
        window,
        size: (1280, 764),
        activated: false,
        maximized: true,
        tiled: Edges::default(),
        resizing: false,
    });
    let before = fx.client.configures;
    fx.until(|c| c.configures > before);
    let state = fx.client.state.expect("state");
    assert!(state.contains(WindowState::MAXIMIZED));
    assert!(!state.contains(WindowState::ACTIVATED));
}

#[test]
fn n04_close_from_live_reaches_the_client() {
    let mut fx = fx();
    let window = fx.opened();
    fx.server.send(ToFloor::Close(window));
    fx.until(|c| c.closed);
}

#[test]
fn n05_a_disconnect_closes_the_window() {
    let mut fx = fx();
    let window = fx.opened();
    let Fx {
        client,
        queue,
        mut log,
        rx,
        server,
        ..
    } = fx;
    drop(queue);
    drop(client);
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline && !log.iter().any(|m| matches!(m, FromFloor::Disconnected(_)))
    {
        if let Ok(m) = rx.recv_timeout(Duration::from_millis(50)) {
            log.push(m);
        }
    }
    let closed = log
        .iter()
        .position(|m| matches!(m, FromFloor::Closed(w) if *w == window));
    let gone = log
        .iter()
        .position(|m| matches!(m, FromFloor::Disconnected(_)));
    assert!(closed.is_some() && gone.is_some(), "{log:?}");
    assert!(closed < gone, "its windows close first: {log:?}");
    drop(server);
}

#[test]
fn n06_a_frame_done_answers_the_frame_callback() {
    let mut fx = fx();
    let window = fx.opened();
    fx.until(|c| c.frames_drawn > 0);
    assert_eq!(fx.client.frames_done, 0, "no frame was shown yet");
    fx.server.send(ToFloor::FrameDone(window));
    fx.until(|c| c.frames_done > 0);
}

#[test]
fn n14_pictures_wait_for_the_frame_that_shows_the_last() {
    let mut fx = fx();
    let window = fx.opened();
    let pictures = |fx: &Fx| {
        fx.log
            .iter()
            .filter(|m| matches!(m, FromFloor::Picture { window: w, .. } if *w == window))
            .count()
    };
    fx.expect(|m| matches!(m, FromFloor::Picture { .. }).then_some(()));
    // Two more commits before Live showed the first: none is sent yet,
    // the newest is kept.
    let qh = fx.queue.handle();
    fx.client.draw_now(&qh);
    fx.client.draw_now(&qh);
    for _ in 0..5 {
        fx.step();
    }
    assert_eq!(pictures(&fx), 1);
    fx.server.send(ToFloor::FrameDone(window));
    let deadline = Instant::now() + Duration::from_secs(5);
    while pictures(&fx) < 2 && Instant::now() < deadline {
        fx.step();
    }
    for _ in 0..5 {
        fx.step();
    }
    assert_eq!(pictures(&fx), 2, "only the newest of the two");
}

/// A client that sends `bad` is cut off, and the server takes the next.
fn cut_off(bad: impl FnOnce(&mut Fx)) {
    let mut fx = fx();
    let _ = fx.opened();
    bad(&mut fx);
    fx.expect(|m| matches!(m, FromFloor::Disconnected(_)).then_some(()));
    assert!(fx.broken, "the client saw its connection end");
    // The server lives on.
    let (mut client, mut queue) = client_of(&fx.server, ClientConfig::default());
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut opened = 0;
    while opened < 2 && Instant::now() < deadline {
        queue.roundtrip(&mut client).expect("roundtrip");
        while let Ok(m) = fx.rx.try_recv() {
            fx.log.push(m);
        }
        opened = fx
            .log
            .iter()
            .filter(|m| matches!(m, FromFloor::Opened { .. }))
            .count();
    }
    assert_eq!(opened, 2, "a second client still opens");
}

#[test]
fn n07_a_wrong_stride_cuts_the_client_off() {
    cut_off(|fx| {
        let f = file(4000);
        let qh = fx.queue.handle();
        let buffer = fx.client.raw_buffer(&qh, &f, 4000, 10, 10, 39);
        fx.client.attach(&buffer, 10, 10);
    });
}

#[test]
fn n08_a_buffer_too_big_cuts_the_client_off() {
    cut_off(|fx| {
        let w = MAX_SIDE + 1;
        let len = w * 4;
        let f = file(u64::try_from(len).expect("positive"));
        let qh = fx.queue.handle();
        let buffer = fx.client.raw_buffer(&qh, &f, len, w, 1, len);
        fx.client.attach(&buffer, w, 1);
    });
}

#[test]
fn n09_a_pool_beyond_its_file_cuts_the_client_off() {
    cut_off(|fx| {
        let f = file(100);
        let qh = fx.queue.handle();
        let buffer = fx.client.raw_buffer(&qh, &f, 400, 10, 10, 40);
        fx.client.attach(&buffer, 10, 10);
    });
}

#[test]
fn n10_a_file_shrunk_under_its_buffer_cuts_the_client_off() {
    cut_off(|fx| {
        let f = file(1600);
        let qh = fx.queue.handle();
        let buffer = fx.client.raw_buffer(&qh, &f, 1600, 20, 20, 80);
        fx.step();
        assert!(!fx.broken, "the buffer was fine when made");
        f.set_len(0).expect("shrink");
        fx.client.attach(&buffer, 20, 20);
    });
}

#[test]
fn n11_keyboard_focus_and_keys_reach_the_focused_window() {
    let mut fx = fx();
    let window = fx.opened();
    fx.until(TestClient::has_seat);
    fx.server.send(ToFloor::KeyboardFocus {
        window,
        focused: true,
    });
    fx.until(|c| c.keyboard_focus);
    // A (evdev 30) with Shift.
    let shift = Mods {
        shift: true,
        ..Mods::default()
    };
    fx.server.send(ToFloor::Key {
        code: 30,
        pressed: true,
        mods: shift,
    });
    fx.until(|c| c.keys.contains(&(30, true)));
    assert_ne!(fx.client.mods_depressed, 0, "Shift is held");
    fx.server.send(ToFloor::Key {
        code: 30,
        pressed: false,
        mods: Mods::default(),
    });
    fx.until(|c| c.keys.contains(&(30, false)));
    // The release of a key whose press went elsewhere is dropped.
    fx.server.send(ToFloor::Key {
        code: 16,
        pressed: false,
        mods: Mods::default(),
    });
    fx.step();
    fx.step();
    assert!(!fx.client.keys.iter().any(|&(k, _)| k == 16));
    // Another window took the focus: this one loses the keyboard.
    fx.server.send(ToFloor::KeyboardFocus {
        window,
        focused: false,
    });
    fx.until(|c| !c.keyboard_focus);
    // Losing it again when it has none changes nothing.
    fx.server.send(ToFloor::KeyboardFocus {
        window: WindowId(999),
        focused: true,
    });
    fx.step();
    assert!(!fx.client.keyboard_focus);
}

#[test]
fn n15_a_key_comes_with_the_modifiers_held_before_it() {
    let mut fx = fx();
    let window = fx.opened();
    fx.until(TestClient::has_seat);
    fx.server.send(ToFloor::KeyboardFocus {
        window,
        focused: true,
    });
    fx.until(|c| c.keyboard_focus);
    let ctrl = Mods {
        ctrl: true,
        ..Mods::default()
    };
    let none = Mods::default();
    let key = |fx: &mut Fx, code, pressed, mods| {
        fx.server.send(ToFloor::Key {
            code,
            pressed,
            mods,
        });
        fx.until(|c| c.keys.last() == Some(&(code, pressed)));
        *fx.client.key_mods.last().expect("a key")
    };
    // Ctrl (evdev 29) then B (48), as a host reports them: a modifier
    // key's own event carries the modifiers from before it.
    key(&mut fx, 29, true, none);
    assert_ne!(key(&mut fx, 48, true, ctrl), 0, "B is read with Ctrl");
    key(&mut fx, 48, false, ctrl);
    key(&mut fx, 29, false, ctrl);
    assert_eq!(key(&mut fx, 46, true, none), 0, "C is read without Ctrl");
    key(&mut fx, 46, false, none);
    // Ctrl went down where the client could not hear it: B still is read
    // with it, and C after it is let go is read without.
    assert_ne!(key(&mut fx, 48, true, ctrl), 0, "B is read with Ctrl");
    key(&mut fx, 48, false, ctrl);
    assert_eq!(key(&mut fx, 46, true, none), 0, "C is read without Ctrl");
}

#[test]
fn n16_a_click_comes_with_the_modifiers_sent_before_it() {
    let mut fx = fx();
    let window = fx.opened();
    fx.until(TestClient::has_seat);
    fx.server.send(ToFloor::KeyboardFocus {
        window,
        focused: true,
    });
    fx.until(|c| c.keyboard_focus);
    fx.server.send(ToFloor::PointerMotion {
        window,
        x: 10.0,
        y: 10.0,
    });
    fx.until(|c| c.pointer_focus);
    // Ctrl held with no key the client heard (pressed while Live's window
    // was not focused): the click is read with it.
    let ctrl = Mods {
        ctrl: true,
        ..Mods::default()
    };
    for (mods, pressed) in [(ctrl, true), (Mods::default(), false)] {
        fx.server.send(ToFloor::Modifiers(mods));
        fx.server.send(ToFloor::PointerButton {
            button: 0x110,
            pressed,
        });
        fx.until(|c| c.buttons.last() == Some(&(0x110, pressed)));
    }
    let held: Vec<bool> = fx.client.button_mods.iter().map(|&m| m != 0).collect();
    assert_eq!(
        held,
        [true, false],
        "Ctrl with the press, none with the release"
    );
}

#[test]
fn n12_the_pointer_reaches_the_window_under_it() {
    let mut fx = fx();
    let window = fx.opened();
    fx.until(TestClient::has_seat);
    fx.server.send(ToFloor::PointerMotion {
        window,
        x: 10.0,
        y: 20.0,
    });
    fx.until(|c| c.pointer_focus);
    assert_eq!(fx.client.pointer_at, (10.0, 20.0));
    fx.server.send(ToFloor::PointerButton {
        button: 0x110,
        pressed: true,
    });
    fx.server.send(ToFloor::PointerButton {
        button: 0x110,
        pressed: false,
    });
    fx.until(|c| c.buttons == [(0x110, true), (0x110, false)]);
    fx.server.send(ToFloor::PointerAxis {
        x: 0.0,
        y: 15.0,
        steps: Some((0, 120)),
    });
    fx.until(|c| c.scrolled > 0.0);
    fx.server.send(ToFloor::PointerLeave);
    fx.until(|c| !c.pointer_focus);
}

#[test]
fn n13_the_server_stops_when_dropped() {
    let (server, rx) = server();
    drop(server);
    let stopped = rx
        .recv_timeout(Duration::from_secs(5))
        .expect("a last message");
    assert!(matches!(stopped, FromFloor::Stopped(_)), "{stopped:?}");
}
