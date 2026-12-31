// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Clients: programs that show windows on the desktop.
//!
//! A client never sees the desktop. It is told what happened to its own
//! windows ([`ClientEvent`]) and answers with requests put in an
//! [`Outbox`], which the desktop's policy checks. Clients here run in
//! process, or stand for a program out of process that speaks another
//! protocol (a Wayland client, through the Floor); the boundary is
//! messages either way.

use livspeil_desk::{Point, Rect, Refused, Reply, Request, Size, SurfaceId, WindowButtons};
use livspeil_ui_core::{Element, EntityId, GrabEvent, KeyEvent, MouseButton, div};
use livspeil_ui_theme::Theme;

/// What a client is told about its own windows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ClientEvent {
    /// A window it asked for is open.
    Opened(SurfaceId),
    /// The person wants this window closed.
    CloseRequested(SurfaceId),
    /// This window is gone.
    Closed(SurfaceId),
    /// How this window is shown now: told when it opens and whenever its
    /// size, state or focus changes.
    Configure(SurfaceId, Configure),
}

/// How a window is shown, as its client needs to know.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Configure {
    /// The top-left of the client's content/window geometry on the output,
    /// in logical pixels. Floor uses this to constrain shell popups against
    /// the output without coupling protocol state to the desk model.
    pub position: Point,
    /// The size of its content: its rect without the frame's title bar
    /// (all of its rect when it is fullscreen).
    pub size: Size,
    /// It is the window in use: the desktop's focused one.
    pub focused: bool,
    /// Keys go to it: it is focused, and Live's own interface (a menu, the
    /// launcher) does not have the keyboard.
    pub keyboard: bool,
    /// It fills the workspace.
    pub filled: bool,
    /// It is a tile of a tiling layout.
    pub tiled: bool,
    /// It is being resized by hand: `size` is where the pointer has it
    /// now, and more sizes follow until one without this.
    pub resizing: bool,
    /// It covers the whole output without a frame.
    pub fullscreen: bool,
    /// It is put away.
    pub minimized: bool,
    /// Where Live draws its buttons over the content, for an app whose
    /// toolbar is the bar ([`livspeil_desk::WindowStyle::Unified`]) to keep
    /// free; none while Live draws the bar or the window is fullscreen.
    pub buttons: Option<ButtonsPlace>,
}

/// Where Live's window buttons (arrange and close) are over a window's
/// content: a box of `size` in the top corner at `end`. It does not change
/// with the window's size, only with the setting `window.buttons`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ButtonsPlace {
    /// The end of the bar they are at.
    pub end: WindowButtons,
    /// The room they take, their margins included.
    pub size: Size,
}

impl ButtonsPlace {
    /// Where they are in content `width` wide, from its top-left corner.
    #[must_use]
    pub fn rect(&self, width: f32) -> Rect {
        let x = match self.end {
            WindowButtons::Leading => 0.0,
            WindowButtons::Trailing => (width - self.size.width).max(0.0),
        };
        Rect::new(x, 0.0, self.size.width, self.size.height)
    }
}

/// The requests a client sends back.
#[derive(Debug, Default)]
pub struct Outbox(Vec<Request>);

impl Outbox {
    /// Send `request` to the desktop.
    pub fn send(&mut self, request: Request) {
        self.0.push(request);
    }

    pub(crate) fn take(&mut self) -> Vec<Request> {
        std::mem::take(&mut self.0)
    }
}

/// A program on the desktop.
pub trait Client {
    /// It was connected: open its first windows here.
    fn start(&mut self, out: &mut Outbox);

    /// Something happened to one of its windows.
    fn event(&mut self, event: ClientEvent, out: &mut Outbox);

    /// What it shows inside the window `surface`, below the frame.
    fn content(&mut self, surface: SurfaceId, theme: &Theme) -> Element;

    /// The view its content of the window `surface` is, for a client that
    /// runs in Live's process and draws with views ([`crate::builtin`]):
    /// when the desktop focuses the window, the keyboard goes into it.
    fn content_view(&self, _surface: SurfaceId) -> Option<EntityId> {
        None
    }

    /// What it shows in its overlay `key` ([`crate::live::Overlay`]): a
    /// surface of its own above every window, with no frame (an X11 menu
    /// or tooltip).
    fn overlay(&mut self, _key: u64, _theme: &Theme) -> Element {
        div()
    }

    /// Messages for it arrived from outside (another thread or process):
    /// send what they ask for. Called again while it sends requests.
    fn poll(&mut self, _out: &mut Outbox) {}

    /// The desktop's answers to the requests it just sent, in order.
    fn answered(&mut self, _answers: &[Result<Reply, Refused>]) {}

    /// A key pressed for its focused window `surface`, which Live did not take
    /// for itself. Returns whether it took it.
    fn key(&mut self, _surface: SurfaceId, _key: &KeyEvent) -> bool {
        false
    }

    /// `key` was let go, whoever has the keyboard now: a client that heard it
    /// pressed hears this.
    fn key_released(&mut self, _key: &KeyEvent) {}

    /// Live took a key for itself: its menus close, as for a press outside
    /// all of its windows.
    fn close_menus(&mut self) {}

    /// The pointer moved on the desktop: called once before the content
    /// under it sees the move (`before`), and once after.
    fn pointer_moved(&mut self, _before: bool) {}

    /// The host's logical pointer position in the Live output. This is
    /// separate from [`Client::pointer_moved`] because protocol-backed
    /// clients need the absolute position for visual-only surfaces such as
    /// Wayland drag icons, even while the pointer is over empty desktop
    /// space.
    fn pointer_position(&mut self, _x: f32, _y: f32) {}

    /// The host lost the pointer without another motion event (for example,
    /// because the physical seat paused for a VT switch).
    fn pointer_left(&mut self) {}

    /// The pointer pressed on the stage, after the content under it saw the
    /// press. A press that landed on none of this client's windows closes
    /// their menus (a press closes every menu but those of the window it
    /// lands in).
    fn pointer_pressed(&mut self) {}

    /// `button` was let go, after the content that was pressed heard of it, if
    /// it is still there.
    fn pointer_released(&mut self, _button: MouseButton) {}

    /// While the host holds the pointer (a client of the focused window
    /// `surface` locked or confined it): raw motion, or the end of the
    /// hold.
    fn grab(&mut self, _surface: SurfaceId, _event: &GrabEvent) {}
}

/// The id of the sample window's app in the catalog.
pub const SAMPLE_APP: &str = "livspeil.blank.desktop";

/// The sample window as a built-in app, where sample clients exist: each
/// start opens a new [`Blank`], titled from `count` as the launch key
/// titles them ([`sample_window`]).
pub(crate) fn sample_app(count: std::rc::Rc<std::cell::Cell<u32>>) -> crate::builtin::Builtin {
    let entry = livspeil_apps::AppEntry {
        id: SAMPLE_APP.to_owned(),
        name: "Blank".to_owned(),
        generic_name: "Sample window".to_owned(),
        keywords: vec!["window".to_owned(), "sample".to_owned()],
        categories: Vec::new(),
        icon: None,
        exec: Vec::new(),
        terminal: false,
        try_exec: None,
        window_class: None,
    };
    crate::builtin::Builtin::new(entry, move |_| sample_window(&count))
        .only_where(crate::HostMode::has_sample)
        .anew_each_start()
}

/// A new sample window, the next of `count`: "Window 2", "Window 3".
pub(crate) fn sample_window(count: &std::cell::Cell<u32>) -> Box<dyn Client> {
    let n = count.get() + 1;
    count.set(n);
    Box::new(Blank::new(format!("Window {n}")))
}

/// A client with one empty window, which closes when asked.
#[derive(Debug)]
pub struct Blank {
    title: String,
}

impl Blank {
    /// A blank window titled `title`.
    pub fn new(title: impl Into<String>) -> Self {
        Blank {
            title: title.into(),
        }
    }
}

impl Client for Blank {
    fn start(&mut self, out: &mut Outbox) {
        out.send(Request::OpenWindow {
            title: self.title.clone(),
            app_id: "livspeil.blank".to_owned(),
            size: Size::new(720.0, 460.0),
            style: livspeil_desk::WindowStyle::Framed,
        });
    }

    fn event(&mut self, event: ClientEvent, out: &mut Outbox) {
        match event {
            ClientEvent::Opened(surface) => out.send(Request::SetMenu {
                surface,
                menu: Some(crate::sample_menus::place()),
            }),
            ClientEvent::CloseRequested(surface) => out.send(Request::Destroy(surface)),
            _ => {}
        }
    }

    fn content(&mut self, _surface: SurfaceId, _theme: &Theme) -> Element {
        div().w_full().h_full()
    }
}
