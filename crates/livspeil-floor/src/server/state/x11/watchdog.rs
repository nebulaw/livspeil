// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The Floor's thread never waits long on its X server (A78).
//!
//! Smithay's window manager asks XWayland and waits for the answer on the
//! Floor's thread, with no time limit. An XWayland that is stopped, or
//! held by an X11 app's server grab, answers nobody, and the whole desktop
//! froze with it. The Floor's own requests have a limit
//! ([`super::deadline`]); Smithay's cannot be given one. A watchdog thread
//! looks at how long the Floor's current turn has run ([`Turns`]); when it
//! has run half the reply limit, it asks the X server itself, on its own
//! connection with the limit. No answer in time: the server is cut off
//! ([`Cutoff`]), which ends every wait on it at once, and it is buried and
//! started again as any dead server. A server that does not answer while
//! the Floor does not wait on it (a debugger's stop, a grab with no window
//! manager work) is left alone: only its X11 apps wait.

use std::os::fd::OwnedFd;
use std::os::unix::net::UnixStream;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, Instant};

use rustix::process::{Signal, pidfd_send_signal};
use smithay::reexports::calloop::{
    self, EventIterator, EventSource, Poll, PostAction, Readiness, Token, TokenFactory,
};
use x11rb::protocol::xproto::ConnectionExt as _;

use super::deadline;

/// When the Floor's current turn began, if it is in one.
#[derive(Debug)]
pub(in crate::server::state) struct Turns {
    base: Instant,
    /// Nanoseconds from `base` to the start of the turn, plus one; zero
    /// while the loop sleeps.
    since: AtomicU64,
}

impl Turns {
    fn new() -> Self {
        Turns {
            base: Instant::now(),
            since: AtomicU64::new(0),
        }
    }

    fn mark(&self, busy: bool) {
        let since = if busy {
            u64::try_from(self.base.elapsed().as_nanos())
                .unwrap_or(u64::MAX - 1)
                .saturating_add(1)
        } else {
            0
        };
        self.since.store(since, Ordering::Release);
    }

    /// The current turn (`None` while the loop sleeps) and how long it
    /// has run.
    fn current(&self) -> Option<(u64, Duration)> {
        match self.since.load(Ordering::Acquire) {
            0 => None,
            since => {
                let ran = self
                    .base
                    .elapsed()
                    .saturating_sub(Duration::from_nanos(since - 1));
                Some((since, ran))
            }
        }
    }
}

/// A loop source with no events: it marks each turn's start (after the
/// poll) and end (before the next poll) in [`Turns`].
#[derive(Debug)]
pub(in crate::server::state) struct TurnClock(Arc<Turns>);

impl TurnClock {
    /// The clock, and what it marks.
    pub(in crate::server::state) fn new() -> (Self, Arc<Turns>) {
        let turns = Arc::new(Turns::new());
        (TurnClock(turns.clone()), turns)
    }
}

impl EventSource for TurnClock {
    type Event = ();
    type Metadata = ();
    type Ret = ();
    type Error = std::io::Error;

    const NEEDS_EXTRA_LIFECYCLE_EVENTS: bool = true;

    fn process_events<F>(&mut self, _: Readiness, _: Token, _: F) -> Result<PostAction, Self::Error>
    where
        F: FnMut((), &mut ()),
    {
        Ok(PostAction::Continue)
    }

    fn register(&mut self, _: &mut Poll, _: &mut TokenFactory) -> calloop::Result<()> {
        Ok(())
    }

    fn reregister(&mut self, _: &mut Poll, _: &mut TokenFactory) -> calloop::Result<()> {
        Ok(())
    }

    fn unregister(&mut self, _: &mut Poll) -> calloop::Result<()> {
        Ok(())
    }

    fn before_sleep(&mut self) -> calloop::Result<Option<(Readiness, Token)>> {
        self.0.mark(false);
        Ok(None)
    }

    fn before_handle_events(&mut self, _: EventIterator<'_>) {
        self.0.mark(true);
    }
}

/// What cuts the Floor off an X server that does not answer: the server's
/// process, and the window manager's socket. Either thread may use it.
#[derive(Debug)]
pub(in crate::server::state) struct Cutoff {
    /// The XWayland process; `None` when it could not be found.
    process: Option<OwnedFd>,
    /// The window manager's connection (a duplicate of its descriptor).
    wm: UnixStream,
    fired: AtomicBool,
}

impl Cutoff {
    pub(in crate::server::state) fn new(process: Option<OwnedFd>, wm: UnixStream) -> Self {
        Cutoff {
            process,
            wm,
            fired: AtomicBool::new(false),
        }
    }

    /// Cut the server off: every wait on the window manager's connection
    /// ends at once (the connection is shut down), and the process is
    /// killed (a stopped process too). Its death is then seen and buried as
    /// any other.
    pub(in crate::server::state) fn fire(&self) {
        if self.fired.swap(true, Ordering::AcqRel) {
            return;
        }
        tracing::error!("floor server: XWayland does not answer; stopping it");
        self.disconnect();
        self.kill();
    }

    /// Shut down the window manager's connection: its waits end, and its
    /// event source delivers its last event.
    pub(in crate::server::state) fn disconnect(&self) {
        let _ = self.wm.shutdown(std::net::Shutdown::Both);
    }

    /// Kill the process, if it still runs. The descriptor names the
    /// process itself, so a reused number is never signalled.
    pub(in crate::server::state) fn kill(&self) {
        if let Some(process) = &self.process {
            let _ = pidfd_send_signal(process, Signal::KILL);
        }
    }

    /// Whether it can kill the process itself (a descriptor was opened).
    pub(in crate::server::state) fn has_process(&self) -> bool {
        self.process.is_some()
    }

    /// Whether the server was cut off.
    pub(in crate::server::state) fn fired(&self) -> bool {
        self.fired.load(Ordering::Acquire)
    }
}

/// The watchdog of one X server; dropping it stops its thread at its next
/// look (it never blocks the Floor).
#[derive(Debug)]
pub(in crate::server::state) struct Watchdog {
    _stop: mpsc::Sender<()>,
}

impl Watchdog {
    /// Watch the server on `display`: `limit` is the longest the Floor
    /// waits for an answer from it. The watchdog's connection is made
    /// here, on the Floor's thread, before the server is announced: a
    /// server stopped right after it is announced is still watched.
    pub(in crate::server::state) fn start(
        display: u32,
        limit: Duration,
        turns: Arc<Turns>,
        cutoff: Arc<Cutoff>,
    ) -> Result<Self, WatchdogError> {
        let conn = deadline::connect(display, limit).map_err(WatchdogError::Connect)?;
        let (stop, stopped) = mpsc::channel();
        std::thread::Builder::new()
            .name(format!("floor-x11-watchdog-{display}"))
            .spawn(move || watch(&conn, limit, &turns, &cutoff, &stopped))
            .map_err(WatchdogError::Thread)?;
        Ok(Watchdog { _stop: stop })
    }
}

/// Why a server has no watchdog.
#[derive(Debug)]
pub(in crate::server::state) enum WatchdogError {
    Connect(x11rb::errors::ConnectError),
    Thread(std::io::Error),
}

impl std::fmt::Display for WatchdogError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            WatchdogError::Connect(e) => write!(f, "cannot connect: {e}"),
            WatchdogError::Thread(e) => write!(f, "no thread: {e}"),
        }
    }
}

fn watch(
    conn: &deadline::Timed,
    limit: Duration,
    turns: &Turns,
    cutoff: &Cutoff,
    stopped: &mpsc::Receiver<()>,
) {
    let look = (limit / 2).max(Duration::from_millis(1));
    loop {
        match stopped.recv_timeout(look) {
            Err(RecvTimeoutError::Timeout) => {}
            Ok(()) | Err(RecvTimeoutError::Disconnected) => return,
        }
        let turn = match turns.current() {
            Some((turn, ran)) if ran >= look => turn,
            _ => continue,
        };
        // The Floor is in a long turn: does the server answer?
        let answer = conn
            .get_input_focus()
            .map_err(x11rb::errors::ReplyError::from)
            .and_then(x11rb::cookie::Cookie::reply);
        match answer {
            Ok(_) => {}
            // Only if the Floor is still in that turn: one that ended
            // while the question waited was not held by this server.
            Err(e) if deadline::timed_out(&e) => {
                if turns.current().is_some_and(|(now, _)| now == turn) {
                    cutoff.fire();
                    return;
                }
            }
            // Gone: its death is seen by the window manager.
            Err(_) => return,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_turn_is_timed_from_its_start_and_a_sleeping_loop_is_in_none() {
        let turns = Turns::new();
        assert_eq!(turns.current(), None);
        turns.mark(true);
        std::thread::sleep(Duration::from_millis(5));
        let (turn, ran) = turns.current().expect("in a turn");
        assert!(ran >= Duration::from_millis(5));
        turns.mark(false);
        assert_eq!(turns.current(), None);
        turns.mark(true);
        assert_ne!(turns.current().map(|(next, _)| next), Some(turn));
    }
}
