// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! XWayland's life in a session (A78): one owner, one state. Whether it
//! runs, its process, display and window manager are recorded here and
//! nowhere else; every change of state goes through this module.

use std::os::unix::net::UnixStream;

use smithay::{
    reexports::wayland_server::{Client, backend::ClientId},
    xwayland::{X11Wm, XWaylandEvent},
};

use super::super::super::bounded_server_diagnostic;
use super::reader::Reader;
use super::{ClientKey, Data, FromFloor, ServerState};
use super::{spawn, stop_private_xwayland};

/// XWayland's life in this session.
#[derive(Debug, Default)]
pub(in crate::server::state) enum Life {
    /// Live has not asked for it.
    #[default]
    Off,
    /// Its process runs; it has not said it is ready.
    Starting(Xwayland),
    /// Ready: the Floor is its window manager.
    Running(Xwayland),
    /// It failed or stopped, and is not started again: why.
    Down(String),
}

impl Life {
    /// The server, starting or running.
    pub(in crate::server::state) fn server(&self) -> Option<&Xwayland> {
        match self {
            Life::Starting(x) | Life::Running(x) => Some(x),
            Life::Off | Life::Down(_) => None,
        }
    }

    /// The window manager, once it runs.
    pub(in crate::server::state) fn wm_mut(&mut self) -> Option<&mut X11Wm> {
        match self {
            Life::Running(x) => x.wm.as_mut(),
            _ => None,
        }
    }

    /// The Floor's own connection, once it runs and could be made.
    pub(in crate::server::state) fn reader(&self) -> Option<&Reader> {
        match self {
            Life::Running(x) => x.reader.as_ref(),
            _ => None,
        }
    }

    /// Its client key: every X11 window is its.
    pub(in crate::server::state) fn key(&self) -> Option<ClientKey> {
        self.server().map(|x| x.key)
    }

    /// Its Wayland client.
    pub(in crate::server::state) fn client_id(&self) -> Option<ClientId> {
        self.server().map(|x| x.client.id())
    }

    /// Its private display number.
    pub(in crate::server::state) fn display(&self) -> Option<u32> {
        self.server().map(|x| x.display)
    }

    /// What the Floor report says of it.
    pub(in crate::server::state) fn describe(&self) -> String {
        match self {
            Life::Off => "not started".to_owned(),
            Life::Starting(x) => format!("starting on display :{}", x.display),
            Life::Running(x) => format!("display :{}, client {}", x.display, x.key.0),
            Life::Down(why) => format!("failed or stopped: {why}"),
        }
    }
}

/// XWayland, once started.
#[derive(Debug)]
pub(in crate::server::state) struct Xwayland {
    /// The private X display and its lock-owned process.
    display: u32,
    /// Its client key: every X11 window is its.
    key: ClientKey,
    /// The window manager, once XWayland is ready.
    ///
    /// This field deliberately precedes `client`: Rust drops fields in
    /// declaration order, and the WM must release its X11 connection before
    /// the Wayland client is disconnected. Reversing this order can leave
    /// XWayland alive while the Floor server is shutting down.
    wm: Option<X11Wm>,
    /// The Floor's own connection, once XWayland is ready: a window's
    /// initial state and its app. Dropped before the client, as the WM.
    reader: Option<Reader>,
    /// Its Wayland client. Dropped after the WM above.
    client: Client,
}

impl ServerState {
    /// Start XWayland (once); Live is told how it went.
    pub(in crate::server::state) fn start_xwayland(&mut self) {
        if !matches!(self.xwayland, Life::Off) {
            return;
        }
        let key = ClientKey(self.next_client);
        self.next_client += 1;
        let (xwayland, client) = match spawn(&self.dh, key) {
            Ok(started) => started,
            Err(e) => {
                let reason = bounded_server_diagnostic(format!("Xwayland: {e}"));
                tracing::warn!(reason = %reason, "floor server: no X11");
                self.xwayland = Life::Down(reason.clone());
                self.out.send(FromFloor::Xwayland(Err(reason)));
                return;
            }
        };
        let display = xwayland.display_number();
        let inserted =
            self.handle
                .insert_source(xwayland, |event, (), data: &mut Data| match event {
                    XWaylandEvent::Ready {
                        x11_socket,
                        display_number,
                    } => data.state.xwayland_ready(x11_socket, display_number),
                    XWaylandEvent::Error => data
                        .state
                        .xwayland_failed("Xwayland stopped while starting".to_owned()),
                });
        if let Err(e) = inserted {
            let reason = bounded_server_diagnostic(format!("Xwayland source: {e}"));
            self.xwayland = Life::Down(reason.clone());
            self.out.send(FromFloor::Xwayland(Err(reason)));
            stop_private_xwayland(display);
            return;
        }
        self.xwayland = Life::Starting(Xwayland {
            display,
            key,
            client,
            wm: None,
            reader: None,
        });
    }

    /// XWayland is ready: become its window manager and tell Live.
    fn xwayland_ready(&mut self, socket: UnixStream, number: u32) {
        let Life::Starting(x) = &self.xwayland else {
            return;
        };
        match X11Wm::start_wm(self.handle.clone(), socket, x.client.clone()) {
            Ok(wm) => {
                // Without it X11 windows still open, as before A34: none
                // starts fullscreen, and only XWayland's first takes the
                // focus.
                let reader = Reader::connect(number)
                    .inspect_err(|e| {
                        tracing::warn!("floor server: X11 window states not read: {e}");
                    })
                    .ok();
                if let Life::Starting(mut x) = std::mem::take(&mut self.xwayland) {
                    x.wm = Some(wm);
                    x.reader = reader;
                    self.xwayland = Life::Running(x);
                }
                tracing::info!("floor server: X11 on DISPLAY=:{number}");
                self.out.send(FromFloor::Xwayland(Ok(number)));
            }
            Err(e) => self.xwayland_failed(format!("X11 window manager: {e}")),
        }
    }

    fn xwayland_failed(&mut self, why: String) {
        let why = bounded_server_diagnostic(why);
        tracing::warn!("floor server: no X11 ({why})");
        if let Life::Starting(x) | Life::Running(x) =
            std::mem::replace(&mut self.xwayland, Life::Down(why.clone()))
        {
            let display = x.display;
            x.client.kill(
                &self.dh,
                smithay::reexports::wayland_server::backend::protocol::ProtocolError {
                    code: 0,
                    object_id: 1,
                    object_interface: "wl_display".to_owned(),
                    message: why.clone(),
                },
            );
            stop_private_xwayland(display);
        }
        self.out.send(FromFloor::Xwayland(Err(why)));
    }
}
