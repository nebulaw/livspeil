// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later
#![cfg(target_os = "linux")]

//! Nested Live with real Wayland clients, headless: the Floor's server on
//! its thread, real clients over socket pairs, and Live's desktop and
//! views in a test host (no window, no GPU). Case ids are those of
//! `docs/test-plan.md`, section N.

use std::time::{Duration, Instant};
use std::{
    fs::{File, OpenOptions},
    os::unix::net::UnixStream,
};

use livspeil_desk::{Command, Desktop, Launch, Rect, Surface, SurfaceId};
use livspeil_floor::{
    DmabufLayout,
    testclient::{ClientConfig, Heard, TestClient},
};
use livspeil_gpu_interop::dev_minor;
use livspeil_live::nested::Nested;
use livspeil_live::nested::server::{ServerOptions, ToFloor, WindowId};
use livspeil_live::{Blank, Live, Mounted, TITLE_BAR, mount};
use livspeil_ui_core::{
    App, InputEvent, Key, KeyEvent, Modifiers, MouseButton, NamedKey, PointerEvent, PointerKind,
    TestHost,
};
use livspeil_ui_host_winit::{SurfaceSource, wgpu};
use livspeil_ui_layout::Size as ViewSize;
use livspeil_ui_paint::{FontSystem as PaintFonts, PaintBridge};
use livspeil_ui_text::FontSystem;
use livspeil_ui_widgets::Env;
use smithay_client_toolkit::reexports::csd_frame::WindowState as XdgState;
use wayland_client::{Connection, EventQueue};

const W: f32 = 1200.0;
const H: f32 = 800.0;
/// Windows start below the strip at the top.
const TOP: f32 = 28.0;

struct App1 {
    client: TestClient,
    queue: EventQueue<TestClient>,
    broken: bool,
}

struct Fx {
    h: TestHost,
    m: Mounted,
    nested: Nested,
    clients: Vec<App1>,
    _bridge: PaintBridge,
}

fn fx() -> Fx {
    fx_with_xwayland(true)
}

fn fx_without_xwayland() -> Fx {
    fx_with_xwayland(false)
}

fn fx_with_xwayland(xwayland: bool) -> Fx {
    fx_with_xwayland_and_scale(xwayland, 1.0)
}

fn fx_with_xwayland_and_scale(xwayland: bool, scale: f64) -> Fx {
    fx_built(xwayland, scale, false)
}

/// A nested session that also advertises `wp_presentation`.
fn fx_presentation() -> Fx {
    fx_built(false, 1.0, true)
}

fn fx_built(xwayland: bool, scale: f64, presentation: bool) -> Fx {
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
        listen: false,
        xwayland,
        presentation,
        layer_shell: false,
        text_input: false,
        ..ServerOptions::default()
    };
    let nested = Nested::start(&h.app, m.live, options, || {}).expect("server");
    Fx {
        h,
        m,
        nested,
        clients: Vec::new(),
        _bridge: bridge,
    }
}

impl Fx {
    /// Connect another client titled `title`; returns its index.
    fn connect(&mut self, title: &str) -> usize {
        self.connect_with(ClientConfig {
            title: title.to_owned(),
            ..ClientConfig::default()
        })
    }

    fn connect_with(&mut self, cfg: ClientConfig) -> usize {
        let (ours, theirs) = UnixStream::pair().expect("socket pair");
        self.nested.sender().send(ToFloor::AddClient(ours));
        let conn = Connection::from_socket(theirs).expect("connection");
        let (client, queue) = TestClient::new(&conn, cfg).expect("client");
        self.clients.push(App1 {
            client,
            queue,
            broken: false,
        });
        self.clients.len() - 1
    }

    /// Let everyone talk once: the clients and the server, then Live.
    fn step(&mut self) {
        for c in &mut self.clients {
            if !c.broken && c.queue.roundtrip(&mut c.client).is_err() {
                c.broken = true;
            }
        }
        std::thread::sleep(Duration::from_millis(1));
        self.nested.pump(&mut self.h.app);
        self.h.run_until_idle(2000);
    }

    fn until(&mut self, what: &str, mut done: impl FnMut(&Fx) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !done(self) {
            assert!(Instant::now() < deadline, "never: {what}");
            self.step();
        }
    }

    fn desktop(&self) -> &Desktop {
        self.m.live.read(&self.h.app).desktop()
    }

    fn window(&self, title: &str) -> Option<&Surface> {
        self.desktop().stack().find(|s| s.title() == title)
    }

    fn id(&self, title: &str) -> SurfaceId {
        self.window(title).map(Surface::id).expect("window")
    }

    fn client(&self, i: usize) -> &TestClient {
        &self.clients[i].client
    }

    fn command(&mut self, command: Command) {
        let _ = self.m.live.update(&mut self.h.app, |l, cx| {
            cx.notify();
            l.command(command)
        });
        self.step();
    }

    /// A key with its evdev code, as the winit host sends it.
    fn key(&mut self, key: Key, modifiers: Modifiers, code: u32) {
        for pressed in [true, false] {
            self.h.app.dispatch(InputEvent::Key(KeyEvent {
                key,
                modifiers,
                pressed,
                repeat: false,
                scancode: Some(code),
            }));
        }
        self.step();
    }

    /// One key event, pressed or released, with its evdev code.
    fn key_event(&mut self, key: Key, modifiers: Modifiers, code: u32, pressed: bool) {
        self.h.app.dispatch(InputEvent::Key(KeyEvent {
            key,
            modifiers,
            pressed,
            repeat: false,
            scancode: Some(code),
        }));
        self.step();
    }

    /// What the host's picture source does for each frame: every frame
    /// waiting is shown and given back (or the window is repainted), and
    /// the window's client may draw again.
    fn host_frame(&mut self) {
        let store = self.nested.store();
        for id in 1..=8 {
            let window = WindowId(id);
            if store.borrow().has(window) {
                store.borrow_mut().show_pending(window);
            }
        }
        self.step();
    }

    /// Open one client titled `title` and wait for its Live window.
    fn open(&mut self, title: &str) -> usize {
        let i = self.connect(title);
        let t = title.to_owned();
        self.until("the window opens", move |fx| fx.window(&t).is_some());
        i
    }
}

#[test]
fn n20_a_toplevel_becomes_a_live_window_at_its_size() {
    let mut fx = fx();
    fx.open("one");
    let s = fx.window("one").expect("window");
    assert_eq!(s.app_id(), "org.livspeil.floor-test-client");
    // The client's size, with Live's title bar above it.
    assert_eq!(s.rect().width, 480.0);
    assert_eq!(s.rect().height, 300.0 + TITLE_BAR);
    assert_eq!(fx.desktop().focus(), Some(s.id()));
    // Its picture waits for the host.
    let store = fx.nested.store();
    assert!(store.borrow().has(WindowId(1)));
}

#[test]
fn n21_a_new_title_retitles_the_window() {
    let mut fx = fx();
    let i = fx.open("one");
    fx.clients[i].client.set_title("renamed");
    fx.until("retitled", |fx| fx.window("renamed").is_some());
    assert!(fx.window("one").is_none());
}

#[test]
fn n22_the_desk_rect_becomes_a_configure_of_the_content() {
    let mut fx = fx();
    let i = fx.open("one");
    // Opened: told its content size, and that it has the focus.
    fx.until("configured", |fx| {
        fx.client(i).asked == (Some(480), Some(300))
    });
    let state = fx.client(i).state.expect("state");
    assert!(state.contains(XdgState::ACTIVATED));
    assert!(!state.contains(XdgState::MAXIMIZED));
    // Filled: the whole area, without the title bar.
    let id = fx.id("one");
    fx.command(Command::Fill(id));
    let (w, h) = (W as u32, (H - TOP - TITLE_BAR) as u32);
    fx.until("filled", |fx| fx.client(i).asked == (Some(w), Some(h)));
    assert!(
        fx.client(i)
            .state
            .expect("state")
            .contains(XdgState::MAXIMIZED)
    );
    // Restored, then tiled.
    fx.command(Command::Restore(id));
    fx.until("restored", |fx| {
        fx.client(i).asked == (Some(480), Some(300))
    });
    fx.command(Command::SetLayout(livspeil_desk::Layout::Dwindle));
    fx.until("tiled", |fx| {
        fx.client(i)
            .state
            .is_some_and(|s| s.contains(XdgState::TILED))
    });
    let rect = fx.window("one").expect("window").rect();
    let asked = fx.client(i).asked;
    assert_eq!(
        asked,
        (
            Some(rect.width.round() as u32),
            Some((rect.height - TITLE_BAR).round() as u32)
        )
    );
}

#[test]
fn n23_close_from_live_reaches_the_client() {
    let mut fx = fx();
    let i = fx.open("one");
    let id = fx.id("one");
    fx.command(Command::Close(id));
    fx.until("asked to close", |fx| fx.client(i).closed);
    // The client did not agree (the fixture does not destroy its
    // window): it stays.
    assert!(fx.window("one").is_some());
}

#[test]
fn n24_a_disconnect_closes_its_windows() {
    let mut fx = fx();
    fx.open("one");
    fx.open("two");
    let gone = fx.clients.remove(0);
    drop(gone);
    fx.until("closed", |fx| fx.window("one").is_none());
    assert!(fx.window("two").is_some());
    assert_eq!(fx.desktop().focus(), Some(fx.id("two")));
}

#[test]
fn n25_a_client_with_a_bad_buffer_is_cut_off_and_live_goes_on() {
    let mut fx = fx();
    let i = fx.open("bad");
    fx.open("good");
    let f = tempfile_of(4000);
    let qh = fx.clients[i].queue.handle();
    let buffer = fx.clients[i].client.raw_buffer(&qh, &f, 4000, 10, 10, 39);
    fx.clients[i].client.attach(&buffer, 10, 10);
    fx.until("cut off", |fx| fx.window("bad").is_none());
    assert!(fx.clients[i].broken);
    assert!(fx.window("good").is_some());
    // Live goes on: another client and a sample client still open.
    fx.open("later");
    let launched = fx.m.live.update(&mut fx.h.app, |l, _| {
        l.launch(Launch::User, Box::new(Blank::new("sample")))
    });
    assert!(launched.is_ok());
    fx.step();
    assert!(fx.window("sample").is_some());
}

#[test]
fn n26_keyboard_focus_follows_desk_focus() {
    let mut fx = fx();
    let a = fx.open("a");
    let b = fx.open("b");
    fx.until("b has the keyboard", |fx| {
        fx.client(b).keyboard_focus && !fx.client(a).keyboard_focus
    });
    let id = fx.id("a");
    fx.command(Command::Focus(id));
    fx.until("a has the keyboard", |fx| {
        fx.client(a).keyboard_focus && !fx.client(b).keyboard_focus
    });
    assert!(
        fx.client(a)
            .state
            .expect("state")
            .contains(XdgState::ACTIVATED)
    );
    assert!(
        !fx.client(b)
            .state
            .expect("state")
            .contains(XdgState::ACTIVATED)
    );
}

#[test]
fn n27_keys_go_to_the_focused_window_except_lives_own() {
    let mut fx = fx();
    let i = fx.open("one");
    fx.until("keyboard", |fx| fx.client(i).keyboard_focus);
    // A plain key: the client gets it (evdev 30 is A).
    fx.key(Key::Char('a'), Modifiers::NONE, 30);
    fx.until("typed", |fx| fx.client(i).keys == [(30, true), (30, false)]);
    // Alt with a key Live does not bind: the client gets it, with Alt.
    let alt = Modifiers {
        alt: true,
        ..Modifiers::NONE
    };
    fx.key(Key::Char('b'), alt, 48);
    fx.until("alt-b typed", |fx| fx.client(i).keys.contains(&(48, true)));
    assert_ne!(fx.client(i).mods_depressed, 0);
    // Alt+F is Live's (fill): the window fills, the client sees no F.
    fx.key(Key::Char('f'), alt, 33);
    let id = fx.id("one");
    fx.until("filled", |fx| {
        fx.desktop().surface(id).is_some_and(Surface::is_filled)
    });
    // Alt+Q is Live's too: the client is asked to close, sees no Q.
    fx.key(Key::Char('q'), alt, 16);
    fx.until("asked to close", |fx| fx.client(i).closed);
    fx.step();
    let keys: Vec<u32> = fx.client(i).keys.iter().map(|&(k, _)| k).collect();
    assert!(!keys.contains(&33) && !keys.contains(&16), "{keys:?}");
}

#[test]
fn n30_keys_held_when_live_loses_focus_are_let_go() {
    let mut fx = fx();
    let i = fx.open("one");
    fx.until("keyboard", |fx| fx.client(i).keyboard_focus);
    let ctrl = Modifiers {
        ctrl: true,
        ..Modifiers::NONE
    };
    // Ctrl (evdev 29, a key with no name) then B, both held.
    fx.key_event(Key::Unnamed, Modifiers::NONE, 29, true);
    fx.key_event(Key::Char('b'), ctrl, 48, true);
    fx.until("both held", |fx| {
        fx.client(i).keys == [(29, true), (48, true)]
    });
    assert_ne!(fx.client(i).key_mods[1], 0, "B came with Ctrl");
    // Live's window lost the focus: the host lets go of them, newest
    // first, with no modifiers.
    fx.key_event(Key::Char('b'), Modifiers::NONE, 48, false);
    fx.key_event(Key::Unnamed, Modifiers::NONE, 29, false);
    fx.until("both let go", |fx| {
        fx.client(i).keys[2..] == [(48, false), (29, false)]
    });
    assert_eq!(fx.client(i).mods_depressed, 0, "nothing is held");
}

/// Alt held, the desktop's modifier in a window.
const ALT: Modifiers = Modifiers {
    alt: true,
    ..Modifiers::NONE
};

/// An app has the keyboard while the desktop has it, or a menu that gives it
/// back, and not while the launcher does. A key let go there is up when it
/// comes back (or the app repeats it for ever), and one still held is held.
#[test]
fn n252_the_app_has_the_keyboard_unless_the_launcher_does() {
    let mut fx = fx();
    let i = fx.open("one");
    fx.until("keyboard", |fx| fx.client(i).keyboard_focus);
    let title = fx.h.app.find("menubar:Window").expect("the menubar");
    let title = fx.h.app.visual_bounds(title).expect("laid out").center();
    fx.key_event(Key::Char('j'), Modifiers::NONE, 36, true);
    fx.until("held", |fx| fx.client(i).keys == [(36, true)]);
    let configures = fx.client(i).configures;
    // Let go in the menu, where another is pressed. The menu has the keyboard
    // for a moment only: the app hears nothing of that, nor of its keys.
    let enters = fx.client(i).keyboard_enters;
    fx.h.click(title.x, title.y);
    fx.key_event(Key::Char('j'), Modifiers::NONE, 36, false);
    fx.until("let go", |fx| fx.client(i).keys.len() == 2);
    fx.key_event(Key::Char('k'), Modifiers::NONE, 37, true);
    assert!(fx.client(i).keyboard_focus, "with the menu open");
    fx.key(Key::Named(NamedKey::Escape), Modifiers::NONE, 1);
    fx.key_event(Key::Char('k'), Modifiers::NONE, 37, false);
    // Held through it, and let go after.
    fx.key_event(Key::Char('j'), Modifiers::NONE, 36, true);
    fx.h.click(title.x, title.y);
    fx.step();
    fx.key(Key::Named(NamedKey::Escape), Modifiers::NONE, 1);
    fx.key_event(Key::Char('j'), Modifiers::NONE, 36, false);
    fx.until("let go again", |fx| fx.client(i).keys.len() == 4);
    let j = [(36, true), (36, false)];
    assert_eq!(fx.client(i).keys, [j, j].concat());
    assert_eq!(fx.client(i).keyboard_enters, enters);
    // The launcher, with a key held through it.
    fx.key_event(Key::Char('j'), Modifiers::NONE, 36, true);
    fx.key(Key::Named(NamedKey::Space), ALT, 57);
    fx.until("away", |fx| !fx.client(i).keyboard_focus);
    fx.key(Key::Named(NamedKey::Escape), Modifiers::NONE, 1);
    fx.until("back", |fx| fx.client(i).keyboard_focus);
    assert_eq!(fx.client(i).keys_at_enter, [36]);
    fx.key_event(Key::Char('j'), Modifiers::NONE, 36, false);
    fx.until("up", |fx| fx.client(i).keys.last() == Some(&(36, false)));
    // And the modifier of its key (evdev 56 is Alt).
    fx.key_event(Key::Unnamed, ALT, 56, true);
    fx.key_event(Key::Named(NamedKey::Space), ALT, 57, true);
    fx.until("the launcher has it", |fx| !fx.client(i).keyboard_focus);
    fx.key_event(Key::Named(NamedKey::Space), ALT, 57, false);
    fx.key_event(Key::Unnamed, Modifiers::NONE, 56, false);
    fx.key(Key::Named(NamedKey::Escape), Modifiers::NONE, 1);
    fx.until("back from it", |fx| fx.client(i).keyboard_focus);
    assert!(fx.client(i).keys_at_enter.is_empty());
    assert_eq!(fx.client(i).mods_depressed, 0);
    // All the while its window was the one in use, and drawn once.
    assert_eq!(fx.client(i).configures, configures);
}

/// The last app closes on a key press (Ctrl+D in a terminal): the key and the
/// button let go after that are not down for the next one.
#[test]
fn n255_nothing_is_held_for_the_next_app_after_the_last_one_left() {
    let mut fx = fx();
    let i = fx.open("one");
    fx.until("keyboard", |fx| fx.client(i).keyboard_focus);
    fx.key_event(Key::Unnamed, ALT, 56, true);
    fx.key_event(Key::Char('d'), ALT, 32, true);
    fx.until("pressed", |fx| fx.client(i).keys.len() == 2);
    drop(fx.clients.remove(i));
    fx.until("closed", |fx| fx.window("one").is_none());
    fx.key_event(Key::Char('d'), ALT, 32, false);
    fx.key_event(Key::Unnamed, Modifiers::NONE, 56, false);
    let i = fx.open("two");
    fx.until("keyboard again", |fx| fx.client(i).keyboard_focus);
    assert!(fx.client(i).keys_at_enter.is_empty());
    assert_eq!(fx.client(i).mods_depressed, 0);
}

#[test]
fn n31_a_click_with_ctrl_held_comes_with_ctrl() {
    let mut fx = fx();
    let i = fx.open("one");
    fx.until("keyboard", |fx| fx.client(i).keyboard_focus);
    let content = fx.h.app.find("wayland").expect("content element");
    let b = fx.h.app.visual_bounds(content).expect("laid out");
    let at = livspeil_ui_layout::Point::new(b.x + 40.0, b.y + 30.0);
    // Ctrl went down while Live's window was not focused: no key told the
    // client, only the host's modifiers know.
    let ctrl = Modifiers {
        ctrl: true,
        ..Modifiers::NONE
    };
    let click = |fx: &mut Fx, modifiers| {
        for kind in [
            PointerKind::Move,
            PointerKind::Down(MouseButton::Left),
            PointerKind::Up(MouseButton::Left),
        ] {
            fx.h.app.dispatch(InputEvent::Pointer(PointerEvent {
                kind,
                position: at,
                modifiers,
                time: Duration::ZERO,
            }));
        }
        fx.step();
    };
    click(&mut fx, ctrl);
    fx.until("clicked", |fx| fx.client(i).buttons.len() == 2);
    // A plain click after Ctrl was let go.
    click(&mut fx, Modifiers::NONE);
    fx.until("clicked again", |fx| fx.client(i).buttons.len() == 4);
    let held: Vec<bool> = fx.client(i).button_mods.iter().map(|&m| m != 0).collect();
    assert_eq!(held, [true, true, false, false]);
}

/// N232 (A99): a press in a window without the keyboard: its app has the
/// keyboard before it hears the press, also when the press closes another app's
/// menu, whose grab held the keyboard.
#[test]
fn n232_the_window_pressed_has_the_keyboard_before_the_press() {
    let mut fx = fx();
    let a = fx.open("a");
    let b = fx.open("b");
    for menu in [false, true] {
        let id = fx.id("a");
        fx.command(Command::Focus(id));
        fx.until("a has the keyboard", |fx| {
            fx.client(a).keyboard_focus && !fx.client(b).keyboard_focus
        });
        if menu {
            let at = part(&fx, "a", &["content", "wayland"]);
            fx.h.pointer_move(at.x + 40.0, at.y + 30.0);
            fx.h.pointer_down(at.x + 40.0, at.y + 30.0);
            fx.until("a's press", |fx| !fx.client(a).buttons.is_empty());
            let qh = fx.clients[a].queue.handle();
            let serial = fx.client(a).pointer_serial;
            fx.h.pointer_up(at.x + 40.0, at.y + 30.0);
            fx.clients[a]
                .client
                .create_grabbing_popup(&qh, (80, 40), (30, 20), serial)
                .expect("xdg popup");
            fx.until("a's menu", |fx| fx.client(a).popup_configured);
        }
        fx.clients[b].client.heard.clear();
        let at = part(&fx, "b", &["content", "wayland"]);
        let (x, y) = (at.x + at.width - 20.0, at.y + at.height - 20.0);
        fx.h.click(x, y);
        let pressed = |h: &Heard| matches!(h, Heard::Button { pressed: true, .. });
        fx.until("b's press and keyboard", |fx| {
            fx.client(b).heard.iter().any(pressed) && fx.client(b).keyboard_focus
        });
        let heard = &fx.client(b).heard;
        let keyboard = heard
            .iter()
            .position(|h| matches!(h, Heard::KeyboardEnter { .. }));
        assert!(
            keyboard.is_some() && keyboard < heard.iter().position(pressed),
            "menu open: {menu}: {heard:?}"
        );
        assert!(!menu || fx.client(a).popup_done, "a's menu closed");
    }
}

/// The bounds of window `title`'s part at `path` (keys below the window).
fn part(fx: &Fx, title: &str, path: &[&str]) -> livspeil_ui_layout::Rect {
    let id = path.iter().fold(
        fx.h.app.find(&format!("window:{title}")).expect("window"),
        |id, key| id.child(key),
    );
    fx.h.app.visual_bounds(id).expect("laid out")
}

#[test]
fn n32_a_window_resized_by_hand_is_told_each_size_then_the_last() {
    let mut fx = fx();
    let i = fx.open("one");
    fx.until("drawn", |fx| fx.client(i).frames_drawn > 0);
    let (w, h) = (480, 300);
    let told = fx.client(i).history.len();
    let edge = part(&fx, "one", &["right"]).center();
    fx.h.pointer_down(edge.x, edge.y);
    fx.step();
    for k in 1..=4 {
        fx.h.pointer_move(edge.x + 20.0 * k as f32, edge.y);
        fx.step();
        let want = (Some(w + 20 * k), Some(h), true);
        fx.until("told the size the pointer gives", |fx| {
            fx.client(i).history.last() == Some(&want)
        });
    }
    // Nothing is placed until it is let go.
    assert_eq!(fx.window("one").expect("window").rect().width, w as f32);
    fx.h.pointer_up(edge.x + 80.0, edge.y);
    fx.step();
    let last = (Some(w + 80), Some(h), false);
    fx.until("told the last size, not resizing", |fx| {
        fx.client(i).history.last() == Some(&last)
    });
    assert_eq!(
        fx.window("one").expect("window").rect().width,
        (w + 80) as f32
    );
    // From the first size the drag gave, each says resizing but the last.
    let during: Vec<_> = fx.client(i).history[told..]
        .iter()
        .copied()
        .skip_while(|c| !c.2)
        .collect();
    let widths: Vec<_> = during.iter().map(|c| (c.0, c.2)).collect();
    assert_eq!(
        widths,
        [
            (Some(w + 20), true),
            (Some(w + 40), true),
            (Some(w + 60), true),
            (Some(w + 80), true),
            (Some(w + 80), false)
        ],
        "{during:?}"
    );
}

#[test]
fn n33_a_picture_is_shown_at_its_own_size_never_stretched() {
    let mut fx = fx();
    let i = fx.open("one");
    fx.until("drawn", |fx| fx.client(i).frames_drawn > 0);
    let picture = |fx: &Fx| {
        let r = part(fx, "one", &["content", "wayland", "picture"]);
        (r.width, r.height)
    };
    let content = |fx: &Fx| part(fx, "one", &["content", "wayland"]).width;
    fx.until("shown", |fx| picture(fx) == (480.0, 300.0));
    let edge = part(&fx, "one", &["right"]).center();
    fx.h.pointer_down(edge.x, edge.y);
    fx.h.step();
    fx.h.pointer_move(edge.x + 100.0, edge.y);
    // Live only: the content grew, the app has not drawn yet.
    fx.h.step();
    assert_eq!(content(&fx), 580.0);
    assert_eq!(
        picture(&fx),
        (480.0, 300.0),
        "the old picture, not stretched"
    );
    // The host draws frames (what its picture source does: each picture
    // waiting is taken and given back): the app draws again, at the new
    // size, and its picture is laid out at it.
    let store = fx.nested.store();
    let window = WindowId(1);
    let deadline = Instant::now() + Duration::from_secs(5);
    while picture(&fx) != (580.0, 300.0) {
        assert!(Instant::now() < deadline, "never: the new picture");
        store.borrow_mut().show_pending(window);
        fx.step();
    }
    fx.h.pointer_up(edge.x + 100.0, edge.y);
    fx.step();
}

#[test]
fn n34_apps_draw_at_lives_scale_and_show_at_their_logical_size() {
    let mut fx = fx();
    let i = fx.open("one");
    fx.until("drawn", |fx| fx.client(i).frames_drawn > 0);
    // Live's window is on a 2x display: its apps are told so.
    fx.h.app.set_scale_factor(2.0);
    fx.step();
    fx.until("told the scale", |fx| {
        fx.client(i).scale_told == 2 && fx.client(i).fraction_told == Some(240)
    });
    // The app draws twice as many pixels; the window stays as large.
    let store = fx.nested.store();
    let window = WindowId(1);
    let qh = fx.clients[i].queue.handle();
    fx.clients[i].client.draw_scaled(&qh, (960, 600), 2, None);
    let deadline = Instant::now() + Duration::from_secs(5);
    while store.borrow().waiting(window) != Some((960, 600)) {
        assert!(Instant::now() < deadline, "never: the 2x picture");
        fx.host_frame();
    }
    assert_eq!(store.borrow().size(window), Some((480, 300)));
    let r = part(&fx, "one", &["content", "wayland", "picture"]);
    assert_eq!((r.width, r.height), (480.0, 300.0));
}

#[test]
fn n34b_surface_tree_resize_updates_the_logical_picture_size() {
    tree_resize((640, 400), 2, None, (320, 200));
    tree_resize((1000, 625), 1, Some((800, 500)), (800, 500));
}

fn tree_resize(pixels: (u32, u32), scale: i32, viewport: Option<(i32, i32)>, logical: (u32, u32)) {
    let mut fx = fx();
    let i = fx.open("one");
    for _ in 0..5 {
        fx.host_frame();
    }
    let qh = fx.clients[i].queue.handle();
    let child = fx.clients[i]
        .client
        .create_subsurface(&qh, (24, 18))
        .expect("subcompositor");
    fx.clients[i]
        .client
        .draw_subsurface(&child, &qh, (32, 20), 220);
    // The new root and child are delivered together. Physical buffer size
    // must not become layout size, nor may layout retain the first frame's
    // 480x300 logical size after a surface-tree resize.
    fx.clients[i]
        .client
        .draw_scaled(&qh, pixels, scale, viewport);
    let store = fx.nested.store();
    let deadline = Instant::now() + Duration::from_secs(5);
    while store.borrow().size(WindowId(1)) != Some(logical) {
        assert!(
            Instant::now() < deadline,
            "surface-tree logical size stayed stale"
        );
        fx.host_frame();
    }
    let r = part(&fx, "one", &["content", "wayland", "picture"]);
    assert_eq!((r.width, r.height), (logical.0 as f32, logical.1 as f32));
}

#[test]
fn n35_a_gpu_buffer_replaced_before_any_frame_drew_it_goes_back_at_once() {
    use std::os::fd::AsFd;
    const ARGB: u32 = 0x3432_5241;
    let mut fx = fx();
    // What Live's picture source tells the Floor once its GPU is known.
    fx.nested.sender().send(ToFloor::Dmabuf {
        render_node: (226 << 8) | 128,
        layouts: vec![DmabufLayout {
            format: ARGB,
            modifier: 0,
            plane_count: 1,
            max_width: 8192,
            max_height: 8192,
        }],
        memory: None,
    });
    let i = fx.open("one");
    // The fixture redraws once with shared memory after Live configures
    // it: let it, so that only GPU buffers follow.
    for _ in 0..5 {
        fx.host_frame();
    }
    let store = fx.nested.store();
    let window = WindowId(1);
    let (a, b) = (tempfile_of(480 * 300 * 4), tempfile_of(480 * 300 * 4));
    let qh = fx.clients[i].queue.handle();
    let first = fx.clients[i]
        .client
        .attach_dmabuf(&qh, a.as_fd(), 480, 300, 480 * 4, ARGB, 0)
        .expect("dmabuf");
    fx.until("the first waits", |fx| {
        fx.nested.store().borrow().gpu_waiting(window).is_some()
    });
    let first_id = store.borrow().gpu_waiting(window);
    let second = fx.clients[i]
        .client
        .attach_dmabuf(&qh, b.as_fd(), 480, 300, 480 * 4, ARGB, 0)
        .expect("dmabuf");
    fx.until("the second waits", |fx| {
        let waiting = fx.nested.store().borrow().gpu_waiting(window);
        waiting.is_some() && waiting != first_id
    });
    let (first, second) = (
        wayland_client::Proxy::id(&first),
        wayland_client::Proxy::id(&second),
    );
    fx.until("the first is back", |fx| {
        fx.client(i).released.contains(&first)
    });
    assert!(!fx.client(i).released.contains(&second), "the second waits");
    assert_eq!(store.borrow().size(window), Some((480, 300)));
    // Counted: two GPU buffers, each with its plane, the first given back,
    // after the shared-memory pictures of before.
    let counts = store.borrow().counts();
    assert_eq!((counts.gpu_buffers, counts.gpu_planes), (2, 2));
    assert_eq!((counts.released, counts.refused), (1, 0));
    assert!(counts.pictures > 0);
}

/// A Vulkan adapter and device that import DMA-BUFs, with their instance,
/// or `None` (the GPU test is skipped).
fn gpu() -> Option<(
    wgpu::Instance,
    wgpu::Adapter,
    wgpu::Device,
    wgpu::Queue,
    u64,
)> {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: wgpu::Backends::VULKAN,
        ..wgpu::InstanceDescriptor::new_without_display_handle()
    });
    let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::HighPerformance,
        force_fallback_adapter: false,
        compatible_surface: None,
        apply_limit_buckets: false,
    }))
    .ok()?;
    let feature = wgpu::Features::VULKAN_EXTERNAL_MEMORY_DMA_BUF;
    if !adapter.features().contains(feature) {
        eprintln!(
            "SKIPPING: {} cannot import DMA-BUFs",
            adapter.get_info().name
        );
        return None;
    }
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        required_features: feature,
        ..wgpu::DeviceDescriptor::default()
    }))
    .ok()?;
    let render_node = livspeil_gpu_interop::dmabuf_support(&adapter, &device)?.render_node;
    Some((instance, adapter, device, queue, render_node))
}

/// Open the render node reported by Vulkan. Render-node minors are assigned
/// dynamically; `renderD128` is only the common first-node case.
fn render_node(dev: u64) -> Option<File> {
    let minor = dev_minor(dev);
    OpenOptions::new()
        .read(true)
        .write(true)
        .open(format!("/dev/dri/renderD{minor}"))
        .ok()
}

/// A window grows a GPU subsurface while the seat is on another console
/// (as a browser window opened from another session does). After the seat
/// comes back, a commit of the root alone keeps that part: Live must hold
/// it, so the window is drawn whole without the client drawing it again.
#[test]
fn n94_a_part_first_shown_during_a_pause_is_drawn_after_resume() {
    use std::os::fd::AsFd;
    const ARGB: u32 = 0x3432_5241;
    let Some((instance, adapter, device, queue, render_node_dev)) = gpu() else {
        return;
    };
    let Some(node) = render_node(render_node_dev) else {
        eprintln!("SKIPPING: no render node");
        return;
    };
    let Ok(gbm) = gbm::Device::new(node) else {
        eprintln!("SKIPPING: no GBM");
        return;
    };
    let mut fx = fx();
    let mut rig = Rig::new(&fx, (&instance, &adapter, &device, &queue), (480, 300));
    let i = fx.open("one");
    for _ in 0..5 {
        rig.frame(&mut fx);
    }
    // The seat goes to another console.
    rig.pause();
    fx.nested.set_paused(true);
    let qh = fx.clients[i].queue.handle();
    let child = fx.clients[i]
        .client
        .create_subsurface(&qh, (24, 18))
        .expect("wl_subcompositor");
    let bo = gbm
        .create_buffer_object::<()>(
            64,
            48,
            gbm::Format::Argb8888,
            gbm::BufferObjectFlags::LINEAR,
        )
        .expect("gbm buffer");
    let fd = bo.fd().expect("fd");
    let _buffer = fx.clients[i]
        .client
        .attach_dmabuf_to(
            &qh,
            &child,
            fd.as_fd(),
            64,
            48,
            bo.stride(),
            ARGB,
            u64::from(bo.modifier()),
        )
        .expect("child dmabuf");
    for _ in 0..20 {
        fx.step();
    }
    // Back: the root alone is drawn again; the child keeps its content.
    fx.nested.set_paused(false);
    rig.resume();
    fx.clients[i].client.draw_now(&qh);
    for _ in 0..20 {
        fx.step();
    }
    let store = fx.nested.store();
    let failures = store.borrow().counts().composition_failures;
    for _ in 0..5 {
        rig.frame(&mut fx);
    }
    let counts = store.borrow().counts();
    assert_eq!(
        counts.composition_failures, failures,
        "a part the window kept was missing"
    );
    assert!(rig.frame(&mut fx).is_some(), "the window has a picture");
}

/// A client destroys a GPU buffer it committed before Live's next host
/// frame (as a swapchain made again on resize does): Wayland lets it, and
/// the content stays the compositor's to show. Live still imports and
/// shows the frame waiting; it never finds the buffer's planes gone.
#[test]
fn n93_a_buffer_destroyed_after_its_commit_is_still_shown() {
    use std::os::fd::AsFd;
    const XRGB: u32 = 0x3432_5258;
    let Some((instance, adapter, device, queue, render_node_dev)) = gpu() else {
        return;
    };
    let Some(node) = render_node(render_node_dev) else {
        eprintln!("SKIPPING: no render node");
        return;
    };
    let Ok(gbm) = gbm::Device::new(node) else {
        eprintln!("SKIPPING: no GBM");
        return;
    };
    let mut fx = fx();
    let mut rig = Rig::new(&fx, (&instance, &adapter, &device, &queue), (480, 300));
    let i = fx.open("one");
    let window = WindowId(1);
    for _ in 0..5 {
        rig.frame(&mut fx);
    }
    let bo = gbm
        .create_buffer_object::<()>(
            480,
            300,
            gbm::Format::Xrgb8888,
            gbm::BufferObjectFlags::LINEAR,
        )
        .expect("gbm buffer");
    let fd = bo.fd().expect("fd");
    let qh = fx.clients[i].queue.handle();
    let buffer = fx.clients[i]
        .client
        .attach_dmabuf_with_frame(
            &qh,
            fd.as_fd(),
            480,
            300,
            bo.stride(),
            XRGB,
            u64::from(bo.modifier()),
        )
        .expect("dmabuf");
    let store = fx.nested.store();
    let deadline = Instant::now() + Duration::from_secs(5);
    while store.borrow().gpu_waiting(window).is_none() {
        assert!(Instant::now() < deadline, "never queued");
        fx.step();
    }
    // Destroyed before Live drew it: the Floor tells Live it is forgotten.
    buffer.destroy();
    for _ in 0..10 {
        fx.step();
    }
    let failures = store.borrow().counts().composition_failures;
    let refused = store.borrow().counts().refused;
    assert!(rig.frame(&mut fx).is_some(), "the window has a picture");
    assert!(
        store.borrow().shows_gpu(window).is_some(),
        "the window shows the destroyed buffer's content, not an older picture"
    );
    for _ in 0..3 {
        assert!(rig.frame(&mut fx).is_some(), "and keeps it");
    }
    let counts = store.borrow().counts();
    assert_eq!(counts.composition_failures, failures);
    assert_eq!(counts.refused, refused);
    assert_eq!(
        counts.withheld,
        livspeil_live::nested::WithheldCounts::default(),
        "a host frame got no picture"
    );
}

#[test]
fn n36_on_the_gpu_a_dmabuf_is_shown_without_a_copy_and_given_back_when_replaced() {
    use std::os::fd::AsFd;
    const XRGB: u32 = 0x3432_5258;
    let Some((instance, adapter, device, queue, render_node_dev)) = gpu() else {
        return;
    };
    let Some(node) = render_node(render_node_dev) else {
        eprintln!("SKIPPING: no render node");
        return;
    };
    let Ok(gbm) = gbm::Device::new(node) else {
        eprintln!("SKIPPING: no GBM");
        return;
    };
    let mut fx = fx();
    // The host made its device: the picture source tells the Floor what
    // it imports (before any client starts).
    let mut rig = Rig::new(&fx, (&instance, &adapter, &device, &queue), (480, 300));
    let i = fx.open("one");
    let window = WindowId(1);
    // A frame of the host: the picture source takes what waits.
    for _ in 0..5 {
        rig.frame(&mut fx);
    }
    let buffer = || {
        gbm.create_buffer_object::<()>(
            480,
            300,
            gbm::Format::Xrgb8888,
            gbm::BufferObjectFlags::LINEAR,
        )
        .expect("gbm buffer")
    };
    let store = fx.nested.store();
    let commit = |fx: &mut Fx, bo: &gbm::BufferObject<()>| {
        let fd = bo.fd().expect("fd");
        let qh = fx.clients[i].queue.handle();
        fx.clients[i]
            .client
            .attach_dmabuf_with_frame(
                &qh,
                fd.as_fd(),
                480,
                300,
                bo.stride(),
                XRGB,
                u64::from(bo.modifier()),
            )
            .expect("dmabuf")
    };
    let (a, b, c) = (buffer(), buffer(), buffer());
    let first = commit(&mut fx, &a);
    let deadline = Instant::now() + Duration::from_secs(5);
    while store.borrow().gpu_waiting(window).is_none() {
        assert!(Instant::now() < deadline, "never queued");
        fx.step();
    }
    assert!(
        rig.scanout(livspeil_ui_core::SurfaceId(1), (480, 300))
            .is_some(),
        "expected direct scanout"
    );
    let direct_id = store
        .borrow()
        .shows_gpu(window)
        .expect("direct scanout source");
    // The flip shown: the host's refresh answers the callback.
    rig.refresh();
    fx.step();
    assert!(
        fx.client(i).frames_done > 0,
        "the refresh of a direct scanout did not answer the frame callback"
    );
    rig.off_screen(direct_id, false);
    device
        .poll(wgpu::PollType::wait_indefinitely())
        .expect("poll release");
    fx.step();

    let first_id = store.borrow().shows_gpu(window);
    assert!(
        rig.frame(&mut fx).is_some(),
        "drawn from the imported texture"
    );
    // Another buffer: shown as it is; the first goes back once the GPU
    // is done with it.
    let second = commit(&mut fx, &b);
    let first = wayland_client::Proxy::id(&first);
    let deadline = Instant::now() + Duration::from_secs(5);
    while !fx.client(i).released.contains(&first) {
        assert!(Instant::now() < deadline, "the first never back");
        rig.frame(&mut fx);
    }
    assert_ne!(
        store.borrow().shows_gpu(window),
        first_id,
        "the second shown"
    );
    assert!(store.borrow().shows_gpu(window).is_some());
    assert!(
        !fx.client(i)
            .released
            .contains(&wayland_client::Proxy::id(&second)),
        "the second is not back while shown"
    );

    // A window geometry that cuts the buffer: its part is drawn from it, so it
    // is held while it shows like a whole one, and the second goes back (A97).
    fx.clients[i].client.set_geometry(10, 10, 460, 280);
    let third = commit(&mut fx, &c);
    let (second, third) = (
        wayland_client::Proxy::id(&second),
        wayland_client::Proxy::id(&third),
    );
    // A cropped buffer is not eligible for direct scanout. The admission
    // check must happen before the pending GPU commit is consumed, so the
    // normal compositor path still owns the source and can draw its crop.
    let deadline = Instant::now() + Duration::from_secs(5);
    while store.borrow().gpu_waiting(window).is_none() {
        assert!(Instant::now() < deadline, "the cropped buffer never waited");
        rig.frame(&mut fx);
    }
    assert!(
        rig.scanout(livspeil_ui_core::SurfaceId(1), (480, 300))
            .is_none(),
        "a cropped buffer must not enter direct scanout"
    );
    assert!(
        store.borrow().gpu_waiting(window).is_some(),
        "a rejected scanout must preserve the pending GPU source"
    );
    let deadline = Instant::now() + Duration::from_secs(5);
    while !fx.client(i).released.contains(&second) {
        assert!(Instant::now() < deadline, "the second never back");
        let part = rig.frame(&mut fx).expect("the part is drawn").part;
        let part = part.map(|p| (p.x, p.y, p.width, p.height));
        assert!(part.is_none_or(|part| part == (10, 10, 460, 280)));
    }
    let part = rig.frame(&mut fx).expect("the part is drawn").part;
    let part = part.expect("cut").x;
    assert_eq!(part, 10);
    assert!(store.borrow().shows_gpu(window).is_some(), "not a copy");
    assert_eq!(store.borrow().size(window), Some((460, 280)));
    assert!(!fx.client(i).released.contains(&third), "held while shown");
    // The next one gives it back, cut as it was.
    commit(&mut fx, &a);
    let deadline = Instant::now() + Duration::from_secs(5);
    while !fx.client(i).released.contains(&third) {
        assert!(Instant::now() < deadline, "the cut buffer never back");
        rig.frame(&mut fx);
    }
}

#[test]
fn n38_a_gpu_root_kept_with_a_gpu_child_is_snapshotted_before_release() {
    use std::os::fd::AsFd;
    const ARGB: u32 = 0x3432_5241;
    const ROOT: (u32, u32) = (480, 300);
    const CHILD: (u32, u32) = (120, 80);
    let Some((instance, adapter, device, queue, render_node_dev)) = gpu() else {
        return;
    };
    let Some(node) = render_node(render_node_dev) else {
        eprintln!("SKIPPING: no render node");
        return;
    };
    let Ok(gbm) = gbm::Device::new(node) else {
        eprintln!("SKIPPING: no GBM");
        return;
    };
    let mut fx = fx_without_xwayland();
    let mut rig = Rig::new(
        &fx,
        (&instance, &adapter, &device, &queue),
        (ROOT.0, ROOT.1),
    );
    let i = fx.open("root-with-child");
    let window = WindowId(1);
    for _ in 0..5 {
        rig.frame(&mut fx);
    }
    let buffer = |size: (u32, u32)| {
        gbm.create_buffer_object::<()>(
            size.0,
            size.1,
            gbm::Format::Argb8888,
            gbm::BufferObjectFlags::LINEAR,
        )
        .expect("gbm buffer")
    };
    let mut root = buffer(ROOT);
    let mut child = buffer(CHILD);
    fill_dmabuf(&mut root, ROOT, [0, 0, 255, 255]);
    // Premultiplied half-alpha green over the opaque red root. This catches
    // treating an ARGB8888 alpha byte as opaque or blending straight-alpha
    // color values through the GPU layer contract.
    fill_dmabuf(&mut child, CHILD, [0, 128, 0, 128]);
    let root_fd = root.fd().expect("root fd");
    let qh = fx.clients[i].queue.handle();
    let root_buffer = fx.clients[i]
        .client
        .attach_dmabuf(
            &qh,
            root_fd.as_fd(),
            ROOT.0 as i32,
            ROOT.1 as i32,
            root.stride(),
            ARGB,
            u64::from(root.modifier()),
        )
        .expect("root dmabuf");
    let deadline = Instant::now() + Duration::from_secs(5);
    while fx.nested.store().borrow().shows_gpu(window).is_none() {
        assert!(Instant::now() < deadline, "root was never shown");
        rig.frame(&mut fx);
    }
    let child_surface = fx.clients[i]
        .client
        .create_subsurface(&qh, (24, 18))
        .expect("subsurface");
    let child_fd = child.fd().expect("child fd");
    let child_buffer = fx.clients[i]
        .client
        .attach_dmabuf_to(
            &qh,
            &child_surface,
            child_fd.as_fd(),
            CHILD.0 as i32,
            CHILD.1 as i32,
            child.stride(),
            ARGB,
            u64::from(child.modifier()),
        )
        .expect("child dmabuf");
    assert!(
        rig.scanout(livspeil_ui_core::SurfaceId(1), ROOT).is_none(),
        "an active multi-part tree must never enter direct scanout"
    );
    let before = fx.nested.store().borrow().counts().gpu_snapshot_bytes;
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut composed = None;
    while fx.nested.store().borrow().counts().gpu_compositions == 0
        || fx.nested.store().borrow().counts().gpu_snapshot_bytes == before
    {
        assert!(
            Instant::now() < deadline,
            "root and child were not composed"
        );
        composed = rig.frame(&mut fx);
    }
    let output = composed.expect("composed surface texture");
    assert_eq!(
        read_surface_pixel(&device, &queue, &output, ROOT, 8, 8),
        [0, 0, 255, 255]
    );
    assert_eq!(
        read_surface_pixel(
            &device,
            &queue,
            &output,
            ROOT,
            24 + CHILD.0 / 2,
            18 + CHILD.1 / 2
        ),
        [0, 128, 127, 255]
    );
    assert_eq!(
        fx.nested.store().borrow().shows_gpu(window),
        None,
        "tree composition retires the standalone scanout source"
    );
    let snapshots = fx.nested.store().borrow().counts().gpu_snapshot_bytes - before;
    assert_eq!(
        snapshots,
        u64::from(ROOT.0 * ROOT.1 + CHILD.0 * CHILD.1) * 4
    );
    let root_buffer_id = wayland_client::Proxy::id(&root_buffer);
    let child_id = wayland_client::Proxy::id(&child_buffer);
    let deadline = Instant::now() + Duration::from_secs(5);
    while !(fx.client(i).released.contains(&root_buffer_id)
        && fx.client(i).released.contains(&child_id))
    {
        assert!(
            Instant::now() < deadline,
            "GPU tree buffers were not released"
        );
        rig.frame(&mut fx);
    }
}

#[test]
fn n39_fractional_scale_keeps_gpu_tree_pixels_in_logical_coordinates() {
    use std::os::fd::AsFd;
    const ARGB: u32 = 0x3432_5241;
    const ROOT_PIXELS: (u32, u32) = (720, 450);
    const ROOT_LOGICAL: (u32, u32) = (480, 300);
    const CHILD: (u32, u32) = (120, 80);
    const CHILD_OFFSET: (u32, u32) = (24, 18);
    let Some((instance, adapter, device, queue, render_node_dev)) = gpu() else {
        return;
    };
    let Some(node) = render_node(render_node_dev) else {
        eprintln!("SKIPPING: no render node");
        return;
    };
    let Ok(gbm) = gbm::Device::new(node) else {
        eprintln!("SKIPPING: no GBM");
        return;
    };
    let mut fx = fx_with_xwayland_and_scale(false, 1.5);
    let mut rig = Rig::new(
        &fx,
        (&instance, &adapter, &device, &queue),
        (ROOT_LOGICAL.0, ROOT_LOGICAL.1),
    );
    let i = fx.open("fractional-tree");
    let window = WindowId(1);
    for _ in 0..5 {
        rig.frame(&mut fx);
    }
    assert_eq!(fx.client(i).fraction_told, Some(180));
    assert_eq!(fx.client(i).scale_told, 2);

    let buffer = |size: (u32, u32)| {
        gbm.create_buffer_object::<()>(
            size.0,
            size.1,
            gbm::Format::Argb8888,
            gbm::BufferObjectFlags::LINEAR,
        )
        .expect("gbm buffer")
    };
    let mut root = buffer(ROOT_PIXELS);
    let mut child = buffer(CHILD);
    fill_dmabuf(&mut root, ROOT_PIXELS, [0, 0, 255, 255]);
    fill_dmabuf(&mut child, CHILD, [0, 128, 0, 255]);

    let qh = fx.clients[i].queue.handle();
    let root_fd = root.fd().expect("root fd");
    let root_buffer = fx.clients[i]
        .client
        .attach_dmabuf_scaled(
            &qh,
            root_fd.as_fd(),
            ROOT_PIXELS.0 as i32,
            ROOT_PIXELS.1 as i32,
            root.stride(),
            ARGB,
            u64::from(root.modifier()),
            (ROOT_LOGICAL.0 as i32, ROOT_LOGICAL.1 as i32),
        )
        .expect("root dmabuf");
    let deadline = Instant::now() + Duration::from_secs(5);
    while fx.nested.store().borrow().shows_gpu(window).is_none() {
        assert!(Instant::now() < deadline, "fractional root was not shown");
        rig.frame(&mut fx);
    }
    assert_eq!(fx.nested.store().borrow().size(window), Some(ROOT_LOGICAL));

    let child_surface = fx.clients[i]
        .client
        .create_subsurface(&qh, (CHILD_OFFSET.0 as i32, CHILD_OFFSET.1 as i32))
        .expect("subcompositor");
    let child_fd = child.fd().expect("child fd");
    let child_buffer = fx.clients[i]
        .client
        .attach_dmabuf_to(
            &qh,
            &child_surface,
            child_fd.as_fd(),
            CHILD.0 as i32,
            CHILD.1 as i32,
            child.stride(),
            ARGB,
            u64::from(child.modifier()),
        )
        .expect("child dmabuf");

    // Deliver the child commit before taking the next host picture.  The
    // root was only used above to establish its logical size; otherwise the
    // first picture here could still be the root-only generation.
    fx.step();
    let compositions_before_child = fx.nested.store().borrow().counts().gpu_compositions;
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut composed = None;
    while fx.nested.store().borrow().counts().gpu_compositions <= compositions_before_child {
        assert!(
            Instant::now() < deadline,
            "fractional GPU tree was not composed"
        );
        composed = rig.frame(&mut fx);
    }
    let output = composed.expect("composed surface texture");
    assert_eq!(
        fx.nested.store().borrow().shows_gpu(WindowId(1)),
        None,
        "fractional tree composition must retire standalone scanout state"
    );
    assert_eq!(
        read_surface_pixel(&device, &queue, &output, ROOT_LOGICAL, 8, 8),
        [0, 0, 255, 255]
    );
    assert_eq!(
        read_surface_pixel(
            &device,
            &queue,
            &output,
            ROOT_LOGICAL,
            CHILD_OFFSET.0 + CHILD.0 / 2,
            CHILD_OFFSET.1 + CHILD.1 / 2,
        ),
        [0, 128, 0, 255]
    );

    let root_buffer_id = wayland_client::Proxy::id(&root_buffer);
    let child_buffer_id = wayland_client::Proxy::id(&child_buffer);
    let deadline = Instant::now() + Duration::from_secs(5);
    while !(fx.client(i).released.contains(&root_buffer_id)
        && fx.client(i).released.contains(&child_buffer_id))
    {
        assert!(
            Instant::now() < deadline,
            "fractional GPU tree buffers were not released"
        );
        rig.frame(&mut fx);
    }
}

/// With a GPU, a tree of shared-memory parts is composed on the GPU from
/// retained per-part textures, never blended on the CPU; a child-only
/// update keeps the root's pixels.
#[test]
fn n89_with_a_gpu_a_shared_memory_tree_is_composed_on_the_gpu() {
    const ROOT: (u32, u32) = (480, 300);
    const CHILD: (u32, u32) = (32, 20);
    const CHILD_OFFSET: (u32, u32) = (24, 18);
    let Some((instance, adapter, device, queue, _)) = gpu() else {
        return;
    };
    let mut fx = fx();
    let mut rig = Rig::new(
        &fx,
        (&instance, &adapter, &device, &queue),
        (ROOT.0, ROOT.1),
    );
    let i = fx.open("shm-tree");
    for _ in 0..5 {
        rig.frame(&mut fx);
    }
    let qh = fx.clients[i].queue.handle();
    let child = fx.clients[i]
        .client
        .create_subsurface(&qh, (CHILD_OFFSET.0 as i32, CHILD_OFFSET.1 as i32))
        .expect("subcompositor");
    let compose = |fx: &mut Fx, rig: &mut Rig<'_>| {
        let before = fx.nested.store().borrow().counts().gpu_compositions;
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut composed = None;
        while fx.nested.store().borrow().counts().gpu_compositions <= before {
            assert!(Instant::now() < deadline, "the tree was not composed");
            composed = rig.frame(fx).or(composed);
        }
        composed.expect("composed surface texture")
    };
    let centre = (CHILD_OFFSET.0 + CHILD.0 / 2, CHILD_OFFSET.1 + CHILD.1 / 2);

    fx.clients[i]
        .client
        .draw_subsurface(&child, &qh, CHILD, 220);
    let output = compose(&mut fx, &mut rig);
    let root_pixel = read_surface_pixel(&device, &queue, &output, ROOT, 8, 8);
    assert_eq!(
        read_surface_pixel(&device, &queue, &output, ROOT, centre.0, centre.1),
        [220, 220, 220, 255]
    );

    fx.clients[i]
        .client
        .draw_subsurface(&child, &qh, CHILD, 140);
    let output = compose(&mut fx, &mut rig);
    assert_eq!(
        read_surface_pixel(&device, &queue, &output, ROOT, centre.0, centre.1),
        [140, 140, 140, 255]
    );
    assert_eq!(
        read_surface_pixel(&device, &queue, &output, ROOT, 8, 8),
        root_pixel,
        "the retained root changed with a child-only update"
    );
}

/// A window whose child surface goes and comes back (a popup or tooltip
/// closing on focus loss, then opening again) keeps its picture: Live
/// shows the root alone from what it retained, and the regrown tree
/// keeping that root composes too. No frame fails, none shows nothing.
#[test]
fn n91_a_tree_that_shrinks_and_grows_again_keeps_its_picture() {
    const ROOT: (u32, u32) = (480, 300);
    const CHILD: (u32, u32) = (32, 20);
    const CHILD_OFFSET: (u32, u32) = (24, 18);
    let Some((instance, adapter, device, queue, _)) = gpu() else {
        return;
    };
    let mut fx = fx();
    let mut rig = Rig::new(
        &fx,
        (&instance, &adapter, &device, &queue),
        (ROOT.0, ROOT.1),
    );
    let i = fx.open("shrinking-tree");
    let mut first = None;
    for _ in 0..5 {
        first = rig.frame(&mut fx).or(first);
    }
    let first = first.expect("the window's first picture");
    let centre = (CHILD_OFFSET.0 + CHILD.0 / 2, CHILD_OFFSET.1 + CHILD.1 / 2);
    // The window's texture is reused: read the root before a child draws.
    let root_centre = read_surface_pixel(&device, &queue, &first, ROOT, centre.0, centre.1);
    let qh = fx.clients[i].queue.handle();
    let child = fx.clients[i]
        .client
        .create_subsurface(&qh, (CHILD_OFFSET.0 as i32, CHILD_OFFSET.1 as i32))
        .expect("subcompositor");
    // Composes once more and returns that picture; every host frame on the
    // way must have a picture to show.
    let compose = |fx: &mut Fx, rig: &mut Rig<'_>, step: &str| {
        let before = fx.nested.store().borrow().counts().gpu_compositions;
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            assert!(Instant::now() < deadline, "{step}: nothing was composed");
            let shown = rig.frame(fx);
            assert!(shown.is_some(), "{step}: the window showed nothing");
            if fx.nested.store().borrow().counts().gpu_compositions > before {
                return shown.expect("checked above");
            }
        }
    };
    let pixel = |output: &livspeil_ui_host_winit::SurfaceTexture, at: (u32, u32)| {
        read_surface_pixel(&device, &queue, output, ROOT, at.0, at.1)
    };

    fx.clients[i]
        .client
        .draw_subsurface(&child, &qh, CHILD, 220);
    let tree = compose(&mut fx, &mut rig, "tree");
    let root_corner = pixel(&tree, (8, 8));
    assert_eq!(pixel(&tree, centre), [220, 220, 220, 255]);

    fx.clients[i].client.unmap_subsurface(&child);
    // One surface shown whole is its own texture: nothing is composed.
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let shown = rig.frame(&mut fx).expect("root alone: nothing shown");
        if pixel(&shown, centre) == root_centre {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the child that left the window is still drawn"
        );
    }

    fx.clients[i]
        .client
        .draw_subsurface(&child, &qh, CHILD, 140);
    let regrown = compose(&mut fx, &mut rig, "regrown tree");
    assert_eq!(pixel(&regrown, centre), [140, 140, 140, 255]);
    assert_eq!(pixel(&regrown, (8, 8)), root_corner);
    for _ in 0..5 {
        assert!(rig.frame(&mut fx).is_some());
    }
    assert_eq!(
        fx.nested.store().borrow().counts().composition_failures,
        0,
        "a frame kept a part Live had dropped"
    );
    assert_eq!(
        fx.nested.store().borrow().counts().withheld,
        livspeil_live::nested::WithheldCounts::default(),
        "a host frame got no picture"
    );
}

/// A window with a child surface (as Firefox draws) resized by hand, step
/// by step, on this machine's GPU: every host frame on the way has a
/// picture. A frame without one is the placeholder flashing on screen.
#[test]
fn n92_a_tree_resized_by_hand_never_shows_the_placeholder() {
    let Some((instance, adapter, device, queue, _)) = gpu() else {
        return;
    };
    let mut fx = fx();
    let mut rig = Rig::new(&fx, (&instance, &adapter, &device, &queue), (480, 300));
    let i = fx.open("one");
    fx.clients[i].client.redraw_on_configure(true);
    let picture = |fx: &Fx| part(fx, "one", &["content", "wayland", "picture"]).width;
    let deadline = Instant::now() + Duration::from_secs(5);
    while picture(&fx) != 480.0 {
        assert!(Instant::now() < deadline, "never shown");
        rig.frame(&mut fx);
    }
    let qh = fx.clients[i].queue.handle();
    let child = fx.clients[i]
        .client
        .create_subsurface(&qh, (24, 18))
        .expect("subcompositor");
    fx.clients[i]
        .client
        .draw_subsurface(&child, &qh, (32, 20), 220);
    let before = fx.nested.store().borrow().counts().gpu_compositions;
    let deadline = Instant::now() + Duration::from_secs(5);
    while fx.nested.store().borrow().counts().gpu_compositions == before {
        assert!(Instant::now() < deadline, "the tree was not composed");
        rig.frame(&mut fx);
    }
    let edge = part(&fx, "one", &["right"]).center();
    fx.h.pointer_down(edge.x, edge.y);
    fx.h.step();
    for step in 1..=6u8 {
        let width = 480.0 + 40.0 * f32::from(step);
        fx.h.pointer_move(edge.x + width - 480.0, edge.y);
        fx.h.step();
        let deadline = Instant::now() + Duration::from_secs(5);
        while picture(&fx) != width {
            assert!(
                Instant::now() < deadline,
                "step {step}: never drawn at {width}"
            );
            assert!(
                Instant::now() < deadline,
                "step {step}: never drawn at {width}"
            );
            assert!(
                rig.frame(&mut fx).is_some(),
                "step {step}: a host frame had no picture ({:?})",
                fx.nested.store().borrow().counts().withheld
            );
        }
    }
    fx.h.pointer_up(edge.x + 240.0, edge.y);
    for _ in 0..5 {
        assert!(rig.frame(&mut fx).is_some());
    }
    let counts = fx.nested.store().borrow().counts();
    assert_eq!(counts.composition_failures, 0);
    assert_eq!(
        counts.withheld,
        livspeil_live::nested::WithheldCounts::default()
    );
}

/// A shared-memory window that commits only frame callbacks (no buffer)
/// keeps its picture on every host frame: the root-only control frame
/// changes nothing Live drew, so the placeholder must never show.
#[test]
fn n90_callback_only_commits_never_blank_a_shared_memory_window() {
    let Some((instance, adapter, device, queue, _)) = gpu() else {
        return;
    };
    let mut fx = fx();
    let mut rig = Rig::new(&fx, (&instance, &adapter, &device, &queue), (480, 300));
    let i = fx.open("callbacks");
    let deadline = Instant::now() + Duration::from_secs(5);
    while rig.frame_only(&mut fx.h.app).is_none() {
        assert!(Instant::now() < deadline, "the window was never shown");
        fx.step();
    }
    let qh = fx.clients[i].queue.handle();
    for round in 0..10 {
        fx.clients[i].client.request_frame(&qh);
        for _ in 0..3 {
            fx.step();
            assert!(
                rig.frame_only(&mut fx.h.app).is_some(),
                "callback-only commit {round} blanked the window"
            );
        }
    }
}

fn fill_dmabuf(bo: &mut gbm::BufferObject<()>, size: (u32, u32), bgra: [u8; 4]) {
    bo.map_mut(0, 0, size.0, size.1, |map| {
        let stride = map.stride() as usize;
        let bytes = map.buffer_mut();
        for y in 0..size.1 as usize {
            for x in 0..size.0 as usize {
                let at = y * stride + x * 4;
                bytes[at..at + 4].copy_from_slice(&bgra);
            }
        }
    })
    .expect("map GPU source");
}

/// A window's surface drawn as the session host draws it, on the GPU: the
/// picture source attached to the device, the surface asked for at the
/// window's size, and one step of the app per frame. It is the picture
/// source too (it dereferences to it).
struct Rig<'g> {
    queue: &'g wgpu::Queue,
    /// The window's popups as the last frame drew them: where, and what.
    popups: Vec<(
        livspeil_desk::Rect,
        u64,
        Option<livspeil_ui_host_winit::SurfaceTexture>,
    )>,
    device: &'g wgpu::Device,
    pictures: livspeil_live::nested::Pictures,
    request: livspeil_ui_host_winit::SurfaceRequest,
}

impl<'g> Rig<'g> {
    fn new(
        fx: &Fx,
        (instance, adapter, device, queue): (
            &wgpu::Instance,
            &wgpu::Adapter,
            &'g wgpu::Device,
            &'g wgpu::Queue,
        ),
        (width, height): (u32, u32),
    ) -> Self {
        let mut pictures = fx.nested.pictures();
        pictures.attach(&livspeil_ui_host_winit::SurfaceGpu {
            instance,
            adapter,
            device,
            queue,
        });
        Rig {
            queue,
            popups: Vec::new(),
            device,
            pictures,
            request: livspeil_ui_host_winit::SurfaceRequest {
                id: 1,
                width,
                height,
            },
        }
    }

    /// One frame: the window's picture, the GPU done with it, the refresh
    /// that showed it, a step.
    fn frame(&mut self, fx: &mut Fx) -> Option<livspeil_ui_host_winit::SurfaceTexture> {
        use livspeil_ui_host_winit::SurfaceSource as _;
        // The pictures' upkeep, as the hosts run it before each frame.
        self.pictures.maintain();
        let shown = self.frame_only(&mut fx.h.app);
        let popups = fx.m.live.read(&fx.h.app).popups().to_vec();
        self.popups = popups
            .into_iter()
            .map(|popup| {
                let request = livspeil_ui_host_winit::SurfaceRequest {
                    id: popup.key,
                    width: popup.rect.width as u32,
                    height: popup.rect.height as u32,
                };
                let drawn = self.pictures.picture(&mut fx.h.app, request);
                (popup.rect, popup.key, drawn)
            })
            .collect();
        self.device
            .poll(wgpu::PollType::wait_indefinitely())
            .expect("poll");
        self.refresh();
        fx.step();
        shown
    }

    /// The refresh a host sends once a frame showing the window is on the
    /// screen (drawn, or the window's buffer scanned out).
    fn refresh(&mut self) {
        use livspeil_ui_host_winit::SurfaceSource as _;
        let run = |id: u64, r: livspeil_ui_layout::Rect| {
            livspeil_ui_core::PaintCmd::Surface(livspeil_ui_core::SurfaceRun {
                element: livspeil_ui_core::ElementId(id),
                rect: r,
                radii: livspeil_ui_layout::Corners::all(0.0),
                surface: livspeil_ui_core::SurfaceId(id),
                placeholder: livspeil_ui_theme::Color::srgb(0.0, 0.0, 0.0, 1.0),
            })
        };
        let (width, height) = (self.request.width as f32, self.request.height as f32);
        let window = livspeil_ui_layout::Rect::new(0.0, 0.0, width, height);
        let mut commands = vec![run(self.request.id, window)];
        commands.extend(self.popups.iter().map(|(r, id, _)| {
            run(
                *id,
                livspeil_ui_layout::Rect::new(r.x, r.y, r.width, r.height),
            )
        }));
        let scene = livspeil_ui_core::Scene { commands };
        self.pictures.presented(&scene);
    }

    /// The pixel at (`x`, `y`) of the window's content, `size`, as the screen
    /// shows it: of its topmost popup there, or of its picture, `shown`.
    fn pixel(
        &self,
        shown: &livspeil_ui_host_winit::SurfaceTexture,
        size: (u32, u32),
        (x, y): (u32, u32),
    ) -> [u8; 4] {
        let (px, py) = (x as f32, y as f32);
        let holds = |r: &livspeil_desk::Rect| {
            px >= r.x && py >= r.y && px < r.x + r.width && py < r.y + r.height
        };
        let over = self.popups.iter().rev().find_map(|(rect, _, drawn)| {
            Some((rect, drawn.as_ref()?)).filter(|(rect, _)| holds(rect))
        });
        let (source, size, x, y) = match over {
            Some((rect, popup)) => (
                popup,
                (rect.width as u32, rect.height as u32),
                x - rect.x as u32,
                y - rect.y as u32,
            ),
            None => (shown, size, x, y),
        };
        read_surface_pixel(self.device, self.queue, source, size, x, y)
    }

    /// The window's picture alone, without waiting or stepping.
    fn frame_only(
        &mut self,
        app: &mut livspeil_ui_core::App,
    ) -> Option<livspeil_ui_host_winit::SurfaceTexture> {
        self.pictures.picture(app, self.request)
    }
}

impl std::ops::Deref for Rig<'_> {
    type Target = livspeil_live::nested::Pictures;
    fn deref(&self) -> &Self::Target {
        &self.pictures
    }
}

impl std::ops::DerefMut for Rig<'_> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.pictures
    }
}

/// The pixel at (`x`, `y`) of `source` drawn at `size`: of the part of its
/// texture that is the surface's, if it is one.
fn read_surface_pixel(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    source: &livspeil_ui_host_winit::SurfaceTexture,
    size: (u32, u32),
    x: u32,
    y: u32,
) -> [u8; 4] {
    let view = &source.view;
    // Drawn whole, at the scale at which the part is `size`.
    let (size, x, y) = source.part.map_or((size, x, y), |part| {
        assert_eq!((part.width, part.height), size, "drawn at its own size");
        let whole = view.texture().size();
        ((whole.width, whole.height), part.x + x, part.y + y)
    });
    let target = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("surface readback target"),
        size: wgpu::Extent3d {
            width: size.0,
            height: size.1,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Bgra8Unorm,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("surface readback layout"),
        entries: &[
            wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 1,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::NonFiltering),
                count: None,
            },
        ],
    });
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("surface readback shader"),
        source: wgpu::ShaderSource::Wgsl(
            r#"
            struct Out {
                @builtin(position) position: vec4<f32>,
                @location(0) uv: vec2<f32>,
            }

            @vertex
            fn vs(@builtin(vertex_index) index: u32) -> Out {
                var positions = array<vec2<f32>, 3>(
                    vec2<f32>(-1.0, -1.0),
                    vec2<f32>(3.0, -1.0),
                    vec2<f32>(-1.0, 3.0),
                );
                var uvs = array<vec2<f32>, 3>(
                    vec2<f32>(0.0, 1.0),
                    vec2<f32>(2.0, 1.0),
                    vec2<f32>(0.0, -1.0),
                );
                var out: Out;
                out.position = vec4<f32>(positions[index], 0.0, 1.0);
                out.uv = uvs[index];
                return out;
            }

            @group(0) @binding(0) var source: texture_2d<f32>;
            @group(0) @binding(1) var sampler_: sampler;

            @fragment
            fn fs(input: Out) -> @location(0) vec4<f32> {
                return textureSampleLevel(source, sampler_, input.uv, 0.0);
            }
            "#
            .into(),
        ),
    });
    let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("surface readback pipeline"),
        layout: Some(
            &device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("surface readback pipeline layout"),
                bind_group_layouts: &[Some(&layout)],
                immediate_size: 0,
            }),
        ),
        vertex: wgpu::VertexState {
            module: &shader,
            entry_point: Some("vs"),
            compilation_options: Default::default(),
            buffers: &[],
        },
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        fragment: Some(wgpu::FragmentState {
            module: &shader,
            entry_point: Some("fs"),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format: wgpu::TextureFormat::Bgra8Unorm,
                blend: None,
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        multiview_mask: None,
        cache: None,
    });
    let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
        label: Some("surface readback sampler"),
        mag_filter: wgpu::FilterMode::Nearest,
        min_filter: wgpu::FilterMode::Nearest,
        mipmap_filter: wgpu::MipmapFilterMode::Nearest,
        ..Default::default()
    });
    let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("surface readback bind group"),
        layout: &layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(view),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::Sampler(&sampler),
            },
        ],
    });
    let target_view = target.create_view(&wgpu::TextureViewDescriptor::default());
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("surface readback"),
    });
    {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("surface readback"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &target_view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(&pipeline);
        pass.set_bind_group(0, &bind_group, &[]);
        pass.draw(0..3, 0..1);
    }
    let row = (size.0 * 4).div_ceil(256) * 256;
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("surface readback buffer"),
        size: u64::from(row * size.1),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    encoder.copy_texture_to_buffer(
        target.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(row),
                rows_per_image: Some(size.1),
            },
        },
        target.size(),
    );
    queue.submit([encoder.finish()]);
    let slice = buffer.slice(..);
    slice.map_async(wgpu::MapMode::Read, |result| result.expect("map readback"));
    device
        .poll(wgpu::PollType::wait_indefinitely())
        .expect("poll readback");
    let bytes = slice.get_mapped_range().expect("mapped readback");
    let at = (y * row + x * 4) as usize;
    [bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]]
}

#[test]
fn n37_on_the_gpu_the_last_window_closed_gives_its_buffer_back() {
    use std::os::fd::AsFd;
    const ARGB: u32 = 0x3432_5241;
    let Some((instance, adapter, device, queue, render_node_dev)) = gpu() else {
        return;
    };
    let Some(node) = render_node(render_node_dev) else {
        eprintln!("SKIPPING: no render node");
        return;
    };
    let Ok(gbm) = gbm::Device::new(node) else {
        eprintln!("SKIPPING: no GBM");
        return;
    };
    let mut fx = fx();
    let mut rig = Rig::new(&fx, (&instance, &adapter, &device, &queue), (480, 300));
    let i = fx.open("one");
    let window = WindowId(1);
    // The host asks for the window while it is laid out: shown, then
    // during its close animation.
    for _ in 0..5 {
        rig.frame(&mut fx);
    }
    let bo = gbm
        .create_buffer_object::<()>(
            480,
            300,
            gbm::Format::Argb8888,
            gbm::BufferObjectFlags::LINEAR,
        )
        .expect("gbm buffer");
    let fd = bo.fd().expect("fd");
    let qh = fx.clients[i].queue.handle();
    let buffer = fx.clients[i]
        .client
        .attach_dmabuf(
            &qh,
            fd.as_fd(),
            480,
            300,
            bo.stride(),
            ARGB,
            u64::from(bo.modifier()),
        )
        .expect("dmabuf");
    let store = fx.nested.store();
    let deadline = Instant::now() + Duration::from_secs(5);
    while store.borrow().shows_gpu(window).is_none() {
        assert!(Instant::now() < deadline, "never shown");
        rig.frame(&mut fx);
    }
    // The only window closes (unmapped): nothing else draws.
    fx.clients[i].client.unmap();
    fx.until("closed", |fx| !fx.nested.store().borrow().has(window));
    let buffer = wayland_client::Proxy::id(&buffer);
    let deadline = Instant::now() + Duration::from_secs(5);
    while !fx.client(i).released.contains(&buffer) {
        assert!(Instant::now() < deadline, "its buffer never back");
        assert!(!rig.frame(&mut fx).is_some(), "nothing to show");
    }
    assert_eq!(store.borrow().shows_gpu(window), None);
}

#[test]
fn n28_the_pointer_reaches_the_content_and_leaves_at_the_title_bar() {
    let mut fx = fx();
    let i = fx.open("one");
    let rect = fx.window("one").expect("window").rect();
    let content = fx.h.app.find("wayland").expect("content element");
    let b = fx.h.app.visual_bounds(content).expect("laid out");
    assert!(
        (b.y - (rect.y + TITLE_BAR)).abs() < 1.0,
        "content under the bar"
    );
    fx.h.click(b.x + 40.0, b.y + 30.0);
    fx.until("clicked", |fx| {
        fx.client(i).buttons == [(0x110, true), (0x110, false)]
    });
    let (x, y) = fx.client(i).pointer_at;
    assert!((x - 40.0).abs() < 1.0 && (y - 30.0).abs() < 1.0, "{x}, {y}");
    // Onto the title bar: the client loses the pointer.
    fx.h.pointer_move(rect.x + 60.0, rect.y + 18.0);
    fx.until("left", |fx| !fx.client(i).pointer_focus);
}

#[test]
fn n29_a_shown_picture_answers_the_frame_callback() {
    let mut fx = fx();
    let i = fx.open("one");
    fx.until("drawn", |fx| fx.client(i).frames_drawn > 0);
    let store = fx.nested.store();
    assert_eq!(store.borrow().waiting(WindowId(1)), Some((480, 300)));
    assert_eq!(fx.client(i).frames_done, 0);
    // What the host's picture source does when a frame shows the window.
    assert!(
        store.borrow_mut().show_pending(WindowId(1)),
        "a picture waits"
    );
    fx.until("frame done", |fx| fx.client(i).frames_done > 0);
}

/// A file of `len` bytes, already unlinked.
fn tempfile_of(len: u64) -> std::fs::File {
    static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let path = std::env::temp_dir().join(format!("livspeil-live-test-{}-{n}", std::process::id()));
    let f = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(true)
        .open(&path)
        .expect("temp file");
    let _ = std::fs::remove_file(&path);
    f.set_len(len).expect("size");
    f
}

#[test]
fn n74_an_app_goes_fullscreen_over_the_whole_window_without_a_frame() {
    let mut fx = fx();
    let i = fx.open("one");
    fx.until("configured", |fx| {
        fx.client(i).asked == (Some(480), Some(300))
    });
    let id = fx.id("one");
    let was = fx.window("one").expect("window").rect();
    fx.clients[i].client.set_fullscreen(true);
    fx.until("fullscreen", |fx| {
        fx.client(i)
            .state
            .is_some_and(|s| s.contains(XdgState::FULLSCREEN))
    });
    // The client is told the whole output, the strip included.
    assert_eq!(fx.client(i).asked, (Some(W as u32), Some(H as u32)));
    assert_eq!(
        fx.window("one").expect("window").rect(),
        Rect::new(0.0, 0.0, W, H)
    );
    // Drawn edge to edge with no frame: no title bar, no buttons.
    let el =
        fx.h.app
            .find("fullscreen:one")
            .expect("the fullscreen window");
    let b = fx.h.app.visual_bounds(el).expect("laid out");
    assert!(
        b.x.abs() < 0.5
            && b.y.abs() < 0.5
            && (b.width - W).abs() < 0.5
            && (b.height - H).abs() < 0.5,
        "{b:?}"
    );
    assert!(fx.h.app.find("window:one").is_none());
    assert!(fx.h.app.find("title-bar").is_none());
    let content = fx.h.app.find("wayland").expect("content element");
    let c = fx.h.app.visual_bounds(content).expect("laid out");
    assert!(c.y.abs() < 0.5 && (c.height - H).abs() < 0.5, "{c:?}");
    // The app leaves: back where it was, with its frame.
    fx.clients[i].client.set_fullscreen(false);
    fx.until("restored", |fx| {
        fx.desktop().surface(id).is_some_and(|s| !s.is_fullscreen())
    });
    assert_eq!(fx.window("one").expect("window").rect(), was);
    fx.until("told", |fx| fx.client(i).asked == (Some(480), Some(300)));
    assert!(fx.h.app.find("title-bar").is_some());
}

#[test]
fn n75_mod_shift_f_makes_the_focused_window_fullscreen_and_back() {
    let mut fx = fx();
    let i = fx.open("one");
    fx.until("keyboard", |fx| fx.client(i).keyboard_focus);
    let id = fx.id("one");
    let alt_shift = Modifiers {
        alt: true,
        shift: true,
        ..Modifiers::NONE
    };
    fx.key(Key::Char('f'), alt_shift, 33);
    fx.until("fullscreen", |fx| {
        fx.client(i)
            .state
            .is_some_and(|s| s.contains(XdgState::FULLSCREEN))
    });
    assert!(fx.desktop().surface(id).is_some_and(Surface::is_fullscreen));
    fx.key(Key::Char('f'), alt_shift, 33);
    fx.until("restored", |fx| {
        fx.client(i)
            .state
            .is_some_and(|s| !s.contains(XdgState::FULLSCREEN))
    });
    let keys: Vec<u32> = fx.client(i).keys.iter().map(|&(k, _)| k).collect();
    assert!(!keys.contains(&33), "Live's key: {keys:?}");
}

#[test]
fn n76_a_window_without_the_focus_is_refused_fullscreen_and_still_answered() {
    let mut fx = fx();
    let a = fx.open("one");
    let b = fx.open("two");
    fx.until("two focused", |fx| fx.client(b).keyboard_focus);
    fx.until("one configured", |fx| fx.client(a).configures > 0);
    // Let the configure of losing the focus arrive first.
    for _ in 0..5 {
        fx.step();
    }
    let before = fx.client(a).configures;
    fx.clients[a].client.set_fullscreen(true);
    fx.until("answered", |fx| fx.client(a).configures > before);
    let id = fx.id("one");
    assert!(!fx.desktop().surface(id).is_some_and(Surface::is_fullscreen));
    assert!(
        !fx.client(a)
            .state
            .expect("state")
            .contains(XdgState::FULLSCREEN)
    );
}

#[test]
fn n77_a_locked_pointer_has_lives_host_hold_it_and_carries_raw_motion() {
    use livspeil_ui_core::{GrabEvent, PointerGrab, RawMotion};
    use livspeil_ui_layout::Vec2;
    let mut fx = fx();
    let i = fx.open("one");
    fx.until("keyboard", |fx| fx.client(i).keyboard_focus);
    fx.until("pointer", |fx| fx.client(i).has_pointer());
    let qh = fx.clients[i].queue.handle();
    assert!(fx.clients[i].client.constrain(&qh, false));
    let content = fx.h.app.find("wayland").expect("content element");
    let b = fx.h.app.visual_bounds(content).expect("laid out");
    let enter = |fx: &mut Fx| {
        fx.h.pointer_move(b.x + 40.0, b.y + 30.0);
        fx.step();
    };
    enter(&mut fx);
    fx.until("locked", |fx| fx.client(i).constrained);
    fx.until("held", |fx| fx.h.app.pointer_grab() == PointerGrab::Locked);
    // Raw motion from the host reaches the client as relative motion.
    let motion = |dx: f32, dy: f32| {
        InputEvent::Grab(GrabEvent::Motion(RawMotion {
            delta: Vec2::new(dx, dy),
            time: Duration::ZERO,
        }))
    };
    fx.h.app.dispatch(motion(5.0, -3.0));
    fx.until("moved", |fx| !fx.client(i).relative_moves.is_empty());
    assert_eq!(fx.client(i).relative_moves, [(5.0, -3.0, 5.0, -3.0)]);
    // Live's own keys still work: Alt+F fills, the client sees no F.
    let alt = Modifiers {
        alt: true,
        ..Modifiers::NONE
    };
    fx.key(Key::Char('f'), alt, 33);
    let id = fx.id("one");
    fx.until("filled", |fx| {
        fx.desktop().surface(id).is_some_and(Surface::is_filled)
    });
    assert!(!fx.client(i).keys.iter().any(|&(k, _)| k == 33));
    // Live's window loses the focus: the host lets go, the lock ends.
    fx.h.app.dispatch(InputEvent::Grab(GrabEvent::Ended));
    fx.step();
    assert_eq!(fx.h.app.pointer_grab(), PointerGrab::Free);
    fx.until("unlocked", |fx| !fx.client(i).constrained);
    // Back over it, locked again; then the window loses the desk's focus.
    let b =
        fx.h.app
            .visual_bounds(fx.h.app.find("wayland").expect("content"))
            .expect("laid out");
    fx.h.pointer_move(b.x + 50.0, b.y + 40.0);
    fx.step();
    fx.until("locked again", |fx| {
        fx.client(i).constrained && fx.h.app.pointer_grab() == PointerGrab::Locked
    });
    let other = fx.m.live.update(&mut fx.h.app, |l, _| {
        l.launch(Launch::User, Box::new(Blank::new("blank")))
    });
    assert!(other.is_ok());
    fx.step();
    fx.until("released", |fx| {
        !fx.client(i).constrained && fx.h.app.pointer_grab() == PointerGrab::Free
    });
}

/// The launcher over an app that has locked the pointer (a game) frees it for
/// as long as it is open, also when the mouse goes on moving while it opens and
/// with a button held; the app has it again when the launcher closes.
#[test]
fn n253_the_launcher_frees_a_held_pointer() {
    use livspeil_ui_core::PointerGrab;
    for firing in [false, true] {
        let mut fx = fx();
        let i = fx.open("one");
        fx.until("keyboard", |fx| fx.client(i).keyboard_focus);
        fx.until("pointer", |fx| fx.client(i).has_pointer());
        let qh = fx.clients[i].queue.handle();
        assert!(fx.clients[i].client.constrain(&qh, false));
        let content = part(&fx, "one", &["content", "wayland"]);
        let (x, y) = (content.x + 40.0, content.y + 30.0);
        fx.h.pointer_move(x, y);
        let locked =
            |fx: &Fx| fx.client(i).constrained && fx.h.app.pointer_grab() == PointerGrab::Locked;
        let free =
            |fx: &Fx| !fx.client(i).constrained && fx.h.app.pointer_grab() == PointerGrab::Free;
        fx.until("locked", locked);
        if firing {
            fx.h.pointer_down(x, y);
            fx.until("firing", |fx| fx.client(i).buttons.len() == 1);
        }
        fx.h.app.dispatch(InputEvent::Key(KeyEvent {
            key: Key::Named(NamedKey::Space),
            modifiers: ALT,
            pressed: true,
            repeat: false,
            scancode: Some(57),
        }));
        // Before the launcher was ever drawn.
        fx.h.pointer_move(x + 1.0, y);
        fx.until("free", free);
        assert!(fx.m.shell.shows_launcher(&fx.h.app));
        for step in 0..8_u8 {
            fx.h.pointer_move(x + f32::from(step), y);
            fx.step();
            assert!(free(&fx), "firing: {firing}, step {step}");
        }
        if firing {
            fx.h.pointer_up(x, y);
            fx.until("let go", |fx| fx.client(i).buttons.len() == 2);
            assert!(free(&fx));
        }
        fx.key(Key::Named(NamedKey::Escape), Modifiers::NONE, 1);
        fx.until("locked again", locked);
    }
}

/// XWayland on its own display, started by the fixture's Floor, and an
/// X11 connection to that display only (never the desktop's `DISPLAY`);
/// `None` (the test is skipped) without the Xwayland binary.
fn xwayland(fx: &mut Fx) -> Option<x11rb::rust_connection::RustConnection> {
    fx.nested.sender().send(ToFloor::StartXwayland);
    let deadline = Instant::now() + Duration::from_secs(10);
    let display = loop {
        if let Some(n) = fx.nested.xdisplay().get() {
            break n;
        }
        if Instant::now() > deadline {
            eprintln!("SKIPPING: XWayland did not start");
            return None;
        }
        fx.step();
    };
    let (conn, _) = x11rb::connect(Some(&format!(":{display}"))).ok()?;
    Some(conn)
}

#[test]
fn x01_x11_windows_their_menus_and_their_size_requests_in_live() {
    use x11rb::connection::Connection as _;
    use x11rb::protocol::xproto::{
        AtomEnum, ConfigureWindowAux, ConnectionExt as _, CreateWindowAux, PropMode, WindowClass,
    };
    use x11rb::wrapper::ConnectionExt as _;
    let mut fx = fx();
    let Some(conn) = xwayland(&mut fx) else {
        return;
    };
    let root = conn.setup().roots[0].root;
    let make = |x: i16, y: i16, w: u16, h: u16, override_redirect: bool| {
        let id = conn.generate_id().expect("id");
        let aux = CreateWindowAux::new()
            .background_pixel(0x0040_4040)
            .override_redirect(u32::from(override_redirect));
        conn.create_window(
            0,
            id,
            root,
            x,
            y,
            w,
            h,
            0,
            WindowClass::INPUT_OUTPUT,
            0,
            &aux,
        )
        .expect("create");
        id
    };
    // A toplevel becomes a Live window with its title and size.
    let top = make(0, 0, 300, 200, false);
    conn.change_property8(
        PropMode::REPLACE,
        top,
        AtomEnum::WM_NAME,
        AtomEnum::STRING,
        b"xone",
    )
    .expect("title");
    conn.map_window(top).expect("map");
    conn.flush().expect("flush");
    fx.until("the X11 window opens", |fx| fx.window("xone").is_some());
    let rect = fx.window("xone").expect("window").rect();
    assert_eq!((rect.width, rect.height), (300.0, 200.0 + TITLE_BAR));
    // It asks for another size: a floating window takes it.
    conn.configure_window(top, &ConfigureWindowAux::new().width(420).height(260))
        .expect("configure");
    conn.flush().expect("flush");
    fx.until("resized as asked", |fx| {
        let r = fx.window("xone").expect("window").rect();
        (r.width, r.height) == (420.0, 260.0 + TITLE_BAR)
    });
    // A menu (override-redirect) is shown at its place, unframed, above.
    let menu = make(50, 60, 120, 40, true);
    conn.map_window(menu).expect("map");
    conn.flush().expect("flush");
    fx.until("the menu is shown", |fx| {
        fx.m.live.read(&fx.h.app).overlays().len() == 1
    });
    let o = fx.m.live.read(&fx.h.app).overlays()[0];
    assert_eq!(
        (o.rect.x, o.rect.y, o.rect.width, o.rect.height),
        (50.0, 60.0, 120.0, 40.0)
    );
    assert!(fx.h.app.find("overlay").is_some(), "drawn in the view");
    // Unmapped, it goes; the window stays.
    conn.unmap_window(menu).expect("unmap");
    conn.flush().expect("flush");
    fx.until("the menu is gone", |fx| {
        fx.m.live.read(&fx.h.app).overlays().is_empty()
    });
    assert!(fx.window("xone").is_some());
}

/// R04: a client may rewrite a buffer once it is released. A root kept
/// after that must still show the snapshot Live took, not the new pixels.
#[test]
fn n106_a_released_gpu_root_rewritten_by_its_client_stays_as_it_was_shown() {
    use std::os::fd::AsFd;
    const ARGB: u32 = 0x3432_5241;
    const ROOT: (u32, u32) = (480, 300);
    const CHILD: (u32, u32) = (120, 80);
    let Some((instance, adapter, device, queue, render_node_dev)) = gpu() else {
        return;
    };
    let Some(node) = render_node(render_node_dev) else {
        eprintln!("SKIPPING: no render node");
        return;
    };
    let Ok(gbm) = gbm::Device::new(node) else {
        eprintln!("SKIPPING: no GBM");
        return;
    };
    let mut fx = fx_without_xwayland();
    let mut rig = Rig::new(
        &fx,
        (&instance, &adapter, &device, &queue),
        (ROOT.0, ROOT.1),
    );
    let i = fx.open("root-with-child");
    let window = WindowId(1);
    for _ in 0..5 {
        rig.frame(&mut fx);
    }
    let buffer = |size: (u32, u32)| {
        gbm.create_buffer_object::<()>(
            size.0,
            size.1,
            gbm::Format::Argb8888,
            gbm::BufferObjectFlags::LINEAR,
        )
        .expect("gbm buffer")
    };
    let mut root = buffer(ROOT);
    let mut child = buffer(CHILD);
    fill_dmabuf(&mut root, ROOT, [0, 0, 255, 255]);
    // Premultiplied half-alpha green over the opaque red root. This catches
    // treating an ARGB8888 alpha byte as opaque or blending straight-alpha
    // color values through the GPU layer contract.
    fill_dmabuf(&mut child, CHILD, [0, 128, 0, 128]);
    let root_fd = root.fd().expect("root fd");
    let qh = fx.clients[i].queue.handle();
    let root_buffer = fx.clients[i]
        .client
        .attach_dmabuf(
            &qh,
            root_fd.as_fd(),
            ROOT.0 as i32,
            ROOT.1 as i32,
            root.stride(),
            ARGB,
            u64::from(root.modifier()),
        )
        .expect("root dmabuf");
    let deadline = Instant::now() + Duration::from_secs(5);
    while fx.nested.store().borrow().shows_gpu(window).is_none() {
        assert!(Instant::now() < deadline, "root was never shown");
        rig.frame(&mut fx);
    }
    let child_surface = fx.clients[i]
        .client
        .create_subsurface(&qh, (24, 18))
        .expect("subsurface");
    let child_fd = child.fd().expect("child fd");
    let child_buffer = fx.clients[i]
        .client
        .attach_dmabuf_to(
            &qh,
            &child_surface,
            child_fd.as_fd(),
            CHILD.0 as i32,
            CHILD.1 as i32,
            child.stride(),
            ARGB,
            u64::from(child.modifier()),
        )
        .expect("child dmabuf");
    assert!(
        rig.scanout(livspeil_ui_core::SurfaceId(1), ROOT).is_none(),
        "an active multi-part tree must never enter direct scanout"
    );
    let before = fx.nested.store().borrow().counts().gpu_snapshot_bytes;
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut composed = None;
    while fx.nested.store().borrow().counts().gpu_compositions == 0
        || fx.nested.store().borrow().counts().gpu_snapshot_bytes == before
    {
        assert!(
            Instant::now() < deadline,
            "root and child were not composed"
        );
        composed = rig.frame(&mut fx);
    }
    let output = composed.expect("composed surface texture");
    assert_eq!(
        read_surface_pixel(&device, &queue, &output, ROOT, 8, 8),
        [0, 0, 255, 255]
    );
    assert_eq!(
        read_surface_pixel(
            &device,
            &queue,
            &output,
            ROOT,
            24 + CHILD.0 / 2,
            18 + CHILD.1 / 2
        ),
        [0, 128, 127, 255]
    );
    assert_eq!(
        fx.nested.store().borrow().shows_gpu(window),
        None,
        "tree composition retires the standalone scanout source"
    );
    let snapshots = fx.nested.store().borrow().counts().gpu_snapshot_bytes - before;
    assert_eq!(
        snapshots,
        u64::from(ROOT.0 * ROOT.1 + CHILD.0 * CHILD.1) * 4
    );
    let root_buffer_id = wayland_client::Proxy::id(&root_buffer);
    let child_id = wayland_client::Proxy::id(&child_buffer);
    let deadline = Instant::now() + Duration::from_secs(5);
    while !(fx.client(i).released.contains(&root_buffer_id)
        && fx.client(i).released.contains(&child_id))
    {
        assert!(
            Instant::now() < deadline,
            "GPU tree buffers were not released"
        );
        rig.frame(&mut fx);
    }
    // The client may reuse a released buffer. It paints the root green
    // without committing it, then commits only a new child: the root is
    // kept, and must come from Live's snapshot, still red.
    fill_dmabuf(&mut root, ROOT, [0, 255, 0, 255]);
    let mut child2 = buffer(CHILD);
    fill_dmabuf(&mut child2, CHILD, [255, 0, 0, 255]);
    let child2_fd = child2.fd().expect("second child fd");
    let _child2_buffer = fx.clients[i]
        .client
        .attach_dmabuf_to(
            &qh,
            &child_surface,
            child2_fd.as_fd(),
            CHILD.0 as i32,
            CHILD.1 as i32,
            child2.stride(),
            ARGB,
            u64::from(child2.modifier()),
        )
        .expect("second child dmabuf");
    let centre = (24 + CHILD.0 / 2, 18 + CHILD.1 / 2);
    let deadline = Instant::now() + Duration::from_secs(5);
    let shown = loop {
        if let Some(shown) = rig.frame(&mut fx)
            && read_surface_pixel(&device, &queue, &shown, ROOT, centre.0, centre.1)
                == [255, 0, 0, 255]
        {
            break shown;
        }
        assert!(Instant::now() < deadline, "the new child was never shown");
    };
    assert_eq!(
        read_surface_pixel(&device, &queue, &shown, ROOT, 8, 8),
        [0, 0, 255, 255],
        "a kept root sampled the client's reused buffer instead of the snapshot"
    );
}

/// R02/R03/R05: Live draws late. Child commits made while it does not
/// draw coalesce: the newest is shown over the kept root and every
/// superseded buffer is released.
#[test]
fn n107_child_commits_made_while_live_does_not_draw_show_the_newest_and_release_the_rest() {
    use std::os::fd::AsFd;
    const ARGB: u32 = 0x3432_5241;
    const ROOT: (u32, u32) = (480, 300);
    const CHILD: (u32, u32) = (120, 80);
    let Some((instance, adapter, device, queue, render_node_dev)) = gpu() else {
        return;
    };
    let Some(node) = render_node(render_node_dev) else {
        eprintln!("SKIPPING: no render node");
        return;
    };
    let Ok(gbm) = gbm::Device::new(node) else {
        eprintln!("SKIPPING: no GBM");
        return;
    };
    let mut fx = fx_without_xwayland();
    let mut rig = Rig::new(
        &fx,
        (&instance, &adapter, &device, &queue),
        (ROOT.0, ROOT.1),
    );
    let i = fx.open("root-with-child");
    let window = WindowId(1);
    for _ in 0..5 {
        rig.frame(&mut fx);
    }
    let buffer = |size: (u32, u32)| {
        gbm.create_buffer_object::<()>(
            size.0,
            size.1,
            gbm::Format::Argb8888,
            gbm::BufferObjectFlags::LINEAR,
        )
        .expect("gbm buffer")
    };
    let mut root = buffer(ROOT);
    fill_dmabuf(&mut root, ROOT, [0, 0, 255, 255]);
    let root_fd = root.fd().expect("root fd");
    let qh = fx.clients[i].queue.handle();
    let _root_buffer = fx.clients[i]
        .client
        .attach_dmabuf(
            &qh,
            root_fd.as_fd(),
            ROOT.0 as i32,
            ROOT.1 as i32,
            root.stride(),
            ARGB,
            u64::from(root.modifier()),
        )
        .expect("root dmabuf");
    let deadline = Instant::now() + Duration::from_secs(5);
    while fx.nested.store().borrow().shows_gpu(window).is_none() {
        assert!(Instant::now() < deadline, "root was never shown");
        rig.frame(&mut fx);
    }
    let child_surface = fx.clients[i]
        .client
        .create_subsurface(&qh, (24, 18))
        .expect("subsurface");
    // Live does not draw while the child commits three buffers.
    let colours = [[255, 0, 0, 255], [0, 255, 0, 255], [255, 255, 0, 255]];
    let mut children = Vec::new();
    for colour in colours {
        let mut bo = buffer(CHILD);
        fill_dmabuf(&mut bo, CHILD, colour);
        let fd = bo.fd().expect("child fd");
        let wl = fx.clients[i]
            .client
            .attach_dmabuf_to(
                &qh,
                &child_surface,
                fd.as_fd(),
                CHILD.0 as i32,
                CHILD.1 as i32,
                bo.stride(),
                ARGB,
                u64::from(bo.modifier()),
            )
            .expect("child dmabuf");
        for _ in 0..3 {
            fx.step();
        }
        children.push((bo, fd, wl));
    }
    let centre = (24 + CHILD.0 / 2, 18 + CHILD.1 / 2);
    let newest = colours[2];
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut seen = None;
    let shown = loop {
        if let Some(shown) = rig.frame(&mut fx) {
            let pixel = read_surface_pixel(&device, &queue, &shown, ROOT, centre.0, centre.1);
            if pixel == newest {
                break shown;
            }
            seen = Some(pixel);
        }
        assert!(
            Instant::now() < deadline,
            "the newest child never showed (last {seen:?}, counts {:?})",
            fx.nested.store().borrow().counts()
        );
    };
    assert_eq!(
        read_surface_pixel(&device, &queue, &shown, ROOT, 8, 8),
        [0, 0, 255, 255],
        "the root left the picture"
    );
    // Every buffer, superseded or shown, is given back.
    let deadline = Instant::now() + Duration::from_secs(5);
    while !children.iter().all(|(_, _, wl)| {
        fx.client(i)
            .released
            .contains(&wayland_client::Proxy::id(wl))
    }) {
        assert!(
            Instant::now() < deadline,
            "a child buffer was never released (released {:?})",
            fx.client(i).released
        );
        rig.frame(&mut fx);
    }
}

/// A28d: the Debug mode's Floor report asks the Floor over the message
/// boundary and shows its answer: the open window, its shell, its client
/// and its configure handshake.
#[test]
fn n110_the_floor_reports_its_windows_over_the_message_boundary() {
    let mut fx = fx();
    let _ = fx.open("inspected");
    let report = fx.nested.floor_report();
    let deadline = Instant::now() + Duration::from_secs(5);
    let rows = loop {
        let inspection = livspeil_inspect::Inspection::of(&report);
        if !inspection.is_empty() {
            break inspection.rows().to_vec();
        }
        assert!(Instant::now() < deadline, "the Floor never answered");
        fx.step();
    };
    let window = rows
        .iter()
        .find(|r| matches!(r.subject, Some(livspeil_inspect::Subject::Window(_))))
        .unwrap_or_else(|| panic!("the window is reported: {rows:#?}"));
    assert_eq!(window.value, "xdg toplevel");
    for label in [
        "client",
        "mapped",
        "configure",
        "root content",
        "output",
        "seat",
    ] {
        assert!(
            rows.iter().any(|r| r.label == label),
            "{label} is reported: {rows:#?}"
        );
    }
}

mod crop;
mod floor_report;
mod fullscreen;
mod gpu_tree;
mod memory;
mod menus;
mod motion;
mod presentation;
mod room;
