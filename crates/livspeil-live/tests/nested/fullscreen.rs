// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Apps that start fullscreen or toggle it, X11 (through the Floor's own
//! XWayland) and Wayland, and the focus an X11 app takes as it opens
//! (A34). Case ids are those of `docs/test-plan.md`, sections N
//! and X.

use x11rb::connection::Connection as _;
use x11rb::protocol::xproto::{
    Atom, AtomEnum, ClientMessageEvent, ConnectionExt as _, CreateWindowAux, EventMask, PropMode,
    Window, WindowClass,
};
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as _;

use super::*;

/// One X11 app: its own connection to the fixture's XWayland, so its own
/// X11 client, as every app the person starts is.
pub(super) struct X11App {
    pub(super) conn: RustConnection,
    pub(super) root: Window,
    net_wm_state: Atom,
    fullscreen: Atom,
}

/// `_NET_WM_STATE` actions (EWMH).
const REMOVE: u32 = 0;
const ADD: u32 = 1;
const TOGGLE: u32 = 2;

impl X11App {
    /// Start XWayland if it is not, and connect; `None` (the test is
    /// skipped) without the Xwayland binary.
    pub(super) fn start(fx: &mut Fx) -> Option<X11App> {
        let conn = match fx.nested.xdisplay().get() {
            Some(display) => x11rb::connect(Some(&format!(":{display}"))).ok()?.0,
            None => xwayland(fx)?,
        };
        let atom = |name: &[u8]| {
            conn.intern_atom(false, name)
                .expect("intern")
                .reply()
                .expect("atom")
                .atom
        };
        let (net_wm_state, fullscreen) =
            (atom(b"_NET_WM_STATE"), atom(b"_NET_WM_STATE_FULLSCREEN"));
        Some(X11App {
            root: conn.setup().roots[0].root,
            conn,
            net_wm_state,
            fullscreen,
        })
    }

    /// Map a toplevel titled `title`, fullscreen from the start (its
    /// state set before it is mapped, as `feh -F` does) or not.
    pub(super) fn open(&self, title: &str, fullscreen: bool) -> Window {
        let id = self.conn.generate_id().expect("id");
        self.conn
            .create_window(
                0,
                id,
                self.root,
                0,
                0,
                640,
                480,
                0,
                WindowClass::INPUT_OUTPUT,
                0,
                &CreateWindowAux::new().background_pixel(0x0040_4040),
            )
            .expect("create");
        self.conn
            .change_property8(
                PropMode::REPLACE,
                id,
                AtomEnum::WM_NAME,
                AtomEnum::STRING,
                title.as_bytes(),
            )
            .expect("title");
        if fullscreen {
            self.conn
                .change_property32(
                    PropMode::REPLACE,
                    id,
                    self.net_wm_state,
                    AtomEnum::ATOM,
                    &[self.fullscreen],
                )
                .expect("state");
        }
        self.conn.map_window(id).expect("map");
        self.conn.flush().expect("flush");
        id
    }

    /// Ask the window manager to change `window`'s fullscreen state, as
    /// feh's `f` key and mpv's do.
    fn ask(&self, window: Window, action: u32) {
        let message = ClientMessageEvent::new(
            32,
            window,
            self.net_wm_state,
            [action, self.fullscreen, 0, 1, 0],
        );
        self.conn
            .send_event(
                false,
                self.root,
                EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY,
                message,
            )
            .expect("send");
        self.conn.flush().expect("flush");
    }

    /// Whether `window`'s `_NET_WM_STATE` says fullscreen (the window
    /// manager keeps it).
    fn says_fullscreen(&self, window: Window) -> bool {
        self.conn
            .get_property(false, window, self.net_wm_state, AtomEnum::ATOM, 0, 32)
            .expect("ask")
            .reply()
            .expect("state")
            .value32()
            .is_some_and(|mut atoms| atoms.any(|a| a == self.fullscreen))
    }

    /// `window`'s size, as X11 has it.
    fn size(&self, window: Window) -> (u16, u16) {
        let geometry = self
            .conn
            .get_geometry(window)
            .expect("ask")
            .reply()
            .expect("geometry");
        (geometry.width, geometry.height)
    }
}

pub(super) fn focused(fx: &Fx, title: &str) -> bool {
    fx.window(title)
        .is_some_and(|s| fx.desktop().focus() == Some(s.id()))
}

fn fullscreen(fx: &Fx, title: &str) -> bool {
    fx.window(title).is_some_and(Surface::is_fullscreen)
}

/// X02: every X11 app the person starts takes the focus as it opens, as a
/// Wayland app does, though XWayland is one client for all of them; a
/// second window of an app already open asks for attention instead.
#[test]
fn x02_every_x11_app_takes_the_focus_as_it_opens() {
    let mut fx = fx();
    let Some(first) = X11App::start(&mut fx) else {
        return;
    };
    first.open("first", false);
    fx.until("the first app's window", |fx| focused(fx, "first"));
    let second = X11App::start(&mut fx).expect("a second X11 app");
    second.open("second", false);
    fx.until("the second app's window has the focus", |fx| {
        focused(fx, "second")
    });
    second.open("second-more", false);
    fx.until("its second window opens", |fx| {
        fx.window("second-more").is_some()
    });
    for _ in 0..10 {
        fx.step();
    }
    assert!(focused(&fx, "second"), "a second window took the focus");
    assert!(
        fx.window("second-more")
            .is_some_and(Surface::wants_attention),
        "the second window asks for attention"
    );
}

/// X03: an X11 app that starts fullscreen (its state set before it maps,
/// as `feh -F` does) opens fullscreen, focused and sized to the output,
/// over the windows already there. A window an app opens behind the
/// person (its second) asking the same is refused and told so.
#[test]
fn x03_an_x11_app_that_starts_fullscreen_opens_fullscreen() {
    let mut fx = fx();
    let Some(first) = X11App::start(&mut fx) else {
        return;
    };
    first.open("first", false);
    fx.until("the first app's window", |fx| focused(fx, "first"));
    let viewer = X11App::start(&mut fx).expect("a second X11 app");
    let window = viewer.open("viewer", true);
    fx.until("fullscreen and focused", |fx| {
        fullscreen(fx, "viewer") && focused(fx, "viewer")
    });
    fx.until("sized to the output", |_| {
        viewer.size(window) == (W as u16, H as u16)
    });
    assert!(viewer.says_fullscreen(window));
    assert!(
        fx.h.app.find("fullscreen:viewer").is_some(),
        "drawn without a frame"
    );
    assert_eq!(
        fx.desktop().stack().last().map(Surface::title),
        Some("viewer"),
        "in front of the window already there"
    );

    let behind = viewer.open("viewer-more", true);
    fx.until("the second window opens", |fx| {
        fx.window("viewer-more").is_some()
    });
    fx.until("told it is not fullscreen", |_| {
        !viewer.says_fullscreen(behind)
    });
    assert!(!fullscreen(&fx, "viewer-more"));
    assert!(fullscreen(&fx, "viewer") && focused(&fx, "viewer"));
}

/// X04: an X11 window follows the fullscreen message (EWMH add, remove
/// and toggle), as feh's `f` key and mpv's work, and its state says so.
#[test]
fn x04_an_x11_window_follows_the_fullscreen_message() {
    let mut fx = fx();
    let Some(app) = X11App::start(&mut fx) else {
        return;
    };
    let window = app.open("viewer", false);
    fx.until("focused", |fx| focused(fx, "viewer"));
    for (action, want) in [
        (ADD, true),
        (REMOVE, false),
        (TOGGLE, true),
        (TOGGLE, false),
    ] {
        app.ask(window, action);
        fx.until("the desktop follows", |fx| fullscreen(fx, "viewer") == want);
        fx.until("the state says so", |_| app.says_fullscreen(window) == want);
    }
}

/// N116: a Wayland app that asks to be fullscreen before its first commit
/// (mpv --fs, a game) opens fullscreen over the windows already there.
#[test]
fn n116_a_wayland_app_asking_fullscreen_from_the_start_opens_fullscreen() {
    let mut fx = fx();
    fx.open("first");
    let i = fx.connect_with(ClientConfig {
        title: "player".to_owned(),
        fullscreen: true,
        ..ClientConfig::default()
    });
    fx.until("fullscreen and focused", |fx| {
        fullscreen(fx, "player") && focused(fx, "player")
    });
    fx.until("told so", |fx| {
        fx.client(i)
            .state
            .is_some_and(|s| s.contains(XdgState::FULLSCREEN))
    });
    assert_eq!(fx.client(i).asked, (Some(W as u32), Some(H as u32)));
}

#[test]
fn n119_what_an_app_says_it_shows_reaches_lives_pictures_until_it_closes() {
    use livspeil_floor::server::ContentKind;
    use livspeil_floor::testclient::ContentType;
    let mut fx = fx();
    fx.connect_with(ClientConfig {
        title: "game".to_owned(),
        content: Some(ContentType::Game),
        ..ClientConfig::default()
    });
    fx.until("open", |fx| fx.window("game").is_some());
    // The first window of a fresh Floor.
    let window = WindowId(1);
    let store = fx.nested.store();
    fx.until("told", |_| {
        store.borrow().content(window) == ContentKind::Game
    });
    let gone = fx.clients.remove(0);
    drop(gone);
    fx.until("closed", |fx| fx.window("game").is_none());
    assert_eq!(
        store.borrow().content(window),
        ContentKind::None,
        "forgotten"
    );
}
