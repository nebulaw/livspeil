// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The Floor's own X11 connection to its XWayland (A34): it reads what
//! Smithay's window manager leaves to the window manager's owner.
//!
//! EWMH lets a client set `_NET_WM_STATE` before it maps a window, as the
//! state it starts in (`feh -F`, mpv, SDL and Wine games start fullscreen
//! this way). Smithay keeps its own copy of the state and never reads the
//! client's, and its connection is private, so the Floor reads it here,
//! once a window maps. It also tells which X11 client (app) a window is
//! of: XWayland is one Wayland client for every X11 app, and the desktop
//! needs to know an app's first window from its others.
//!
//! The connection goes to the Floor's own display by number, never to
//! `DISPLAY`. Its requests are synchronous on the Floor's thread, as
//! Smithay's window manager's are: XWayland answers them without waiting
//! for the compositor. Each waits a bounded time (A78): a server that does
//! not answer in time is [`Unresponsive`], and the Floor stops it.

use std::fmt;
use std::time::Duration;

use x11rb::connection::Connection as _;
use x11rb::errors::{ConnectError, ConnectionError, ReplyError};
use x11rb::protocol::res::{ClientIdMask, ClientIdSpec, ConnectionExt as _};
use x11rb::protocol::xproto::{Atom, AtomEnum, ConnectionExt as _, Window};

use super::deadline::{self, Timed};

/// At most this many atoms of a window's `_NET_WM_STATE` are read: EWMH
/// defines thirteen states, so a longer list is a client's mistake.
const STATE_ATOMS: u32 = 32;

/// What a window asked for before it was mapped.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::server::state) struct Initial {
    /// `_NET_WM_STATE_FULLSCREEN`.
    pub(in crate::server::state) fullscreen: bool,
}

/// An X11 app: the resource base of its client's ids, which every window
/// it creates shares. The X server gives each connection its own base and
/// a client can make ids only from its own, so an app cannot take another's
/// (as it could with `_NET_WM_PID` or `WM_CLASS`, which it sets itself).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(in crate::server::state) struct App(u32);

impl fmt::Display for App {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:#010x}", self.0)
    }
}

/// Why the connection could not be made.
#[derive(Debug)]
pub(in crate::server::state) enum ReaderError {
    /// The display did not take the connection.
    Connect(ConnectError),
    /// A request at setup failed.
    Request(ReplyError),
}

impl fmt::Display for ReaderError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ReaderError::Connect(e) => write!(f, "cannot connect: {e}"),
            ReaderError::Request(e) => write!(f, "setup request failed: {e}"),
        }
    }
}

impl From<ConnectionError> for ReaderError {
    fn from(e: ConnectionError) -> Self {
        ReaderError::Request(ReplyError::ConnectionError(e))
    }
}

impl From<ReplyError> for ReaderError {
    fn from(e: ReplyError) -> Self {
        ReaderError::Request(e)
    }
}

/// The X server did not answer in time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::server::state) struct Unresponsive;

/// The Floor's connection to its XWayland, and the atoms it reads.
pub(in crate::server::state) struct Reader {
    conn: Timed,
    /// The server's split of an id into client and resource (the same
    /// for every client of a server).
    resource_mask: u32,
    net_wm_state: Atom,
    fullscreen: Atom,
}

impl fmt::Debug for Reader {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Reader")
            .field("resource_mask", &self.resource_mask)
            .finish_non_exhaustive()
    }
}

impl Reader {
    /// Connect to the Floor's XWayland on display `display`, waiting at
    /// most `limit` for each answer.
    pub(in crate::server::state) fn connect(
        display: u32,
        limit: Duration,
    ) -> Result<Reader, ReaderError> {
        let conn = deadline::connect(display, limit).map_err(ReaderError::Connect)?;
        let resource_mask = conn.setup().resource_id_mask;
        let atom = |name: &[u8]| -> Result<Atom, ReaderError> {
            Ok(conn.intern_atom(false, name)?.reply()?.atom)
        };
        let net_wm_state = atom(b"_NET_WM_STATE")?;
        let fullscreen = atom(b"_NET_WM_STATE_FULLSCREEN")?;
        Ok(Reader {
            conn,
            resource_mask,
            net_wm_state,
            fullscreen,
        })
    }

    /// What `window` asked for before it was mapped. A window that is gone,
    /// a property of the wrong type or a failed request reads as nothing
    /// asked: the window opens as any other. A server that does not answer
    /// in time is [`Unresponsive`].
    pub(in crate::server::state) fn initial(
        &self,
        window: Window,
    ) -> Result<Initial, Unresponsive> {
        let reply = self
            .conn
            .get_property(
                false,
                window,
                self.net_wm_state,
                AtomEnum::ATOM,
                0,
                STATE_ATOMS,
            )
            .map_err(ReplyError::from)
            .and_then(x11rb::cookie::Cookie::reply);
        let fullscreen = match reply {
            Ok(reply) => reply
                .value32()
                .is_some_and(|mut atoms| atoms.any(|atom| atom == self.fullscreen)),
            Err(e) if deadline::timed_out(&e) => return Err(Unresponsive),
            Err(e) => {
                tracing::debug!(
                    window,
                    "floor server: cannot read an X11 window's state: {e}"
                );
                false
            }
        };
        Ok(Initial { fullscreen })
    }

    /// The process whose connection made `window` (the X-Resource
    /// extension: the kernel names it to the X server, not the app); 0 if the
    /// server does not know, as for a window gone since.
    pub(in crate::server::state) fn process(&self, window: Window) -> Result<u32, Unresponsive> {
        let asked = ClientIdSpec {
            client: window,
            mask: ClientIdMask::LOCAL_CLIENT_PID,
        };
        let reply = self
            .conn
            .res_query_client_ids(&[asked])
            .map_err(ReplyError::from)
            .and_then(x11rb::cookie::Cookie::reply);
        match reply {
            Ok(reply) => {
                let first = reply.ids.first().and_then(|id| id.value.first());
                Ok(first.copied().unwrap_or(0))
            }
            Err(e) if deadline::timed_out(&e) => Err(Unresponsive),
            Err(e) => {
                tracing::debug!(window, "floor server: no process of an X11 window: {e}");
                Ok(0)
            }
        }
    }

    /// The app `window` is of.
    pub(in crate::server::state) fn app(&self, window: Window) -> App {
        App(window & !self.resource_mask)
    }
}
