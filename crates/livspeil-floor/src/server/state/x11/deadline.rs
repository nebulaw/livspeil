// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The Floor's own X11 connections wait a bounded time (A78). An X server
//! that does not answer (stopped, or held by another client's grab) makes
//! a wait end with [`std::io::ErrorKind::TimedOut`] instead of freezing
//! the thread that waits.

use std::io::{IoSlice, Result};
use std::os::unix::net::UnixStream;
use std::time::Duration;

use rustix::event::{PollFd, PollFlags, Timespec, poll};
use x11rb::errors::{ConnectError, ConnectionError, ReplyError};
use x11rb::rust_connection::{DefaultStream, PollMode, RustConnection, Stream};
use x11rb::utils::RawFdContainer;

/// A connection to the X server whose waits are bounded.
pub(in crate::server::state) type Timed = RustConnection<DeadlineStream>;

/// The stream of a [`Timed`] connection: x11rb's own, with a time limit on
/// each wait for the socket.
#[derive(Debug)]
pub(in crate::server::state) struct DeadlineStream {
    inner: DefaultStream,
    limit: Duration,
}

impl Stream for DeadlineStream {
    fn poll(&self, mode: PollMode) -> Result<()> {
        let mut flags = PollFlags::empty();
        if mode.readable() {
            flags |= PollFlags::IN;
        }
        if mode.writable() {
            flags |= PollFlags::OUT;
        }
        let timeout = Timespec {
            tv_sec: i64::try_from(self.limit.as_secs()).unwrap_or(i64::MAX),
            tv_nsec: i64::from(self.limit.subsec_nanos()),
        };
        loop {
            let mut fds = [PollFd::new(&self.inner, flags)];
            match poll(&mut fds, Some(&timeout)) {
                Ok(0) => return Err(std::io::ErrorKind::TimedOut.into()),
                // Errors and hang-ups show when the socket is read.
                Ok(_) => return Ok(()),
                Err(rustix::io::Errno::INTR) => {}
                Err(e) => return Err(e.into()),
            }
        }
    }

    fn read(&self, buf: &mut [u8], fd_storage: &mut Vec<RawFdContainer>) -> Result<usize> {
        self.inner.read(buf, fd_storage)
    }

    fn write(&self, buf: &[u8], fds: &mut Vec<RawFdContainer>) -> Result<usize> {
        self.inner.write(buf, fds)
    }

    fn write_vectored(&self, bufs: &[IoSlice<'_>], fds: &mut Vec<RawFdContainer>) -> Result<usize> {
        self.inner.write_vectored(bufs, fds)
    }
}

/// Connect to the Floor's own X server on display `display` (never to
/// `DISPLAY`), waiting at most `limit` for each answer, the setup too.
pub(in crate::server::state) fn connect(
    display: u32,
    limit: Duration,
) -> std::result::Result<Timed, ConnectError> {
    let socket = open(display)?;
    let (inner, _) = DefaultStream::from_unix_stream(socket)?;
    // XWayland is started without an authorization file: its local
    // clients need none.
    RustConnection::connect_to_stream(DeadlineStream { inner, limit }, 0)
}

/// The display's socket: the abstract one first, as Xlib does, then the
/// one in `/tmp/.X11-unix`.
fn open(display: u32) -> Result<UnixStream> {
    use std::os::linux::net::SocketAddrExt as _;
    let path = format!("/tmp/.X11-unix/X{display}");
    let abstract_socket = std::os::unix::net::SocketAddr::from_abstract_name(path.as_bytes())
        .and_then(|address| UnixStream::connect_addr(&address));
    abstract_socket.or_else(|_| UnixStream::connect(&path))
}

/// Whether a request failed because the server did not answer in time.
pub(in crate::server::state) fn timed_out(error: &ReplyError) -> bool {
    matches!(
        error,
        ReplyError::ConnectionError(ConnectionError::IoError(e))
            if e.kind() == std::io::ErrorKind::TimedOut
    )
}
