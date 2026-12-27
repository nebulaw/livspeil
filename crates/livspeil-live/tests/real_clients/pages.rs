// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! A browser whose page is a surface of its own, below the window's (A120).

use std::io::{BufRead as _, BufReader, Write as _};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};

use super::app_menus::Shown;
use super::*;
use livspeil_ui_core::{InputEvent, Key, KeyEvent, Modifiers};

/// Asks its server for what the mouse did in it, once for each, and at `/2`
/// goes on changing its colour, between [`COLOURS`].
const PAGE: &str = r#"<!doctype html><title>page</title>
<body style="margin:0;height:4000px;background:#286"><script>
const once = {once: true};
for (const e of ["pointermove", "click", "scroll"])
    addEventListener(e, () => fetch("/heard/" + e), once);
fetch("/heard/nothing");
let turn = 0;
if (location.pathname == "/2") setInterval(() => document.body.style.background = ['#286', '#826'][++turn % 2], 100);
</script>"#;

/// B, G and R of the page's colours.
const COLOURS: [[u8; 3]; 2] = [[0x66, 0x88, 0x22], [0x66, 0x22, 0x88]];

/// Serves [`PAGE`] on this computer only, until the test ends: its address,
/// and what it was asked for.
fn serve() -> (String, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("a port");
    let address = listener.local_addr().expect("bound");
    let asked = Arc::new(Mutex::new(Vec::new()));
    let log = asked.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let mut lines = BufReader::new(&stream).lines().map_while(Result::ok);
            let first = lines.next().unwrap_or_default();
            lines.find(String::is_empty);
            let path = first.split(' ').nth(1).unwrap_or_default().to_owned();
            let body = if path == "/" || path == "/2" {
                PAGE
            } else {
                ""
            };
            log.lock().expect("whole").push(path);
            let length = body.len();
            let _ = write!(
                &stream,
                "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n{body}"
            );
        }
    });
    (format!("http://{address}/"), asked)
}

/// Ardia opens a page it is given in a small window of its own.
#[test]
#[ignore = "runs a real browser; cargo test -p livspeil-live --test real_clients -- --ignored --nocapture"]
fn the_mouse_works_in_a_page_of_ardia() {
    let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let dir = tempfile::tempdir().expect("dir");
    let (page, asked) = serve();
    let heard = |what: &str| {
        let asked = asked.lock().expect("whole");
        asked.contains(&format!("/heard/{what}")).then_some(())
    };
    let data = format!("--data-dir={}/ardia", dir.path().display());
    let program = "/usr/lib/ardia/ardia-launch";
    let Some(mut ardia) = Shown::start("ardia", program, &[&data, &page], dir.path()) else {
        return;
    };
    // The window a first run opens comes last, and in front.
    let there = |s: &Shown, name: &str| s.windows().iter().any(|t| t == name).then_some(());
    ardia.until("the page", |_| heard("nothing"));
    ardia.until("its welcome", |s| there(s, "Welcome to Ardia"));
    ardia.focus("Little Ardia");
    let at = ardia.until("its place", |s| {
        let app = &s.fx.h.app;
        let content = app.find("window:Little Ardia")?.child("content");
        Some(app.visual_bounds(content)?.center())
    });
    for x in [0.0, 20.0, 40.0] {
        ardia.fx.h.pointer_move(at.x + x, at.y);
        ardia.fx.step();
    }
    ardia.until("a move", |_| heard("pointermove"));
    ardia.fx.h.click(at.x, at.y);
    ardia.until("a click", |_| heard("click"));
    let down = livspeil_ui_layout::Vec2::new(0.0, -240.0);
    ardia.fx.h.scroll(at.x, at.y, down);
    ardia.until("a turn of the wheel", |_| heard("scroll"));
}

/// The keys the test types with, by their Linux codes.
const CTRL: u32 = 29;
const SHIFT: u32 = 42;
const ENTER: u32 = 28;
const TAB: u32 = 15;
const T: u32 = 20;
const W: u32 = 17;

/// Press the keys of `codes` together, and let them go.
fn chord(ardia: &mut Shown, codes: &[u32]) {
    let mut send = |code: u32, pressed: bool| {
        let modifiers = Modifiers {
            ctrl: codes.contains(&CTRL),
            shift: codes.contains(&SHIFT),
            ..Modifiers::NONE
        };
        let key = Key::Unnamed;
        ardia.fx.h.app.dispatch(InputEvent::Key(KeyEvent {
            key,
            modifiers,
            pressed,
            repeat: false,
            scancode: Some(code),
        }));
        ardia.fx.step();
    };
    codes.iter().for_each(|&code| send(code, true));
    codes.iter().rev().for_each(|&code| send(code, false));
}

/// Type an address: digits, points, a colon and a stroke.
fn type_address(ardia: &mut Shown, address: &str) {
    for c in address.chars() {
        match c {
            '0' => chord(ardia, &[11]),
            '1'..='9' => chord(ardia, &[u32::from(c) - u32::from('1') + 2]),
            '.' => chord(ardia, &[52]),
            '/' => chord(ardia, &[53]),
            ':' => chord(ardia, &[SHIFT, 39]),
            other => panic!("no key for {other}"),
        }
    }
}

/// The page in the first window is seen, in each of `colours`.
fn goes_on(ardia: &mut Shown, colours: &[[u8; 3]], after: &str) {
    let start = Instant::now();
    for colour in colours {
        loop {
            let size = ardia.fx.nested.store().borrow().size(WindowId(1));
            let (width, height) = size.expect("a picture");
            let read = ardia.fx.read(1, (width, height)).expect("a picture");
            let seen = read.pixel(width / 2, height * 3 / 4);
            let near = |(a, b): (&u8, &u8)| a.abs_diff(*b) < 8;
            if colour.iter().zip(&seen).all(near) {
                break;
            }
            let late = start.elapsed() > Duration::from_secs(5);
            assert!(!late, "the page stopped after {after}: {seen:?}");
            ardia.for_a_while(Duration::from_millis(10));
        }
    }
    println!("ardia: goes on after {after}, {:?}", start.elapsed());
}

/// Ardia takes the page's surface off its window and puts the same one back, and
/// has nothing new to draw on it if the page stands still.
#[test]
#[ignore = "runs a real browser; cargo test -p livspeil-live --test real_clients -- --ignored --nocapture"]
fn a_still_page_of_ardia_comes_back() {
    comes_back("", &COLOURS[..1]);
}

/// The same with a page that always changes.
#[test]
#[ignore = "runs a real browser; cargo test -p livspeil-live --test real_clients -- --ignored --nocapture"]
fn a_moving_page_of_ardia_goes_on() {
    comes_back("2", &COLOURS);
}

/// A123: what is over a page or takes its place, and goes again, leaves the page
/// as it was: Ardia's new tab, another tab, the launcher.
fn comes_back(path: &str, colours: &[[u8; 3]]) {
    let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let dir = tempfile::tempdir().expect("dir");
    let (page, _asked) = serve();
    let address = format!("{}{path}", page.trim_start_matches("http://"));
    let data = format!("--data-dir={}/ardia", dir.path().display());
    let program = "/usr/lib/ardia/ardia-launch";
    let Some(mut ardia) = Shown::start("ardia", program, &[&data], dir.path()) else {
        return;
    };
    let there = |s: &Shown, name: &str| s.windows().iter().any(|t| t == name).then_some(());
    ardia.until("its welcome", |s| there(s, "Welcome to Ardia"));
    ardia.focus("New Tab");
    let moment = Duration::from_millis(300);
    ardia.for_a_while(moment);
    type_address(&mut ardia, &address);
    ardia.for_a_while(moment);
    chord(&mut ardia, &[ENTER]);
    ardia.until("the page", |s| there(s, "page"));
    goes_on(&mut ardia, colours, "it opened");

    // Its new tab, and back: at once, and once it is drawn.
    for pause in [0, 30, 100, 400, 1000].map(Duration::from_millis) {
        chord(&mut ardia, &[CTRL, T]);
        ardia.for_a_while(pause);
        chord(&mut ardia, &[CTRL, W]);
        goes_on(&mut ardia, colours, &format!("a new tab for {pause:?}"));
    }
    chord(&mut ardia, &[CTRL, T]);
    for pause in [0, 30, 100, 400, 1000].map(Duration::from_millis) {
        ardia.for_a_while(pause);
        chord(&mut ardia, &[CTRL, TAB]);
        goes_on(&mut ardia, colours, &format!("another tab for {pause:?}"));
        chord(&mut ardia, &[CTRL, TAB]);
    }
    chord(&mut ardia, &[CTRL, W]);
    goes_on(&mut ardia, colours, "the other tab closed");

    for pause in [0, 100, 600].map(Duration::from_millis) {
        for shown in [true, false] {
            let Fx { h, m, .. } = &mut ardia.fx;
            m.show_launcher(&mut h.app, shown);
            ardia.for_a_while(pause);
        }
        goes_on(&mut ardia, colours, &format!("the launcher for {pause:?}"));
    }
    let failures = ardia
        .fx
        .nested
        .store()
        .borrow()
        .counts()
        .composition_failures;
    assert_eq!(failures, 0);
}
