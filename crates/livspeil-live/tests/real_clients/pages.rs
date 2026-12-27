// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! A browser whose page is a surface of its own, below the window's (A120).

use std::io::{BufRead as _, BufReader, Write as _};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};

use super::app_menus::Shown;
use super::*;

/// Asks its server for what the mouse did in it, once for each.
const PAGE: &str = r#"<!doctype html><title>page</title>
<body style="margin:0;height:4000px;background:#286"><script>
const once = {once: true};
for (const e of ["pointermove", "click", "scroll"])
    addEventListener(e, () => fetch("/heard/" + e), once);
fetch("/heard/nothing");
</script>"#;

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
            let body = if path == "/" { PAGE } else { "" };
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
    let live = ardia.fx.m.live;
    live.update(&mut ardia.fx.h.app, |l, cx| {
        let small = l.desktop().stack().find(|w| w.title() == "Little Ardia");
        let small = small.expect("the page's window").id();
        l.command(livspeil_desk::Command::Focus(small))
            .expect("done");
        cx.notify();
    });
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
