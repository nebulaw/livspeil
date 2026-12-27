// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later
#![cfg(target_os = "linux")]

//! Real Wayland apps against nested Live's server, headless: a probe, not
//! a check. Run it with
//!
//! ```text
//! cargo test -p livspeil-live --test real_clients -- --ignored --nocapture
//! ```
//!
//! Each test starts the Floor listening on a socket of its own in
//! `XDG_RUNTIME_DIR`, Live in a test host (no window), and a Vulkan device
//! that imports DMA-BUFs, given to Live's picture source before the app
//! starts (so `linux-dmabuf-v1` is offered). Then it starts one app with a
//! cleared environment that names only that socket (never the desktop's
//! display), or the private `DISPLAY` published by XWayland, draws host
//! frames at about 60 Hz for four seconds, and kills
//! the app (at most six seconds, also when the test fails). It prints:
//! the window and its size; the shared-memory pictures and GPU buffers that
//! reached Live, how many GPU buffers, whether they were shown as they are
//! or copied, how many went back, composition totals and CPU submission
//! time; the frames drawn; the app's CPU time; and from its
//! `WAYLAND_DEBUG=client` log the globals it bound, the DMA-BUF formats and
//! modifiers it used, and any protocol error. The logs are kept in the
//! temporary directory; their paths are printed. An app that is not
//! installed, or no GPU that imports DMA-BUFs, skips the test.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use livspeil_desk::Rect;
use livspeil_floor::testclient::{ClientConfig, TestClient};
use livspeil_live::nested::server::{ServerOptions, ToFloor, WindowId};
use livspeil_live::nested::{Counts, Nested, Pictures, Store};
use livspeil_live::{Live, Mounted, mount};
use livspeil_ui_core::{
    App, InputEvent, Modifiers, MouseButton, PointerEvent, PointerKind, TestHost,
};
use livspeil_ui_host_winit::{SurfaceGpu, SurfaceRequest, SurfaceSource, wgpu};
use livspeil_ui_layout::Size as ViewSize;
use livspeil_ui_paint::{FontSystem as PaintFonts, PaintBridge};
use livspeil_ui_text::FontSystem;
use livspeil_ui_widgets::Env;
use readback::{Readback, read_surface};

#[path = "real_clients/app_menus.rs"]
mod app_menus;
#[path = "real_clients/pages.rs"]
mod pages;
mod readback;

const W: f32 = 1200.0;
const H: f32 = 800.0;
/// How long each app runs before it is stopped.
const RUN: Duration = Duration::from_secs(4);
/// The most an app may run, whatever happens to the test.
const LIMIT: Duration = Duration::from_secs(6);
/// One host frame at about 60 Hz.
const FRAME: Duration = Duration::from_micros(16_667);

/// One probe at a time: the apps' CPU times are not mixed up.
static SERIAL: Mutex<()> = Mutex::new(());

#[test]
#[ignore = "runs real apps; cargo test -p livspeil-live --test real_clients -- --ignored --nocapture"]
fn vkcube_vulkan() {
    probe("vkcube", "vkcube", &["--wsi", "wayland"], &[]);
}

#[test]
#[ignore = "runs a real XWayland app; cargo test -p livspeil-live --test real_clients -- --ignored --nocapture"]
fn vkcube_xwayland() {
    probe_owned_with_display(
        "vkcube-xwayland",
        "vkcube",
        vec!["--wsi".to_owned(), "xcb".to_owned()],
        &[],
        true,
    );
}

#[test]
#[ignore = "runs real apps; cargo test -p livspeil-live --test real_clients -- --ignored --nocapture"]
fn alacritty_opengl() {
    probe(
        "alacritty",
        "alacritty",
        &["-e", "sh", "-c", "seq 1 2000; sleep 2"],
        &[("WINIT_UNIX_BACKEND", "wayland")],
    );
}

#[test]
#[ignore = "runs a real XWayland app; cargo test -p livspeil-live --test real_clients -- --ignored --nocapture"]
fn alacritty_xwayland() {
    probe_owned_with_display(
        "alacritty-xwayland",
        "alacritty",
        vec![
            "-e".to_owned(),
            "sh".to_owned(),
            "-c".to_owned(),
            "seq 1 2000; sleep 2".to_owned(),
        ],
        &[("WINIT_UNIX_BACKEND", "x11")],
        true,
    );
}

#[test]
#[ignore = "runs real apps; cargo test -p livspeil-live --test real_clients -- --ignored --nocapture"]
fn foot_shared_memory() {
    probe("foot", "foot", &["sh", "-c", "seq 1 2000; sleep 2"], &[]);
}

/// A107: how real apps follow their window while the desktop changes its
/// size. Run one with `motion_of_` and its name.
#[test]
#[ignore = "runs real apps; cargo test -p livspeil-live --test real_clients -- --ignored --nocapture"]
fn motion_of_alacritty() {
    let env = [("WINIT_UNIX_BACKEND", "wayland")];
    motion("alacritty", &["-e", "sh", "-c", "seq 1 60; sleep 20"], &env);
}

#[test]
#[ignore = "runs real apps; cargo test -p livspeil-live --test real_clients -- --ignored --nocapture"]
fn motion_of_foot() {
    motion("foot", &["sh", "-c", "seq 1 60; sleep 20"], &[]);
}

#[test]
#[ignore = "runs a real browser; cargo test -p livspeil-live --test real_clients -- --ignored --nocapture"]
fn motion_of_firefox() {
    let profile = tempfile::tempdir().expect("temporary Firefox profile");
    let page = firefox_probe_page(profile.path());
    let args = firefox_args(profile.path(), &page);
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    motion("firefox", &args, &[("MOZ_ENABLE_WAYLAND", "1")]);
}

/// One frame of a window in motion: how large its content is seen, and how
/// large its app's picture is.
#[derive(Clone, Copy)]
struct Step {
    content: (f32, f32),
    picture: (f32, f32),
    /// How long the host took to draw and show this frame.
    took: Duration,
}

/// Start `program`, fill its window and restore it, at 60 frames a second, and
/// print each frame of both: the size the window's content is seen at, the
/// size of the app's picture, and how far the two are apart. A probe: it
/// measures, and fails only where the picture is scaled.
fn motion(program: &str, args: &[&str], extra: &[(&str, &str)]) {
    let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let Some(path) = find(program) else {
        eprintln!("SKIPPING {program}: not installed");
        return;
    };
    let Some(mut fx) = Fx::new_with_scale(false, 1.0) else {
        eprintln!("SKIPPING {program}: no GPU that imports DMA-BUFs");
        return;
    };
    let dir = tempfile::tempdir().expect("a directory");
    let socket = fx.nested.socket_name().expect("listening").to_owned();
    let log = dir.path().join("wire.log");
    let limit = Duration::from_secs(40);
    let _app = Spawned::start(&path, args, &socket, extra, None, &log, limit).expect("started");
    let mut run = Run::default();
    let live = fx.m.live;
    let window = |fx: &Fx| {
        let desktop = live.read(&fx.h.app).desktop();
        let first = desktop.stack().next();
        first.map(|s| (s.id(), s.title().to_owned()))
    };
    let opened = Instant::now();
    while window(&fx).is_none() || !fx.nested.store().borrow().has(WindowId(1)) {
        assert!(opened.elapsed() < Duration::from_secs(20), "no window");
        fx.frame(&mut run);
        std::thread::sleep(FRAME);
    }
    // Let it draw what it starts with.
    for _ in 0..120 {
        fx.frame(&mut run);
        std::thread::sleep(FRAME);
    }
    let (id, _) = window(&fx).expect("open");
    let seen = |fx: &Fx| -> Option<Step> {
        let (_, title) = window(fx)?;
        let content = fx.h.app.find(&format!("window:{title}"))?.child("content");
        let picture = content.child("wayland").child("picture");
        let content = fx.h.app.visual_bounds(content)?;
        let picture = fx.h.app.visual_bounds(picture)?;
        Some(Step {
            content: (content.width, content.height),
            picture: (picture.width, picture.height),
            took: Duration::ZERO,
        })
    };
    let fill = livspeil_desk::Command::Fill(id);
    let restore = livspeil_desk::Command::Restore(id);
    for (what, command) in [("fill", fill), ("restore", restore)] {
        live.update(&mut fx.h.app, |l, cx| {
            l.command(command).expect("done");
            cx.notify();
        });
        let mut steps = Vec::new();
        for _ in 0..75 {
            let began = Instant::now();
            fx.moving_frame(&mut run);
            let took = began.elapsed();
            steps.extend(seen(&fx).map(|step| Step { took, ..step }));
            std::thread::sleep(FRAME.saturating_sub(began.elapsed()));
        }
        report_motion(program, what, &steps);
    }
}

/// Print the frames of one motion and what they add up to.
fn report_motion(program: &str, what: &str, steps: &[Step]) {
    eprintln!("{program} {what}: frame  content      picture      bare      cut");
    let (first, last) = (steps[0].content, steps[steps.len() - 1].content);
    let far = |a: (f32, f32), b: (f32, f32)| (a.0 - b.0).abs() > 0.5 || (a.1 - b.1).abs() > 0.5;
    // The frames in which the window is on its way.
    let moving: Vec<&Step> = steps
        .iter()
        .filter(|s| far(s.content, first) && far(s.content, last))
        .collect();
    let mut pictures: Vec<(f32, f32)> = Vec::new();
    let (mut bare, mut cut) = (0.0_f32, 0.0_f32);
    for (n, s) in steps.iter().enumerate() {
        let d = (s.picture.0 - s.content.0, s.picture.1 - s.content.1);
        let b = (-d.0).max(-d.1).max(0.0);
        let c = d.0.max(d.1).max(0.0);
        if n < 45 {
            eprintln!(
                "{program} {what}: {n:>5}  {:>5.0}x{:<5.0}  {:>5.0}x{:<5.0}  {b:>6.0}  {c:>6.0}",
                s.content.0, s.content.1, s.picture.0, s.picture.1
            );
        }
        if moving.iter().any(|m| std::ptr::eq(*m, s)) {
            (bare, cut) = (bare.max(b), cut.max(c));
            if pictures.last() != Some(&s.picture) {
                pictures.push(s.picture);
            }
        }
    }
    let ms = |d: Duration| d.as_secs_f32() * 1000.0;
    let slowest = moving.iter().map(|s| s.took).max().unwrap_or_default();
    let rest = steps.iter().rev().take(20).map(|s| s.took).max();
    eprintln!(
        "{program} {what}: SUMMARY {} frames on the way, {} pictures of different sizes in them, most bare {bare:.0} px, most cut {cut:.0} px, slowest frame {:.1} ms on the way and {:.1} ms at rest",
        moving.len(),
        pictures.len(),
        ms(slowest),
        ms(rest.unwrap_or_default())
    );
}

#[test]
#[ignore = "runs real apps; cargo test -p livspeil-live --test real_clients -- --ignored --nocapture"]
fn firefox_wayland() {
    let profile = tempfile::tempdir().expect("temporary Firefox profile");
    let page = firefox_probe_page(profile.path());
    let args = firefox_args(profile.path(), &page);
    probe_owned("firefox", "firefox", args, &[("MOZ_ENABLE_WAYLAND", "1")]);
}

#[test]
#[ignore = "runs a real fractional-scale browser; cargo test -p livspeil-live --test real_clients -- --ignored --nocapture"]
fn firefox_wayland_fractional_scale() {
    let profile = tempfile::tempdir().expect("temporary Firefox profile");
    let page = firefox_probe_page(profile.path());
    let args = firefox_args(profile.path(), &page);
    probe_owned_with_checks(
        "firefox-fractional",
        "firefox",
        args,
        &[("MOZ_ENABLE_WAYLAND", "1")],
        false,
        ProbeChecks {
            minimum_host_frames: Some(45),
            require_fractional_scale: true,
            expected_picture_size: Some((1132, 744)),
            scale: 1.5,
            ..ProbeChecks::default()
        },
    );
}

#[test]
#[ignore = "runs a real XWayland app; cargo test -p livspeil-live --test real_clients -- --ignored --nocapture"]
fn firefox_xwayland() {
    let profile = tempfile::tempdir().expect("temporary Firefox profile");
    let page = firefox_probe_page(profile.path());
    let args = firefox_args(profile.path(), &page);
    probe_owned_with_display(
        "firefox-xwayland",
        "firefox",
        args,
        &[("MOZ_ENABLE_WAYLAND", "0"), ("GDK_BACKEND", "x11")],
        true,
    );
}

/// A deterministic local page for browser probes. It keeps the browser's
/// compositor producing real page updates without depending on network
/// access, a profile outside the test's temporary directory, or a video
/// decoder. The moving bands make a stale or undersized surface visible in a
/// physical readback and exercise repeated content commits.
const FIREFOX_PROBE_HTML: &str = r##"<!doctype html>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>Livspeil browser probe</title>
<style>
  :root, body { width: 100%; height: 100%; margin: 0; overflow: hidden; }
  body { background: #101820; }
  canvas { display: block; width: 100%; height: 100%; }
</style>
<canvas id="probe" width="960" height="540"></canvas>
<script>
  const canvas = document.getElementById("probe");
  const context = canvas.getContext("2d", { alpha: false });
  let tick = 0;
  function draw() {
    const width = canvas.width;
    const height = canvas.height;
    const phase = (tick++ % width);
    context.fillStyle = "#101820";
    context.fillRect(0, 0, width, height);
    context.fillStyle = "#31c48d";
    context.fillRect(phase, 0, 160, height);
    context.fillStyle = "#f59e0b";
    context.fillRect((width - phase) % width, height / 3, 96, height / 3);
    requestAnimationFrame(draw);
  }
  draw();
</script>"##;

fn firefox_probe_page(profile: &std::path::Path) -> std::path::PathBuf {
    let page = profile.join("livspeil-probe.html");
    std::fs::write(&page, FIREFOX_PROBE_HTML).expect("write Firefox probe page");
    page
}

fn firefox_args(profile: &std::path::Path, page: &std::path::Path) -> Vec<String> {
    vec![
        "--no-remote".to_owned(),
        "--new-instance".to_owned(),
        "--profile".to_owned(),
        profile.display().to_string(),
        format!("file://{}", page.display()),
    ]
}

#[test]
#[ignore = "runs a real local video client; cargo test -p livspeil-live --test real_clients -- --ignored --nocapture"]
fn ffplay_wayland_video() {
    if find("ffplay").is_none() {
        eprintln!("SKIPPING ffplay-video: ffplay is not installed");
        return;
    }
    probe_video(
        "ffplay-video",
        ffplay_args(),
        &[("SDL_VIDEODRIVER", "wayland")],
    );
}

#[test]
#[ignore = "runs a real fractional-scale video client; cargo test -p livspeil-live --test real_clients -- --ignored --nocapture"]
fn ffplay_wayland_video_fractional_scale() {
    if find("ffplay").is_none() {
        eprintln!("SKIPPING ffplay-video-fractional: ffplay is not installed");
        return;
    }
    probe_video_at_scale(
        "ffplay-video-fractional",
        ffplay_args(),
        &[("SDL_VIDEODRIVER", "wayland")],
        1.5,
    );
}

#[test]
#[ignore = "runs a real XWayland video client; cargo test -p livspeil-live --test real_clients -- --ignored --nocapture"]
fn ffplay_xwayland_video() {
    if find("ffplay").is_none() {
        eprintln!("SKIPPING ffplay-xwayland-video: ffplay is not installed");
        return;
    }
    probe_video_with_display(
        "ffplay-xwayland-video",
        "ffplay",
        ffplay_args(),
        &[("SDL_VIDEODRIVER", "x11")],
    );
}

fn ffplay_args() -> Vec<String> {
    vec![
        "-hide_banner".to_owned(),
        "-loglevel".to_owned(),
        "error".to_owned(),
        "-f".to_owned(),
        "lavfi".to_owned(),
        "-i".to_owned(),
        "testsrc2=size=640x360:rate=30".to_owned(),
        "-t".to_owned(),
        "4".to_owned(),
        "-autoexit".to_owned(),
    ]
}

/// Real Firefox on a desktop of its own, its windows clicked through Live as
/// the seat does, and what it says and hears.
struct Browser {
    fx: Fx,
    run: Run,
    _app: Spawned,
    /// Its profile, and in it the log of its protocol.
    profile: tempfile::TempDir,
}

impl Browser {
    /// Firefox with a window for each of `titles`, or `None` (said) without it
    /// or a GPU.
    fn start(titles: &[&str]) -> Option<Self> {
        let Some(path) = find("firefox") else {
            eprintln!("SKIPPING: firefox is not installed");
            return None;
        };
        let Some(fx) = Fx::new_with_scale(false, 1.0) else {
            eprintln!("SKIPPING: no GPU that imports DMA-BUFs");
            return None;
        };
        let profile = tempfile::tempdir().expect("profile");
        // Smaller than the desktop, so that each window has a place of its own.
        let mut args = ["--width", "560", "--height", "360"]
            .map(str::to_owned)
            .to_vec();
        args.extend(firefox_args(profile.path(), Path::new("")));
        args.pop();
        for title in titles {
            let page = profile.path().join(format!("{title}.html"));
            let html = FIREFOX_PROBE_HTML.replace("Livspeil browser probe", title);
            std::fs::write(&page, html).expect("page");
            args.extend([
                "--new-window".to_owned(),
                format!("file://{}", page.display()),
            ]);
        }
        let argv: Vec<&str> = args.iter().map(String::as_str).collect();
        let socket = fx.nested.socket_name().expect("listening").to_owned();
        let log = profile.path().join("wire.log");
        let extra = [("MOZ_ENABLE_WAYLAND", "1")];
        let limit = Duration::from_secs(30);
        let app = Spawned::start(&path, &argv, &socket, &extra, None, &log, limit);
        let mut browser = Self {
            fx,
            run: Run::default(),
            _app: app.expect("firefox"),
            profile,
        };
        for title in titles {
            browser.until_open(title);
        }
        browser.frames(60);
        Some(browser)
    }

    fn frames(&mut self, n: u32) {
        for _ in 0..n {
            self.fx.frame(&mut self.run);
            std::thread::sleep(FRAME);
        }
    }

    fn rect(&self, title: &str) -> Option<Rect> {
        let desktop = self.fx.m.live.read(&self.fx.h.app).desktop();
        let mut windows = desktop.stack();
        windows
            .find(|s| s.title().contains(title))
            .map(|s| s.rect())
    }

    fn until_open(&mut self, title: &str) {
        let start = Instant::now();
        while self.rect(title).is_none() {
            assert!(start.elapsed() < Duration::from_secs(10), "no {title}");
            self.frames(5);
        }
    }

    /// Put window `title` with its corner at `x`, `y`: a place in its content.
    fn place(&mut self, title: &str, (x, y): (f32, f32)) -> (f32, f32) {
        let (at, live) = (self.rect(title).expect("open"), self.fx.m.live);
        live.update(&mut self.fx.h.app, |l, cx| {
            let surface = l.desktop().stack().find(|s| s.title().contains(title));
            let surface = surface.map(livspeil_desk::Surface::id).expect("open");
            let rect = Rect::new(x, y, at.width, at.height);
            l.command(livspeil_desk::Command::Place { surface, rect })
                .expect("placed");
            cx.notify();
        });
        self.fx.h.advance(Duration::from_secs(2));
        self.frames(10);
        (x + 40.0, y + 130.0)
    }

    fn pointer(&mut self, kind: PointerKind, (x, y): (f32, f32)) {
        self.fx.h.app.dispatch(InputEvent::Pointer(PointerEvent {
            kind,
            position: livspeil_ui_layout::Point::new(x, y),
            modifiers: Modifiers::NONE,
            time: Duration::ZERO,
        }));
        self.fx.step();
    }

    /// Move to `to` in `steps` frames, as a hand does.
    fn glide(&mut self, from: (f32, f32), to: (f32, f32), steps: u16) {
        for n in 1..=steps {
            let t = f32::from(n) / f32::from(steps);
            let at = (from.0 + (to.0 - from.0) * t, from.1 + (to.1 - from.1) * t);
            self.pointer(PointerKind::Move, at);
            self.frames(1);
        }
    }

    /// Right click at `at`, the button down for `held` frames; Firefox's menus
    /// meanwhile: opened, closed by Live, and gone.
    fn right_click(&mut self, at: (f32, f32), held: u32) -> (usize, usize, usize) {
        let log = self.profile.path().join("wire.log");
        let read = || std::fs::read_to_string(&log).unwrap_or_default();
        let before = read().lines().count();
        self.pointer(PointerKind::Move, at);
        self.pointer(PointerKind::Down(MouseButton::Right), at);
        self.frames(held);
        self.pointer(PointerKind::Up(MouseButton::Right), at);
        self.frames(30);
        let wire = read();
        let said = |what: &str| {
            let lines = wire.lines().skip(before);
            lines
                .filter(|line| line.contains("xdg_popup#") && line.contains(what))
                .count()
        };
        (said(".get_popup("), said(".popup_done("), said(".destroy("))
    }
}

/// Firefox's context menu, opened by a right click through Live while another
/// app's window is focused: with no menu there, then with one that holds the
/// grab (A79). It opens with the first click and stays. With its own menu
/// open, Firefox takes the click to close it, as it does anywhere.
#[test]
#[ignore = "runs a real browser; cargo test -p livspeil-live --test real_clients -- --ignored --nocapture"]
fn firefox_menu_from_another_window() {
    let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut browser) = Browser::start(&["one"]) else {
        return;
    };
    let (ours, theirs) = std::os::unix::net::UnixStream::pair().expect("pair");
    browser.fx.nested.sender().send(ToFloor::AddClient(ours));
    let conn = wayland_client::Connection::from_socket(theirs).expect("connection");
    let config = ClientConfig {
        title: "other".to_owned(),
        ..ClientConfig::default()
    };
    let (mut other, mut queue) = TestClient::new(&conn, config).expect("client");
    let start = Instant::now();
    while browser.rect("other").is_none() || !other.keyboard_focus {
        assert!(start.elapsed() < Duration::from_secs(5), "no other window");
        browser.frames(1);
        queue.roundtrip(&mut other).expect("other");
    }
    let on_firefox = browser.place("one", (600.0, 380.0));
    let on_other = browser.place("other", (20.0, 40.0));
    assert_eq!(
        browser.right_click(on_firefox, 5),
        (1, 0, 0),
        "focused by it"
    );
    let again = (on_firefox.0 + 300.0, on_firefox.1 + 20.0);
    println!(
        "with its own menu open: {:?}",
        browser.right_click(again, 5)
    );

    browser.pointer(PointerKind::Move, on_other);
    browser.pointer(PointerKind::Down(MouseButton::Right), on_other);
    queue.roundtrip(&mut other).expect("other");
    let (qh, serial) = (queue.handle(), other.pointer_serial);
    other
        .create_grabbing_popup(&qh, (80, 40), (30, 20), serial)
        .expect("popup");
    for _ in 0..10 {
        queue.roundtrip(&mut other).expect("other");
        browser.frames(1);
    }
    browser.pointer(PointerKind::Up(MouseButton::Right), on_other);
    queue.roundtrip(&mut other).expect("other");
    assert!(other.popup_configured && !other.popup_done, "its menu");
    let opened = browser.right_click(on_firefox, 5);
    queue.roundtrip(&mut other).expect("other");
    assert!(other.popup_done, "the other's menu stayed");
    assert_eq!(opened, (1, 0, 0), "with the other's menu open");
}

/// Two windows of one Firefox, a right click in each in turn while the other's
/// menu is open, the pointer passing over that menu, with short and long
/// clicks (A79): each click closes the one menu and opens the next.
#[test]
#[ignore = "runs a real browser; cargo test -p livspeil-live --test real_clients -- --ignored --nocapture"]
fn firefox_menu_from_its_other_window() {
    let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut browser) = Browser::start(&["one", "two"]) else {
        return;
    };
    let places = [
        browser.place("one", (600.0, 380.0)),
        browser.place("two", (20.0, 40.0)),
    ];
    assert_eq!(browser.right_click(places[0], 1), (1, 0, 0));
    let mut last = places[0];
    for (round, held) in [0, 1, 6, 0, 1, 6, 0, 1, 6].into_iter().enumerate() {
        let (x, y) = places[(round + 1) % 2];
        let at = (x + 20.0 * round as f32, y + 12.0 * (round % 3) as f32);
        let over_menu = (last.0 + 40.0, last.1 + 60.0);
        browser.glide(last, over_menu, 4);
        browser.glide(over_menu, at, 6);
        let menus = browser.right_click(at, held);
        assert_eq!(menus, (1, 1, 1), "round {round}");
        last = at;
    }
}

/// Live headless with the Floor listening, and a GPU device given to its
/// picture source.
struct Fx {
    h: TestHost,
    m: Mounted,
    nested: Nested,
    pictures: Pictures,
    device: wgpu::Device,
    queue: wgpu::Queue,
    _bridge: PaintBridge,
}

impl Fx {
    fn new_with_scale(xwayland: bool, scale: f64) -> Option<Fx> {
        let (instance, adapter, device, queue) = gpu()?;
        let bridge = PaintBridge::new(PaintFonts::test());
        let mut app = App::new();
        app.set_text_measurer(bridge.text.measurer());
        let env = Env::new(&mut app, FontSystem::test());
        let live = Live::new(Rect::new(0.0, 0.0, W, H));
        let m = mount(&mut app, &env, live, 0.0);
        let mut h = TestHost::new(app, ViewSize::new(W, H));
        h.app.set_scale_factor(scale as f32);
        h.run_until_idle(1000);
        let options = ServerOptions {
            output: (1200, 800),
            scale,
            listen: true,
            xwayland,
            presentation: false,
            layer_shell: false,
            text_input: false,
            ..ServerOptions::default()
        };
        let nested = Nested::start(&h.app, m.live, options, || {}).expect("server");
        // The picture source knows the GPU before any app starts: the
        // Floor offers `linux-dmabuf-v1` from the first connection.
        let mut pictures = nested.pictures();
        pictures.attach(&SurfaceGpu {
            instance: &instance,
            adapter: &adapter,
            device: &device,
            queue: &queue,
        });
        let mut fx = Fx {
            h,
            m,
            nested,
            pictures,
            device,
            queue,
            _bridge: bridge,
        };
        // Let the Floor take the GPU's layouts before the app connects.
        for _ in 0..10 {
            fx.step();
            std::thread::sleep(Duration::from_millis(10));
        }
        Some(fx)
    }

    /// The picture of window `id` as it is now, `size` pixels.
    fn read(&mut self, id: u64, size: (u32, u32)) -> Option<Readback> {
        let (width, height) = size;
        let request = SurfaceRequest { id, width, height };
        let shown = self.pictures.picture(&mut self.h.app, request)?;
        Some(read_surface(&self.device, &self.queue, &shown, size))
    }

    /// The Floor's messages, then Live.
    fn step(&mut self) {
        self.nested.pump(&mut self.h.app);
        self.h.run_until_idle(2000);
    }

    /// One host frame: every known window is drawn through the picture
    /// source, the GPU work is waited for, then the Floor's messages.
    fn frame(&mut self, run: &mut Run) {
        self.show(run);
        self.step();
        self.pictures.maintain();
    }

    /// One host frame of a motion: as [`Self::frame`], but the desktop goes
    /// one frame on and no further, as on a screen.
    fn moving_frame(&mut self, run: &mut Run) {
        self.show(run);
        self.nested.pump(&mut self.h.app);
        self.h.step();
        self.pictures.maintain();
    }

    /// Every known window is drawn through the picture source and shown.
    fn show(&mut self, run: &mut Run) {
        let store = self.nested.store();
        let mut scene = livspeil_ui_core::Scene::default();
        for id in 1..=8 {
            let window = WindowId(id);
            if !store.borrow().has(window) {
                continue;
            }
            let size = store.borrow().size(window);
            if let Some(size) = size {
                run.sizes.insert(id, size);
            }
            let (width, height) = size.unwrap_or((1, 1));
            let request = SurfaceRequest { id, width, height };
            scene.commands.push(livspeil_ui_core::PaintCmd::Surface(
                livspeil_ui_core::SurfaceRun {
                    element: livspeil_ui_core::ElementId(id),
                    rect: livspeil_ui_layout::Rect::new(0.0, 0.0, width as f32, height as f32),
                    radii: livspeil_ui_layout::Corners::all(0.0),
                    surface: livspeil_ui_core::SurfaceId(id),
                    placeholder: livspeil_ui_theme::Color::srgb(0.0, 0.0, 0.0, 1.0),
                },
            ));
            if self.pictures.picture(&mut self.h.app, request).is_some() {
                run.frames += 1;
                match store.borrow().shows_gpu(window) {
                    Some(buffer) => {
                        run.direct += 1;
                        run.shown.insert(buffer);
                    }
                    None => run.textured += 1,
                }
            }
        }
        let _ = self.device.poll(wgpu::PollType::Wait {
            submission_index: None,
            timeout: Some(Duration::from_secs(1)),
        });
        // The frame is shown: its refresh answers every window it drew.
        self.pictures.presented(&scene);
    }
}

/// A Vulkan adapter and device that import DMA-BUFs, or `None` (said).
fn gpu() -> Option<(wgpu::Instance, wgpu::Adapter, wgpu::Device, wgpu::Queue)> {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: wgpu::Backends::VULKAN,
        ..wgpu::InstanceDescriptor::new_without_display_handle()
    });
    let Ok(adapter) = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::HighPerformance,
        force_fallback_adapter: false,
        compatible_surface: None,
        apply_limit_buckets: false,
    })) else {
        eprintln!("SKIPPING: no Vulkan adapter");
        return None;
    };
    let feature = wgpu::Features::VULKAN_EXTERNAL_MEMORY_DMA_BUF;
    if !adapter.features().contains(feature) {
        eprintln!(
            "SKIPPING: {} cannot import DMA-BUFs",
            adapter.get_info().name
        );
        return None;
    }
    let Ok((device, queue)) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        required_features: feature,
        ..wgpu::DeviceDescriptor::default()
    })) else {
        eprintln!("SKIPPING: no device with DMA-BUF import");
        return None;
    };
    eprintln!("GPU: {}", adapter.get_info().name);
    Some((instance, adapter, device, queue))
}

/// What one run saw from Live's side.
#[derive(Default)]
struct Run {
    /// Host frames that showed a window, over every window.
    frames: u64,
    /// Of those, drawn from the app's GPU buffer as it is.
    direct: u64,
    /// Of those, drawn from the window's own texture (a shared-memory
    /// upload, or a GPU buffer's part copied).
    textured: u64,
    /// The GPU buffers shown as they are.
    shown: HashSet<u64>,
    /// The last logical size of each window's picture.
    sizes: BTreeMap<u64, (u32, u32)>,
    /// When the first window opened on Live's desktop.
    opened: Option<Duration>,
    /// Live's windows: title, app id, rect.
    seen: BTreeMap<String, (String, String, Rect)>,
    /// The most CPU time seen for the app's processes, in clock ticks.
    cpu: u64,
    /// When the app exited by itself, if it did.
    exited: Option<Duration>,
    /// GPU buffers Live had given back when the app quit or was stopped.
    released_while_running: u64,
}

/// An app started for a probe: killed with its process group and waited
/// for when dropped, and by a watchdog after [`LIMIT`] whatever happens.
struct Spawned {
    child: Child,
    pid: u32,
    /// Set once the app was killed and waited for; held while killing.
    done: Arc<Mutex<bool>>,
}

impl Spawned {
    fn start(
        program: &Path,
        args: &[&str],
        socket: &str,
        extra: &[(&str, &str)],
        display: Option<u32>,
        log: &Path,
        limit: Duration,
    ) -> std::io::Result<Spawned> {
        let stderr = std::fs::File::create(log)?;
        let stdout = stderr.try_clone()?;
        let mut cmd = Command::new(program);
        cmd.args(args).env_clear();
        for key in ["PATH", "HOME", "XDG_RUNTIME_DIR", "LANG"] {
            if let Some(value) = std::env::var_os(key) {
                cmd.env(key, value);
            }
        }
        cmd.env("WAYLAND_DISPLAY", socket)
            .env("XDG_SESSION_TYPE", "wayland")
            .env("XDG_CURRENT_DESKTOP", "Livspeil")
            .env("XDG_SESSION_DESKTOP", "livspeil")
            .env("WAYLAND_DEBUG", "client")
            .envs(extra.iter().copied())
            .stdin(Stdio::null())
            .stdout(stdout)
            .stderr(stderr)
            // Its own process group, so that its children go with it.
            .process_group(0);
        if let Some(display) = display {
            // Keep Livspeil's Wayland socket available just as production
            // launches do; GDK_BACKEND/MOZ_ENABLE_WAYLAND select Firefox's
            // X11 backend while DISPLAY points at the owned XWayland.
            cmd.env("DISPLAY", format!(":{display}"));
        }
        let child = cmd.spawn()?;
        let pid = child.id();
        let done = Arc::new(Mutex::new(false));
        let watched = done.clone();
        std::thread::spawn(move || {
            let deadline = Instant::now() + limit;
            while Instant::now() < deadline {
                if *watched.lock().unwrap_or_else(|e| e.into_inner()) {
                    return;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            let done = watched.lock().unwrap_or_else(|e| e.into_inner());
            if !*done {
                eprintln!("WATCHDOG: the app ran {limit:?}; killed");
                kill_tree(pid);
            }
        });
        Ok(Spawned { child, pid, done })
    }

    /// Kill the app and its children, and wait for it.
    fn stop(&mut self) {
        let mut done = self.done.lock().unwrap_or_else(|e| e.into_inner());
        if !*done {
            kill_tree(self.pid);
            let _ = self.child.kill();
            let _ = self.child.wait();
            *done = true;
        }
    }
}

impl Drop for Spawned {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Kill process group `pid` and every process under `pid`.
fn kill_tree(pid: u32) {
    let mut targets: Vec<String> = descendants(pid).iter().map(u32::to_string).collect();
    targets.push(format!("-{pid}"));
    let _ = Command::new("kill")
        .arg("-KILL")
        .arg("--")
        .args(&targets)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

/// What `/proc/<pid>/stat` says: parent, state, and CPU ticks of the
/// process and its waited-for children (utime, stime, cutime, cstime).
fn stat(pid: u32) -> Option<(u32, char, u64)> {
    let text = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    // The name is in parentheses and may hold spaces.
    let rest = &text[text.rfind(')')? + 2..];
    let fields: Vec<&str> = rest.split_whitespace().collect();
    let state = fields.first()?.chars().next()?;
    let ppid = fields.get(1)?.parse().ok()?;
    let ticks = (11..=14)
        .map(|i| fields.get(i).and_then(|f| f.parse::<u64>().ok()))
        .sum::<Option<u64>>()?;
    Some((ppid, state, ticks))
}

/// Every process under `root`, not `root` itself.
fn descendants(root: u32) -> Vec<u32> {
    let mut parents: HashMap<u32, Vec<u32>> = HashMap::new();
    if let Ok(dir) = std::fs::read_dir("/proc") {
        for entry in dir.flatten() {
            let Some(pid) = entry.file_name().to_str().and_then(|n| n.parse().ok()) else {
                continue;
            };
            if let Some((ppid, _, _)) = stat(pid) {
                parents.entry(ppid).or_default().push(pid);
            }
        }
    }
    let mut out = Vec::new();
    let mut todo = vec![root];
    while let Some(p) = todo.pop() {
        for &c in parents.get(&p).map_or(&[][..], Vec::as_slice) {
            out.push(c);
            todo.push(c);
        }
    }
    out
}

/// CPU ticks of `root` and every process under it (a process waited for
/// is in its parent's children's time), and `root`'s state.
fn cpu_ticks(root: u32) -> Option<(u64, char)> {
    let (_, state, mut ticks) = stat(root)?;
    for pid in descendants(root) {
        ticks += stat(pid).map_or(0, |(_, _, t)| t);
    }
    Some((ticks, state))
}

/// Clock ticks per second, from `getconf CLK_TCK`, or 100 (said).
fn clock_ticks() -> (u64, &'static str) {
    Command::new("getconf")
        .arg("CLK_TCK")
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .and_then(|s| s.trim().parse().ok())
        .map_or((100, "assumed"), |t| (t, "getconf CLK_TCK"))
}

/// `program` on `PATH`.
fn find(program: &str) -> Option<PathBuf> {
    std::env::var_os("PATH").and_then(|paths| {
        std::env::split_paths(&paths)
            .map(|dir| dir.join(program))
            .find(|p| p.is_file())
    })
}

/// Start `program` with `args` against a fresh nested Live, draw for
/// [`RUN`], stop it, and print what happened.
fn probe(name: &str, program: &str, args: &[&str], extra: &[(&str, &str)]) {
    probe_owned(
        name,
        program,
        args.iter().map(|arg| (*arg).to_owned()).collect(),
        extra,
    );
}

/// The owned-argument form is used for probes that need an isolated
/// temporary profile or another per-run path.
fn probe_owned(name: &str, program: &str, args: Vec<String>, extra: &[(&str, &str)]) {
    probe_owned_with_display(name, program, args, extra, false);
}

/// Start a deterministic local video and require enough surface commits to
/// prove that playback progressed beyond the initial frame. This is separate
/// from the ordinary client probe because a window opening successfully does
/// not establish that a video presentation loop is making progress.
fn probe_video(name: &str, args: Vec<String>, extra: &[(&str, &str)]) {
    probe_video_at_scale(name, args, extra, 1.0);
}

fn probe_video_at_scale(name: &str, args: Vec<String>, extra: &[(&str, &str)], scale: f64) {
    probe_owned_with_checks(
        name,
        "ffplay",
        args,
        extra,
        false,
        ProbeChecks {
            minimum_commits: Some(45),
            minimum_frame_dones: Some(30),
            scale,
            ..ProbeChecks::default()
        },
    );
}

fn probe_video_with_display(name: &str, program: &str, args: Vec<String>, extra: &[(&str, &str)]) {
    probe_owned_with_checks(
        name,
        program,
        args,
        extra,
        true,
        ProbeChecks {
            minimum_host_frames: Some(45),
            ..ProbeChecks::default()
        },
    );
}

/// Start a real client, optionally through the private XWayland display that
/// this nested compositor owns. The readiness wait is bounded: a missing or
/// broken XWayland installation is reported as a probe skip rather than
/// hanging the test process.
fn probe_owned_with_display(
    name: &str,
    program: &str,
    args: Vec<String>,
    extra: &[(&str, &str)],
    xwayland: bool,
) {
    probe_owned_with_checks(name, program, args, extra, xwayland, ProbeChecks::default());
}

#[derive(Clone, Copy)]
struct ProbeChecks {
    minimum_commits: Option<u32>,
    minimum_frame_dones: Option<u32>,
    minimum_host_frames: Option<u64>,
    require_fractional_scale: bool,
    expected_picture_size: Option<(u32, u32)>,
    scale: f64,
}

impl Default for ProbeChecks {
    fn default() -> Self {
        Self {
            minimum_commits: None,
            minimum_frame_dones: None,
            minimum_host_frames: None,
            require_fractional_scale: false,
            expected_picture_size: None,
            scale: 1.0,
        }
    }
}

fn probe_owned_with_checks(
    name: &str,
    program: &str,
    args: Vec<String>,
    extra: &[(&str, &str)],
    xwayland: bool,
    checks: ProbeChecks,
) {
    let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let Some(path) = find(program) else {
        eprintln!("SKIPPING {name}: {program} is not installed");
        return;
    };
    let parent = std::env::var("WAYLAND_DISPLAY").ok();
    let runtime = std::env::var_os("XDG_RUNTIME_DIR").expect("XDG_RUNTIME_DIR");
    let parent_active = parent.as_ref().is_some_and(|display| {
        std::os::unix::net::UnixStream::connect(Path::new(&runtime).join(display)).is_ok()
    });
    let Some(mut fx) = Fx::new_with_scale(xwayland, checks.scale) else {
        eprintln!("SKIPPING {name}: no GPU that imports DMA-BUFs");
        return;
    };
    let display = if xwayland {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if let Some(display) = fx.nested.xdisplay().get() {
                break Some(display);
            }
            if Instant::now() >= deadline {
                eprintln!("SKIPPING {name}: XWayland did not become ready");
                return;
            }
            fx.step();
            std::thread::sleep(Duration::from_millis(10));
        }
    } else {
        None
    };
    let socket = fx.nested.socket_name().expect("listening").to_owned();
    // The app may only ever see this server's socket.
    if parent_active {
        assert_ne!(
            parent.as_deref(),
            Some(socket.as_str()),
            "not the desktop's"
        );
    }
    assert!(socket.starts_with("wayland-") && !socket.contains('/'));
    assert!(
        Path::new(&runtime).join(&socket).exists(),
        "the server's socket is there"
    );
    let log = std::env::temp_dir().join(format!("livspeil-real-{name}-{}.log", std::process::id()));
    let argv: Vec<&str> = args.iter().map(String::as_str).collect();
    let mut app =
        Spawned::start(&path, &argv, &socket, extra, display, &log, LIMIT).expect("start the app");
    let mut run = Run::default();
    let start = Instant::now();
    let mut next = start;
    let mut sampled = start;
    while start.elapsed() < RUN {
        fx.frame(&mut run);
        if run.opened.is_none() {
            let any = fx.m.live.read(&fx.h.app).desktop().stack().next().is_some();
            if any {
                run.opened = Some(start.elapsed());
            }
        }
        for s in fx.m.live.read(&fx.h.app).desktop().stack() {
            run.seen.insert(
                s.id().to_string(),
                (s.title().to_owned(), s.app_id().to_owned(), s.rect()),
            );
        }
        if sampled.elapsed() >= Duration::from_millis(100) {
            sampled = Instant::now();
            if let Some((ticks, state)) = cpu_ticks(app.pid) {
                run.cpu = run.cpu.max(ticks);
                if state == 'Z' && run.exited.is_none() {
                    run.exited = Some(start.elapsed());
                    run.released_while_running = fx.nested.store().borrow().counts().released;
                }
            }
        }
        next += FRAME;
        if let Some(wait) = next.checked_duration_since(Instant::now()) {
            std::thread::sleep(wait);
        } else {
            next = Instant::now();
        }
    }
    if let Some((ticks, _)) = cpu_ticks(app.pid) {
        run.cpu = run.cpu.max(ticks);
    }
    let ran = start.elapsed();
    if run.exited.is_none() {
        run.released_while_running = fx.nested.store().borrow().counts().released;
    }
    app.stop();
    // Frames until its windows are gone (a second at most): what is
    // given back then, and what Live still holds of a closed window.
    let store = fx.nested.store();
    let open = |store: &Store| (1..=8).any(|id| store.has(WindowId(id)));
    for _ in 0..60 {
        if !open(&store.borrow()) {
            break;
        }
        fx.frame(&mut Run::default());
    }
    for _ in 0..5 {
        fx.frame(&mut Run::default());
    }
    let counts = store.borrow().counts();
    let held: Vec<(u64, u64)> = (1..=8)
        .filter(|&id| !store.borrow().has(WindowId(id)))
        .filter_map(|id| store.borrow().shows_gpu(WindowId(id)).map(|b| (id, b)))
        .collect();
    let wire = Wire::read(&log);
    let failure = if !held.is_empty() {
        Some(format!(
            "{name}: closed windows still retain GPU buffers: {held:?}"
        ))
    } else if run.opened.is_none() {
        Some(format!(
            "{name}: client never opened a Live window; see {}",
            log.display()
        ))
    } else if !xwayland && wire.commits == 0 {
        Some(format!(
            "{name}: client never committed a surface; see {}",
            log.display()
        ))
    } else if checks
        .minimum_commits
        .is_some_and(|minimum| wire.commits < minimum)
    {
        Some(format!(
            "{name}: video made only {} surface commits; expected at least {}; see {}",
            wire.commits,
            checks.minimum_commits.expect("checked above"),
            log.display()
        ))
    } else if checks
        .minimum_frame_dones
        .is_some_and(|minimum| wire.frame_dones < minimum)
    {
        Some(format!(
            "{name}: client completed only {} frame callbacks; expected at least {}; see {}",
            wire.frame_dones,
            checks.minimum_frame_dones.expect("checked above"),
            log.display()
        ))
    } else if checks
        .minimum_host_frames
        .is_some_and(|minimum| run.frames < minimum)
    {
        Some(format!(
            "{name}: video produced only {} host frames; expected at least {}; see {}",
            run.frames,
            checks.minimum_host_frames.expect("checked above"),
            log.display()
        ))
    } else if checks.require_fractional_scale
        && !wire.bound.contains_key("wp_fractional_scale_manager_v1")
    {
        Some(format!(
            "{name}: client did not bind wp_fractional_scale_manager_v1; see {}",
            log.display()
        ))
    } else if checks
        .expected_picture_size
        .is_some_and(|expected| !run.sizes.values().any(|&size| size == expected))
    {
        Some(format!(
            "{name}: expected a {}x{} logical picture, saw {:?}; see {}",
            checks.expected_picture_size.expect("checked above").0,
            checks.expected_picture_size.expect("checked above").1,
            run.sizes.values().collect::<Vec<_>>(),
            log.display()
        ))
    } else if !wire.errors.is_empty() {
        Some(format!(
            "{name}: Wayland protocol errors: {:?}; see {}",
            wire.errors,
            log.display()
        ))
    } else {
        None
    };
    // `counts.released` is a count of release operations, not commits: one
    // operation can acknowledge many commits of one buffer. The exact
    // compositor-side ownership assertion is `held.is_empty()` above.
    report(
        name,
        &format!("{program} {}", args.join(" ")),
        &socket,
        &log,
        ran,
        &run,
        counts,
        &held,
        &wire,
        checks.scale,
    );
    // Release the Vulkan device, queue and nested server before the next
    // serialized probe creates its own device. This keeps cross-probe
    // teardown deterministic on drivers that retain global queue state.
    drop(fx);
    if let Some(failure) = failure {
        panic!("{failure}");
    }
}

/// What the app's `WAYLAND_DEBUG=client` log says.
#[derive(Default)]
struct Wire {
    /// Globals offered: name and version.
    offered: BTreeMap<String, u32>,
    /// Globals bound: name and version.
    bound: BTreeMap<String, u32>,
    /// DMA-BUF buffers made: (format, modifier, width, height) and how
    /// many.
    dmabufs: BTreeMap<(u32, u64, u32, u32), u32>,
    /// Shared-memory buffers made.
    shm_buffers: u32,
    /// Surface commits.
    commits: u32,
    /// Buffer releases the app received.
    releases: u32,
    /// Frame requests the app sent.
    frames_asked: u32,
    /// Frame callbacks the app received (`done` of a callback made by
    /// `wl_surface.frame`, not of a sync).
    frame_dones: u32,
    /// Wayland protocol errors received from the server.
    errors: Vec<String>,
    /// The first lines that are not protocol messages (the app's own).
    other: Vec<String>,
}

impl Wire {
    fn read(log: &Path) -> Wire {
        let mut wire = Wire::default();
        let Ok(text) = std::fs::read_to_string(log) else {
            wire.errors.push(format!("cannot read {}", log.display()));
            return wire;
        };
        // Params object id: (modifier, ...) from `add`.
        let mut params: HashMap<String, u64> = HashMap::new();
        // `create` waits for `created`: params id to (format, w, h).
        let mut pending: HashMap<String, (u32, u32, u32)> = HashMap::new();
        // Callbacks made by `wl_surface.frame` and not done yet.
        let mut frames: HashSet<String> = HashSet::new();
        for line in text.lines() {
            let Some(message) = message_of(line) else {
                if wire.other.len() < 12 && !line.trim().is_empty() {
                    wire.other.push(line.to_owned());
                }
                continue;
            };
            let request = message.0;
            let (object, call, args) = (message.1, message.2, message.3);
            let iface = object.split('#').next().unwrap_or("");
            match (request, iface, call) {
                (false, "wl_registry", "global") => {
                    if let Some((name, version)) = global_of(args) {
                        wire.offered.insert(name, version);
                    }
                }
                (true, "wl_registry", "bind") => {
                    if let Some((name, version)) = global_of(args) {
                        wire.bound.insert(name, version);
                    }
                }
                (true, "zwp_linux_buffer_params_v1", "add") => {
                    let a = split_args(args);
                    let hi: u64 = a.get(4).and_then(|v| v.parse().ok()).unwrap_or(0);
                    let lo: u64 = a.get(5).and_then(|v| v.parse().ok()).unwrap_or(0);
                    params.insert(object.to_owned(), (hi << 32) | lo);
                }
                (true, "zwp_linux_buffer_params_v1", "create_immed") => {
                    // new id wl_buffer#N, width, height, format, flags
                    let a = split_args(args);
                    let n = |i: usize| a.get(i).and_then(|v| v.parse().ok()).unwrap_or(0);
                    let modifier = params.get(object).copied().unwrap_or(u64::MAX);
                    *wire
                        .dmabufs
                        .entry((n(3), modifier, n(1), n(2)))
                        .or_default() += 1;
                }
                (true, "zwp_linux_buffer_params_v1", "create") => {
                    let a = split_args(args);
                    let n = |i: usize| a.get(i).and_then(|v| v.parse().ok()).unwrap_or(0);
                    pending.insert(object.to_owned(), (n(2), n(0), n(1)));
                }
                (false, "zwp_linux_buffer_params_v1", "created") => {
                    if let Some((format, w, h)) = pending.remove(object) {
                        let modifier = params.get(object).copied().unwrap_or(u64::MAX);
                        *wire.dmabufs.entry((format, modifier, w, h)).or_default() += 1;
                    }
                }
                (false, "zwp_linux_buffer_params_v1", "failed") => {
                    wire.errors.push(line.to_owned());
                }
                (true, "wl_shm_pool", "create_buffer") => wire.shm_buffers += 1,
                (true, "wl_surface", "commit") => wire.commits += 1,
                (true, "wl_surface", "frame") => {
                    wire.frames_asked += 1;
                    if let Some(id) = args.strip_prefix("new id ") {
                        frames.insert(id.to_owned());
                    }
                }
                (false, "wl_buffer", "release") => wire.releases += 1,
                (false, "wl_callback", "done") => {
                    if frames.remove(object) {
                        wire.frame_dones += 1;
                    }
                }
                (false, "wl_display", "error") => wire.errors.push(line.to_owned()),
                _ => {}
            }
        }
        wire
    }
}

/// A protocol line of `WAYLAND_DEBUG`: whether it is a request (`->`),
/// the object (`iface#id`), the message's name and its arguments.
fn message_of(line: &str) -> Option<(bool, &str, &str, &str)> {
    let line = line.trim_start();
    if !line.starts_with('[') {
        return None;
    }
    let mut rest = &line[line.find(']')? + 1..];
    rest = rest.trim_start();
    // A queue's name, in libwayland 1.23 and later.
    if rest.starts_with('{') {
        rest = rest[rest.find('}')? + 1..].trim_start();
    }
    let request = rest.starts_with("->");
    if request {
        rest = rest[2..].trim_start();
    }
    let open = rest.find('(')?;
    let close = rest.rfind(')')?;
    let head = &rest[..open];
    let dot = head.rfind('.')?;
    head.contains('#').then(|| {
        (
            request,
            &head[..dot],
            &head[dot + 1..],
            &rest[open + 1..close],
        )
    })
}

/// The name and version in a `global` event or a `bind` request.
fn global_of(args: &str) -> Option<(String, u32)> {
    let a = split_args(args);
    let name = a.get(1)?.trim_matches('"').to_owned();
    let version = a.get(2)?.parse().ok()?;
    Some((name, version))
}

fn split_args(args: &str) -> Vec<&str> {
    args.split(", ").map(str::trim).collect()
}

/// A DRM format as its four letters.
fn fourcc(format: u32) -> String {
    format
        .to_le_bytes()
        .iter()
        .map(|&b| if b.is_ascii_graphic() { b as char } else { '?' })
        .collect()
}

/// Print one app's summary.
#[allow(clippy::too_many_arguments, clippy::cast_precision_loss)]
fn report(
    name: &str,
    command: &str,
    socket: &str,
    log: &Path,
    ran: Duration,
    run: &Run,
    counts: Counts,
    held: &[(u64, u64)],
    wire: &Wire,
    output_scale: f64,
) {
    let (hz, how) = clock_ticks();
    let mut out = String::new();
    let mut line = |k: &str, v: String| out.push_str(&format!("| {k:<41} | {v}\n"));
    line("app", format!("{name}: {command}"));
    line("socket", socket.to_owned());
    line("configured output scale", format!("{output_scale:.2}"));
    line("ran", format!("{:.2} s", ran.as_secs_f64()));
    line(
        "exited by itself",
        run.exited.map_or("no (killed)".to_owned(), |t| {
            format!("after {:.2} s", t.as_secs_f64())
        }),
    );
    line(
        "window opened",
        match run.opened {
            Some(t) => format!("yes, after {:.2} s", t.as_secs_f64()),
            None => "no".to_owned(),
        },
    );
    for (id, (title, app_id, r)) in &run.seen {
        line(
            &format!("live window {id}"),
            format!(
                "{title:?} ({app_id}) {}x{} at {},{} (frame included)",
                r.width, r.height, r.x, r.y
            ),
        );
    }
    for (id, (w, h)) in &run.sizes {
        line(
            &format!("picture size, window {id}"),
            format!("{w}x{h} logical"),
        );
    }
    line("shm pictures reaching Live", counts.pictures.to_string());
    line(
        "GPU buffers reaching Live",
        format!(
            "{} commits, {} with a plane (distinct buffers)",
            counts.gpu_buffers, counts.gpu_planes
        ),
    );
    line(
        "GPU buffers shown as they are",
        format!("{} distinct", run.shown.len()),
    );
    line("GPU buffers refused (import)", counts.refused.to_string());
    line(
        "surface frames composed",
        format!(
            "{} composed, {} failed",
            counts.gpu_compositions, counts.composition_failures
        ),
    );
    line(
        "surface content driving composition",
        format!(
            "{} changed frames, {} changed parts",
            counts.changed_surface_frames, counts.changed_surface_parts
        ),
    );
    line(
        "composition CPU time",
        format!(
            "{} ns GPU submission, {} ns GPU execution ({})",
            counts.gpu_composition_cpu_ns,
            counts.gpu_composition_gpu_ns,
            if counts.gpu_timing_supported {
                "timestamp queries"
            } else {
                "unavailable"
            }
        ),
    );
    line(
        "composition transfer bytes",
        format!(
            "{} SHM upload, {} GPU snapshot",
            counts.shm_upload_bytes, counts.gpu_snapshot_bytes
        ),
    );
    line(
        "retained texture storage",
        format!(
            "{} bytes now, {} byte peak",
            counts.resident_texture_bytes, counts.peak_resident_texture_bytes
        ),
    );
    line(
        "closed windows still showing a GPU buffer",
        if held.is_empty() {
            "none".to_owned()
        } else {
            held.iter()
                .map(|(w, b)| format!("window {w}: buffer {b}"))
                .collect::<Vec<_>>()
                .join(", ")
        },
    );
    line(
        "frames drawn by the host",
        format!(
            "{} ({} from a GPU buffer as it is, {} from a texture: shm upload or GPU copy)",
            run.frames, run.direct, run.textured
        ),
    );
    line(
        "GPU buffers given back by Live",
        format!(
            "{} ({} before the app quit or was stopped)",
            counts.released, run.released_while_running
        ),
    );
    line(
        "app CPU time (app and children)",
        format!(
            "{} ticks = {:.2} s over {:.2} s ({:.0}%), {hz} ticks/s ({how})",
            run.cpu,
            run.cpu as f64 / hz as f64,
            ran.as_secs_f64(),
            100.0 * run.cpu as f64 / hz as f64 / ran.as_secs_f64()
        ),
    );
    let interesting = [
        "zwp_linux_dmabuf_v1",
        "wp_linux_drm_syncobj_manager_v1",
        "wl_shm",
        "wp_fractional_scale_manager_v1",
    ];
    for g in interesting {
        let bound = wire.bound.get(g).map(|v| format!("bound v{v}"));
        let offered = wire.offered.get(g).map(|v| format!("offered v{v}"));
        line(
            g,
            match (bound, offered) {
                (Some(b), _) => b,
                (None, Some(o)) => format!("{o}, not bound"),
                (None, None) => "not offered".to_owned(),
            },
        );
    }
    line(
        "all globals bound",
        wire.bound
            .iter()
            .map(|(n, v)| format!("{n} v{v}"))
            .collect::<Vec<_>>()
            .join(", "),
    );
    if wire.dmabufs.is_empty() {
        line("DMA-BUFs made (create_params)", "none".to_owned());
    }
    for ((format, modifier, w, h), n) in &wire.dmabufs {
        line(
            "DMA-BUFs made (create_params)",
            format!(
                "{n} x {} (0x{format:08x}) modifier 0x{modifier:016x}, {w}x{h}",
                fourcc(*format)
            ),
        );
    }
    line("shm buffers made", wire.shm_buffers.to_string());
    line("Wayland surface commits (app)", wire.commits.to_string());
    line(
        "frame callbacks (app)",
        format!("{} asked, {} done", wire.frames_asked, wire.frame_dones),
    );
    line("buffer releases received (app)", wire.releases.to_string());
    line(
        "protocol errors",
        if wire.errors.is_empty() {
            "none".to_owned()
        } else {
            format!("{}", wire.errors.len())
        },
    );
    for e in wire.errors.iter().take(8) {
        line("  error", e.clone());
    }
    for o in &wire.other {
        line("  app said", o.clone());
    }
    line("log", log.display().to_string());
    println!("\n=== {name} ===\n{out}");
}
