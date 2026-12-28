// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! XWayland (desk spec slice X1): the Floor starts `Xwayland` when Live
//! asks ([`ToFloor::StartXwayland`]) and is its X11 window manager
//! (Smithay's `X11Wm`). X11 windows go to Live as Wayland toplevels do,
//! through the surface XWayland associates with each; override-redirect
//! windows (menus, tooltips) go as overlays ([`FromFloor::Overlay`]).

use smithay::{
    desktop::PopupKind,
    input::{
        Seat,
        keyboard::{KeyboardTarget, KeysymHandle, ModifiersState},
    },
    reexports::wayland_server::{Client, Resource, protocol::wl_surface::WlSurface},
    utils::{IsAlive, Logical, Rectangle, Serial},
    wayland::{
        compositor::{BufferAssignment, get_role},
        seat::WaylandFocus,
        selection::SelectionTarget,
        xwayland_shell::{XWAYLAND_SHELL_ROLE, XWaylandShellHandler, XWaylandShellState},
    },
    xwayland::{
        X11Surface, X11Wm, XWaylandClientData, XwmHandler,
        xwm::{Reorder, ResizeEdge, WmWindowProperty, X11Window, XwmId},
    },
};

mod deadline;
mod display;
mod life;
mod process;
mod reader;
mod watchdog;

pub(super) use self::life::Keeper;
#[cfg(test)]
pub(super) use self::process::xwayland_pid;
pub(super) use self::reader::App;
use super::super::picture::Area;
use super::super::xwayland::XwaylandExit;
use super::{
    ClientKey, Data, FromFloor, Release, ServerState, Shell, Window, WindowId, clamp_size,
    take_commit,
};
use smithay::backend::input::KeyState;

/// The keyboard focus: a Wayland surface, or an X11 window (which is
/// given the X11 input focus as well as its surface's keyboard).
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Focus {
    /// A Wayland client's surface.
    Surface(WlSurface),
    /// An X11 window.
    X11(X11Surface),
}

impl IsAlive for Focus {
    fn alive(&self) -> bool {
        match self {
            Focus::Surface(s) => s.alive(),
            Focus::X11(x) => IsAlive::alive(x),
        }
    }
}

impl WaylandFocus for Focus {
    fn wl_surface(&self) -> Option<std::borrow::Cow<'_, WlSurface>> {
        match self {
            Focus::Surface(s) => Some(std::borrow::Cow::Borrowed(s)),
            Focus::X11(x) => WaylandFocus::wl_surface(x),
        }
    }
}

impl From<Focus> for WlSurface {
    fn from(focus: Focus) -> Self {
        match focus {
            Focus::Surface(surface) => surface,
            Focus::X11(surface) => WaylandFocus::wl_surface(&surface)
                .expect("XWayland focus always has a Wayland surface")
                .into_owned(),
        }
    }
}

impl From<PopupKind> for Focus {
    fn from(popup: PopupKind) -> Self {
        Focus::Surface(popup.wl_surface().clone())
    }
}

impl KeyboardTarget<ServerState> for Focus {
    fn enter(
        &self,
        seat: &Seat<ServerState>,
        data: &mut ServerState,
        keys: Vec<KeysymHandle<'_>>,
        serial: Serial,
    ) {
        match self {
            Focus::Surface(s) => KeyboardTarget::enter(s, seat, data, keys, serial),
            Focus::X11(x) => KeyboardTarget::enter(x, seat, data, keys, serial),
        }
    }

    fn leave(&self, seat: &Seat<ServerState>, data: &mut ServerState, serial: Serial) {
        match self {
            Focus::Surface(s) => KeyboardTarget::leave(s, seat, data, serial),
            Focus::X11(x) => KeyboardTarget::leave(x, seat, data, serial),
        }
    }

    fn key(
        &self,
        seat: &Seat<ServerState>,
        data: &mut ServerState,
        key: KeysymHandle<'_>,
        state: KeyState,
        serial: Serial,
        time: u32,
    ) {
        match self {
            Focus::Surface(s) => KeyboardTarget::key(s, seat, data, key, state, serial, time),
            Focus::X11(x) => KeyboardTarget::key(x, seat, data, key, state, serial, time),
        }
    }

    fn modifiers(
        &self,
        seat: &Seat<ServerState>,
        data: &mut ServerState,
        modifiers: ModifiersState,
        serial: Serial,
    ) {
        match self {
            Focus::Surface(s) => KeyboardTarget::modifiers(s, seat, data, modifiers, serial),
            Focus::X11(x) => KeyboardTarget::modifiers(x, seat, data, modifiers, serial),
        }
    }
}

/// A buffer an XWayland surface committed before it was associated with
/// its X11 window, kept (the newest only) until it is.
#[derive(Debug)]
pub(super) struct Unpaired {
    buffer: smithay::reexports::wayland_server::protocol::wl_buffer::WlBuffer,
    release: Option<Release>,
}

impl Unpaired {
    /// Give the buffer back and signal its release point.
    pub(super) fn drop_now(self) {
        if self.buffer.is_alive() {
            self.buffer.release();
        }
    }
}

/// The client key of `client` if it is XWayland.
pub(super) fn xwayland_key(client: &Client) -> Option<ClientKey> {
    client
        .get_data::<XWaylandClientData>()
        .and_then(|d| d.user_data().get::<ClientKey>().copied())
}

/// What tells Live an X11 window is open.
pub(super) fn opened_x11(
    window: WindowId,
    client: ClientKey,
    x: &X11Surface,
    size: (u32, u32),
    new_app: bool,
) -> FromFloor {
    let side = |s: Option<smithay::utils::Size<i32, Logical>>| {
        s.map_or((0, 0), |s| {
            (s.w.max(0).unsigned_abs(), s.h.max(0).unsigned_abs())
        })
    };
    FromFloor::Opened {
        window,
        client,
        title: x.title(),
        app_id: x.class(),
        size,
        min: side(x.min_size()),
        max: side(x.max_size()),
        new_app,
    }
}

impl ServerState {
    /// What a mapping X11 window asked for before (EWMH's initial
    /// `_NET_WM_STATE`): a fullscreen wish is Live's once the window is
    /// open, as an xdg window's from before its first commit is.
    pub(super) fn read_initial_state(&mut self, window: &X11Surface) {
        let Some(reader) = self.xwayland.reader() else {
            return;
        };
        match reader.initial(window.window_id()) {
            Ok(initial) if initial.fullscreen => {}
            Ok(_) => return,
            Err(reader::Unresponsive) => return self.xwayland.unanswered(),
        }
        // Smithay's copy of the state follows the client's property, so
        // Live's answer (fullscreen or refused) rewrites it.
        if let Err(e) = window.set_fullscreen(true) {
            tracing::debug!("floor server: cannot note an X11 window's state: {e}");
        }
        if let Some(index) = self.x11_index(window) {
            self.windows[index].wants_fullscreen = Some(true);
        }
    }

    /// Whether X11 window `index` is the only shown window of its app: the
    /// app's first, as a Wayland client's first window is. False without
    /// the Floor's connection (every X11 window is XWayland's then).
    pub(super) fn x11_new_app(&self, index: usize) -> bool {
        let Some(reader) = self.xwayland.reader() else {
            return false;
        };
        let app = |w: &Window| w.x11().map(|x| reader.app(x.window_id()));
        let Some(this) = self.windows.get(index).and_then(app) else {
            return false;
        };
        !self
            .windows
            .iter()
            .enumerate()
            .any(|(i, w)| i != index && w.mapped && !w.overlay && app(w) == Some(this))
    }

    /// The window that is X11 window `x`, by its X11 id: one window's at a
    /// time, as an id is free again only once its window is destroyed, and
    /// a session has one XWayland. Smithay calls no two surfaces equal once
    /// the window is destroyed, so by its equality a destroyed window was
    /// never found and stayed for good (A46).
    fn x11_index(&self, x: &X11Surface) -> Option<usize> {
        let id = x.window_id();
        self.windows
            .iter()
            .position(|w| w.x11().is_some_and(|mine| mine.window_id() == id))
    }

    fn xwayland_key(&self) -> Option<ClientKey> {
        self.xwayland.key()
    }

    /// Note where Live shows window `id`'s content; an X11 window is
    /// moved there with its next configure.
    pub(super) fn position(&mut self, id: WindowId, x: i32, y: i32) {
        if let Some(w) = self.windows.iter_mut().find(|w| w.id == id) {
            w.position = (x.clamp(-32_768, 32_767), y.clamp(-32_768, 32_767));
        }
        self.reconstrain_popups(id);
        self.reposition_input_method_popups();
    }

    /// Configure X11 window `id`: its place ([`ToFloor::Position`]) and
    /// `size`, and its states.
    pub(super) fn configure_x11(
        &mut self,
        id: WindowId,
        size: (u32, u32),
        (activated, maximized, fullscreen): (bool, bool, bool),
    ) {
        let Some(w) = self.window(id).filter(|w| !w.overlay) else {
            return;
        };
        let Some(x) = w.x11().cloned() else {
            return;
        };
        let rect = Rectangle::new(
            w.position.into(),
            (clamp_size(size.0), clamp_size(size.1)).into(),
        );
        let done = x
            .configure(rect)
            .map_err(|e| e.to_string())
            .and_then(|()| x.set_activated(activated).map_err(|e| e.to_string()))
            .and_then(|()| x.set_maximized(maximized).map_err(|e| e.to_string()))
            .and_then(|()| x.set_fullscreen(fullscreen).map_err(|e| e.to_string()));
        if let Err(e) = done {
            tracing::debug!("floor server: cannot configure an X11 window: {e}");
        }
        // The focused window is on top of X11's stack too, so its menus
        // and the windows it opens come above the others.
        if activated
            && let Some(wm) = self.xwayland.wm_mut()
            && let Err(e) = wm.raise_window(&x)
        {
            tracing::debug!("floor server: cannot raise an X11 window: {e}");
        }
    }

    /// X11 window `id` is put away, or no longer ([`ToFloor::Minimized`]).
    pub(super) fn tell_minimized(&self, id: WindowId, minimized: bool) {
        let window = self.window(id).and_then(|w| w.x11());
        if let Some(Err(e)) = window.map(|x| x.set_suspended(minimized)) {
            tracing::debug!("floor server: cannot tell an X11 window it is hidden: {e}");
        }
    }

    /// Tell Live where overlay `index` is, at `size` if X11 has none.
    pub(super) fn tell_overlay(&mut self, index: usize, size: (u32, u32)) {
        let w = &self.windows[index];
        let Some(x) = w.x11() else {
            return;
        };
        let g = x.geometry();
        let size = if g.size.w > 0 && g.size.h > 0 {
            (g.size.w.unsigned_abs(), g.size.h.unsigned_abs())
        } else {
            size
        };
        self.out.send(FromFloor::Overlay {
            window: w.id,
            client: w.client,
            x: g.loc.x,
            y: g.loc.y,
            size,
        });
    }

    /// A commit of XWayland surface `root` before its X11 window is
    /// known: its buffer is kept (the newest only) until it is. Returns
    /// false for any other surface.
    pub(super) fn keep_unpaired(&mut self, root: &WlSurface) -> bool {
        let ours = root
            .client()
            .is_some_and(|c| c.get_data::<XWaylandClientData>().is_some());
        if !ours || get_role(root) != Some(XWAYLAND_SHELL_ROLE) {
            return false;
        }
        let release = self.take_release(root);
        match take_commit(root).0 {
            Some(BufferAssignment::NewBuffer(buffer)) => {
                let older = self
                    .unpaired
                    .insert(root.id(), Unpaired { buffer, release });
                if let Some(older) = older {
                    older.drop_now();
                }
            }
            Some(BufferAssignment::Removed) => {
                if let Some(older) = self.unpaired.remove(&root.id()) {
                    older.drop_now();
                }
            }
            None => {}
        }
        true
    }

    /// Make window `index` the X11 window `x`'s, as XWayland associated
    /// `surface` with it: what the surface committed before is shown.
    fn associate(&mut self, index: usize, surface: WlSurface) {
        let window = &mut self.windows[index];
        let replaced = window.surface.replace(surface.clone());
        if let Some(replaced) = replaced.filter(|replaced| replaced != &surface) {
            self.output.leave(&replaced);
        }
        if window.mapped {
            // Open already: this surface is the window's content from now.
            self.output.enter(&surface);
        }
        self.learn_x11_process(index);
        if let Some(kept) = self.unpaired.remove(&surface.id()) {
            let whole = Area::whole(u32::MAX, u32::MAX);
            self.apply(
                index,
                &surface,
                Some(BufferAssignment::NewBuffer(kept.buffer)),
                whole,
                kept.release,
            );
        }
    }

    /// Ask the X server which process X11 window `index` is of, unless it is
    /// known: once the window has a surface, as what it shows is charged from
    /// then, and most windows of a toolkit never show.
    fn learn_x11_process(&mut self, index: usize) {
        let window = &self.windows[index];
        let (None, Some(x), Some(reader)) = (window.process, window.x11(), self.xwayland.reader())
        else {
            return;
        };
        match reader.process(x.window_id()) {
            Ok(pid) => self.windows[index].process = self.app_process(pid),
            Err(reader::Unresponsive) => self.xwayland.unanswered(),
        }
    }

    fn new_x11(&mut self, x: X11Surface, overlay: bool) {
        let Some(client) = self.xwayland_key() else {
            return;
        };
        if self.x11_index(&x).is_some() {
            return;
        }
        let id = WindowId(self.next_window);
        self.next_window += 1;
        let loc = x.geometry().loc;
        let mut w = Window::new(id, client, Shell::X11(x));
        w.overlay = overlay;
        w.position = (loc.x, loc.y);
        self.windows.push(w);
    }

    /// X11 window `x` is unmapped (or gone, with `destroyed`): Live is
    /// told it closed, once, whichever comes first.
    fn unmapped_x11(&mut self, x: &X11Surface, destroyed: bool) {
        let Some(index) = self.x11_index(x) else {
            return;
        };
        self.close_window(index);
        let surface = self.windows[index].surface.take();
        if let Some(kept) = surface.and_then(|surface| self.unpaired.remove(&surface.id())) {
            kept.drop_now();
        }
        if destroyed {
            self.remove_window(index);
            self.update_keyboard_focus();
        }
        self.update_constraint();
    }
}

impl XWaylandShellHandler for ServerState {
    fn xwayland_shell_state(&mut self) -> &mut XWaylandShellState {
        &mut self.xwayland_shell
    }

    fn surface_associated(&mut self, _xwm: XwmId, surface: WlSurface, window: X11Surface) {
        if let Some(index) = self.x11_index(&window) {
            self.associate(index, surface);
        }
    }
}

impl XwmHandler for ServerState {
    #[allow(clippy::expect_used)]
    fn xwm_state(&mut self, xwm: XwmId) -> &mut X11Wm {
        // Smithay asks from a window manager's own events: the manager
        // exists from before its first event and is kept until its last
        // (see `Keeper::retire`).
        self.xwayland
            .wm_for(xwm)
            .expect("an X11 window manager lives until its last event")
    }

    fn new_window(&mut self, _xwm: XwmId, window: X11Surface) {
        self.new_x11(window, false);
    }

    fn new_override_redirect_window(&mut self, _xwm: XwmId, window: X11Surface) {
        self.new_x11(window, true);
    }

    fn map_window_request(&mut self, _xwm: XwmId, window: X11Surface) {
        // A map request is never an override-redirect window's.
        match self.x11_index(&window) {
            Some(index) => self.windows[index].overlay = false,
            None => self.new_x11(window.clone(), false),
        }
        self.read_initial_state(&window);
        let geometry = window.geometry();
        let done = window
            .set_mapped(true)
            .map_err(|e| e.to_string())
            .and_then(|()| window.configure(geometry).map_err(|e| e.to_string()));
        if let Err(e) = done {
            tracing::debug!("floor server: cannot map an X11 window: {e}");
        }
    }

    fn mapped_override_redirect_window(&mut self, _xwm: XwmId, window: X11Surface) {
        match self.x11_index(&window) {
            Some(index) => self.windows[index].overlay = true,
            None => self.new_x11(window, true),
        }
    }

    fn unmapped_window(&mut self, _xwm: XwmId, window: X11Surface) {
        self.unmapped_x11(&window, false);
    }

    fn destroyed_window(&mut self, _xwm: XwmId, window: X11Surface) {
        self.unmapped_x11(&window, true);
    }

    fn configure_request(
        &mut self,
        _xwm: XwmId,
        window: X11Surface,
        x: Option<i32>,
        y: Option<i32>,
        w: Option<u32>,
        h: Option<u32>,
        _reorder: Option<Reorder>,
    ) {
        let Some(index) = self.x11_index(&window) else {
            return;
        };
        let win = &self.windows[index];
        if win.overlay {
            return;
        }
        let g = window.geometry();
        let size = (
            w.map_or(g.size.w, clamp_size),
            h.map_or(g.size.h, clamp_size),
        );
        if !win.mapped {
            // Before it opens it chooses its place and size; Live places
            // it once it is open.
            let loc = (x.unwrap_or(g.loc.x), y.unwrap_or(g.loc.y));
            let rect = Rectangle::new(loc.into(), size.into());
            if let Err(e) = window.configure(rect) {
                tracing::debug!("floor server: cannot configure an X11 window: {e}");
            }
            self.windows[index].position = loc;
            return;
        }
        // Open: Live decides. It keeps what it has (Smithay tells it so
        // after this), and Live hears what it would like.
        if size != (g.size.w, g.size.h) {
            self.out.send(FromFloor::AskSize {
                window: win.id,
                size: (size.0.unsigned_abs(), size.1.unsigned_abs()),
            });
        }
    }

    fn configure_notify(
        &mut self,
        _xwm: XwmId,
        window: X11Surface,
        _geometry: Rectangle<i32, Logical>,
        _above: Option<X11Window>,
    ) {
        // An overlay moves or changes size by itself.
        if let Some(index) = self.x11_index(&window)
            && self.windows[index].overlay
            && self.windows[index].mapped
        {
            self.tell_overlay(index, (1, 1));
        }
    }

    fn property_notify(&mut self, _xwm: XwmId, window: X11Surface, property: WmWindowProperty) {
        let Some(w) = self
            .x11_index(&window)
            .map(|i| &self.windows[i])
            .filter(|w| w.mapped && !w.overlay)
        else {
            return;
        };
        let id = w.id;
        match property {
            WmWindowProperty::Title => self.out.send(FromFloor::Retitled {
                window: id,
                title: window.title(),
            }),
            WmWindowProperty::Class => self.out.send(FromFloor::AppId {
                window: id,
                app_id: window.class(),
            }),
            WmWindowProperty::Hints if window.hints().is_some_and(|h| h.urgent) => {
                self.out.send(FromFloor::Attention(id));
            }
            _ => {}
        }
    }

    fn fullscreen_request(&mut self, _xwm: XwmId, window: X11Surface) {
        self.ask_fullscreen(&Shell::X11(window), true);
    }

    fn unfullscreen_request(&mut self, _xwm: XwmId, window: X11Surface) {
        self.ask_fullscreen(&Shell::X11(window), false);
    }

    fn minimize_request(&mut self, _xwm: XwmId, window: X11Surface) {
        self.ask_minimized(&Shell::X11(window), true);
    }

    fn unminimize_request(&mut self, _xwm: XwmId, window: X11Surface) {
        self.ask_minimized(&Shell::X11(window), false);
    }

    fn resize_request(
        &mut self,
        _xwm: XwmId,
        _window: X11Surface,
        _button: u32,
        _resize_edge: ResizeEdge,
    ) {
        // Interactive moves and resizes asked by a client are not taken
        // (as for Wayland windows): Live's frame does them.
    }

    fn move_request(&mut self, _xwm: XwmId, _window: X11Surface, _button: u32) {}

    fn disconnected(&mut self, xwm: XwmId) {
        // XWayland is gone: it is buried at the end of the turn, its
        // windows close as any gone client's do, and Live hears whether a
        // new one comes. An ended server's manager just goes.
        if self.xwayland.source_closed(xwm) {
            self.xwayland_died(XwaylandExit::Exited);
        }
    }
}

impl Data {
    /// The state, for the running server's window manager: an ended
    /// server's late events reach nothing (see `Keeper::retire`).
    fn running(&mut self, xwm: XwmId) -> Option<&mut ServerState> {
        self.state.xwayland.serves(xwm).then_some(&mut self.state)
    }
}

// The loop's data runs the X11 window manager's events (Smithay's
// `X11Wm` takes the loop's data type): every call goes to the state
// through `Data::running`.
impl XWaylandShellHandler for Data {
    fn xwayland_shell_state(&mut self) -> &mut XWaylandShellState {
        self.state.xwayland_shell_state()
    }

    fn surface_associated(&mut self, xwm: XwmId, surface: WlSurface, window: X11Surface) {
        if let Some(state) = self.running(xwm) {
            state.surface_associated(xwm, surface, window);
        }
    }
}

impl XwmHandler for Data {
    fn xwm_state(&mut self, xwm: XwmId) -> &mut X11Wm {
        self.state.xwm_state(xwm)
    }
    fn new_window(&mut self, xwm: XwmId, window: X11Surface) {
        if let Some(state) = self.running(xwm) {
            state.new_window(xwm, window);
        }
    }
    fn new_override_redirect_window(&mut self, xwm: XwmId, window: X11Surface) {
        if let Some(state) = self.running(xwm) {
            state.new_override_redirect_window(xwm, window);
        }
    }
    fn map_window_request(&mut self, xwm: XwmId, window: X11Surface) {
        if let Some(state) = self.running(xwm) {
            state.map_window_request(xwm, window);
        }
    }
    fn map_window_notify(&mut self, xwm: XwmId, window: X11Surface) {
        if let Some(state) = self.running(xwm) {
            state.map_window_notify(xwm, window);
        }
    }
    fn mapped_override_redirect_window(&mut self, xwm: XwmId, window: X11Surface) {
        if let Some(state) = self.running(xwm) {
            state.mapped_override_redirect_window(xwm, window);
        }
    }
    fn unmapped_window(&mut self, xwm: XwmId, window: X11Surface) {
        if let Some(state) = self.running(xwm) {
            state.unmapped_window(xwm, window);
        }
    }
    fn destroyed_window(&mut self, xwm: XwmId, window: X11Surface) {
        if let Some(state) = self.running(xwm) {
            state.destroyed_window(xwm, window);
        }
    }
    fn configure_request(
        &mut self,
        xwm: XwmId,
        window: X11Surface,
        x: Option<i32>,
        y: Option<i32>,
        w: Option<u32>,
        h: Option<u32>,
        reorder: Option<Reorder>,
    ) {
        if let Some(state) = self.running(xwm) {
            state.configure_request(xwm, window, x, y, w, h, reorder);
        }
    }
    fn configure_notify(
        &mut self,
        xwm: XwmId,
        window: X11Surface,
        geometry: Rectangle<i32, Logical>,
        above: Option<X11Window>,
    ) {
        if let Some(state) = self.running(xwm) {
            state.configure_notify(xwm, window, geometry, above);
        }
    }
    fn property_notify(&mut self, xwm: XwmId, window: X11Surface, property: WmWindowProperty) {
        if let Some(state) = self.running(xwm) {
            state.property_notify(xwm, window, property);
        }
    }
    fn maximize_request(&mut self, xwm: XwmId, window: X11Surface) {
        if let Some(state) = self.running(xwm) {
            state.maximize_request(xwm, window);
        }
    }
    fn unmaximize_request(&mut self, xwm: XwmId, window: X11Surface) {
        if let Some(state) = self.running(xwm) {
            state.unmaximize_request(xwm, window);
        }
    }
    fn fullscreen_request(&mut self, xwm: XwmId, window: X11Surface) {
        if let Some(state) = self.running(xwm) {
            state.fullscreen_request(xwm, window);
        }
    }
    fn unfullscreen_request(&mut self, xwm: XwmId, window: X11Surface) {
        if let Some(state) = self.running(xwm) {
            state.unfullscreen_request(xwm, window);
        }
    }
    fn minimize_request(&mut self, xwm: XwmId, window: X11Surface) {
        if let Some(state) = self.running(xwm) {
            state.minimize_request(xwm, window);
        }
    }
    fn unminimize_request(&mut self, xwm: XwmId, window: X11Surface) {
        if let Some(state) = self.running(xwm) {
            state.unminimize_request(xwm, window);
        }
    }
    fn resize_request(
        &mut self,
        xwm: XwmId,
        window: X11Surface,
        button: u32,
        resize_edge: ResizeEdge,
    ) {
        if let Some(state) = self.running(xwm) {
            state.resize_request(xwm, window, button, resize_edge);
        }
    }
    fn move_request(&mut self, xwm: XwmId, window: X11Surface, button: u32) {
        if let Some(state) = self.running(xwm) {
            state.move_request(xwm, window, button);
        }
    }
    fn allow_selection_access(&mut self, xwm: XwmId, selection: SelectionTarget) -> bool {
        self.running(xwm)
            .is_some_and(|state| state.allow_selection_access(xwm, selection))
    }
    fn send_selection(
        &mut self,
        xwm: XwmId,
        selection: SelectionTarget,
        mime_type: String,
        fd: std::os::fd::OwnedFd,
    ) {
        // Never asked: selection access is refused (no clipboard between
        // X11 and Wayland apps yet); the fd closes.
        let _ = (xwm, selection, mime_type, fd);
    }
    fn new_selection(&mut self, xwm: XwmId, selection: SelectionTarget, mime_types: Vec<String>) {
        if let Some(state) = self.running(xwm) {
            state.new_selection(xwm, selection, mime_types);
        }
    }
    fn cleared_selection(&mut self, xwm: XwmId, selection: SelectionTarget) {
        if let Some(state) = self.running(xwm) {
            state.cleared_selection(xwm, selection);
        }
    }
    fn randr_primary_output_change(&mut self, xwm: XwmId, output_name: Option<String>) {
        if let Some(state) = self.running(xwm) {
            state.randr_primary_output_change(xwm, output_name);
        }
    }
    fn disconnected(&mut self, xwm: XwmId) {
        self.state.disconnected(xwm);
    }
}
