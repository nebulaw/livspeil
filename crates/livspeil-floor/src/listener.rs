// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The Wayland socket apps connect to, as an event-loop source that never
//! ends the loop (A75).
//!
//! Smithay's `ListeningSocketSource` returns `accept`'s error from
//! `process_events`, and calloop ends `run` with it: one app connecting
//! while the process is out of descriptors (`EMFILE`, `ENFILE`) or memory
//! (`ENOBUFS`, `ENOMEM`) ended the whole session. Here an error that is not
//! one connection's own stops listening for a while instead: the source
//! disables itself and a one-shot timer enables it again, 50 ms later at
//! first, doubling to 1 s while the error lasts. The connection waits in
//! the socket's backlog meanwhile and gets in once descriptors are free.
//!
//! A timer rather than the reserve-descriptor trick (close a spare, accept,
//! close the connection, reopen the spare): the session has several
//! threads, so the freed slot can be taken before `accept` gets it; the
//! trick does nothing for `ENFILE` or memory; and it turns away an app that
//! a moment later could have been let in. A calloop timer needs no
//! descriptor of its own, so it can be armed while there are none.

use std::{
    cell::Cell,
    ffi::OsStr,
    io,
    os::unix::net::UnixStream,
    rc::Rc,
    time::{Duration, Instant},
};

use smithay::reexports::{
    calloop::{
        self, Interest, LoopHandle, Mode, PostAction, RegistrationToken,
        generic::Generic,
        timer::{TimeoutAction, Timer},
    },
    wayland_server::{BindError, ListeningSocket},
};

/// The first wait after `accept` failed.
const FIRST_WAIT: Duration = Duration::from_millis(50);
/// The longest wait while `accept` goes on failing.
const LONGEST_WAIT: Duration = Duration::from_secs(1);
/// While `accept` goes on failing, one log line at most this often.
const LOG_EVERY: Duration = Duration::from_secs(10);

/// The bound socket (`$XDG_RUNTIME_DIR/wayland-N`), before it is in a loop.
#[derive(Debug)]
pub struct Listener {
    socket: ListeningSocket,
}

impl Listener {
    /// Bind the first free `wayland-1` to `wayland-32` (not `wayland-0`,
    /// which clients without `WAYLAND_DISPLAY` would take for another
    /// compositor).
    ///
    /// # Errors
    /// When no name is free or the runtime directory is missing.
    pub fn bind() -> Result<Self, BindError> {
        let socket = ListeningSocket::bind_auto("wayland", 1..33)?;
        Ok(Self { socket })
    }

    /// The socket's name, for `WAYLAND_DISPLAY`.
    #[must_use]
    pub fn name(&self) -> String {
        self.socket
            .socket_name()
            .map(OsStr::to_string_lossy)
            .unwrap_or_default()
            .into_owned()
    }

    /// Listen in `handle`'s loop: each connection goes to `on_client`; a
    /// failed `accept` waits and tries again, and never ends the loop.
    ///
    /// # Errors
    /// When the loop cannot take the source.
    pub fn insert<'l, D: 'l>(
        self,
        handle: &LoopHandle<'l, D>,
        mut on_client: impl FnMut(UnixStream, &mut D) + 'l,
    ) -> Result<RegistrationToken, calloop::Error> {
        let own: Rc<Cell<Option<RegistrationToken>>> = Rc::default();
        let mut retry = Retry::default();
        let timers = handle.clone();
        let me = own.clone();
        let token = handle
            .insert_source(
                Generic::new(self.socket, Interest::READ, Mode::Level),
                move |_, socket, data| {
                    loop {
                        match socket.accept() {
                            Ok(Some(stream)) => {
                                retry.recovered(Instant::now());
                                on_client(stream, data);
                            }
                            Ok(None) => {
                                retry.recovered(Instant::now());
                                return Ok(PostAction::Continue);
                            }
                            // That one connection's failure: go on.
                            Err(e) if one_connections(&e) => {}
                            Err(e) => {
                                let wait = retry.failed(Instant::now(), &e);
                                return Ok(wait_then_listen(&timers, me.get(), wait));
                            }
                        }
                    }
                },
            )
            .map_err(|e| e.error)?;
        own.set(Some(token));
        Ok(token)
    }
}

/// Whether `accept`'s error is the failed connection's own, so the next
/// one may be accepted at once.
fn one_connections(e: &io::Error) -> bool {
    matches!(
        e.kind(),
        io::ErrorKind::ConnectionAborted | io::ErrorKind::Interrupted
    )
}

/// Stop listening for `wait`, then listen again: the post action for the
/// listener. Should the timer not go in, the listener keeps listening (a
/// busy loop while the error lasts, but the session goes on).
fn wait_then_listen<'l, D: 'l>(
    handle: &LoopHandle<'l, D>,
    listener: Option<RegistrationToken>,
    wait: Duration,
) -> PostAction {
    let Some(listener) = listener else {
        return PostAction::Continue;
    };
    let again = handle.clone();
    let mut log = Sample::default();
    let armed = handle.insert_source(Timer::from_duration(wait), move |_, (), _| {
        listen_again(again.enable(&listener), &mut log, Instant::now())
    });
    match armed {
        Ok(_) => PostAction::Disable,
        Err(e) => {
            tracing::error!(error = %e.error, "wayland socket: no timer to wait with");
            PostAction::Continue
        }
    }
}

/// What the timer does once it tried to listen again (`enabled`): done, or,
/// when the loop could not take the socket back (`epoll` out of memory,
/// the very pressure waited out), try again in [`LONGEST_WAIT`], never
/// leaving the session without its socket.
fn listen_again<E: std::fmt::Display>(
    enabled: Result<(), E>,
    log: &mut Sample,
    now: Instant,
) -> TimeoutAction {
    match enabled {
        Ok(()) => TimeoutAction::Drop,
        Err(e) => {
            if log.due(now) {
                tracing::error!(error = %e, "wayland socket: cannot listen again, trying later");
            }
            TimeoutAction::ToDuration(LONGEST_WAIT)
        }
    }
}

/// One log line per [`LOG_EVERY`] at most.
#[derive(Debug, Default)]
struct Sample {
    last: Option<Instant>,
}

impl Sample {
    /// Whether a line may be logged at `now`; if so, it counts as logged.
    fn due(&mut self, now: Instant) -> bool {
        let due = self
            .last
            .is_none_or(|last| now.duration_since(last) >= LOG_EVERY);
        if due {
            self.last = Some(now);
        }
        due
    }
}

/// How long to wait after failed accepts, and when to say so.
#[derive(Debug, Default)]
struct Retry {
    outage: Option<Outage>,
    /// Lines logged, for the tests.
    said: u64,
}

/// Accepts failing since `since`. It ends only once accepts have worked
/// for a whole [`LOG_EVERY`], so accepts that flap at the limit keep the
/// long wait and one line per [`LOG_EVERY`].
#[derive(Debug)]
struct Outage {
    since: Instant,
    wait: Duration,
    failures: u64,
    log: Sample,
    working_since: Option<Instant>,
}

impl Retry {
    /// One more failed accept at `now`: the wait before the next, which
    /// doubles from [`FIRST_WAIT`] to [`LONGEST_WAIT`]. The first failure
    /// is logged, then one line per [`LOG_EVERY`].
    fn failed(&mut self, now: Instant, e: &io::Error) -> Duration {
        self.end_if_settled(now);
        let Some(outage) = self.outage.as_mut() else {
            let mut log = Sample::default();
            log.due(now);
            tracing::warn!(error = %e, "wayland socket: cannot accept, waiting");
            self.said += 1;
            self.outage = Some(Outage {
                since: now,
                wait: FIRST_WAIT,
                failures: 1,
                log,
                working_since: None,
            });
            return FIRST_WAIT;
        };
        outage.working_since = None;
        outage.failures += 1;
        outage.wait = (outage.wait * 2).min(LONGEST_WAIT);
        if outage.log.due(now) {
            tracing::warn!(
                error = %e,
                failures = outage.failures,
                for_s = now.duration_since(outage.since).as_secs(),
                "wayland socket: still cannot accept"
            );
            self.said += 1;
        }
        outage.wait
    }

    /// An accept went through (or nothing was waiting) at `now`.
    fn recovered(&mut self, now: Instant) {
        if let Some(outage) = self.outage.as_mut() {
            outage.working_since.get_or_insert(now);
        }
        self.end_if_settled(now);
    }

    /// End the outage once accepts have worked for [`LOG_EVERY`].
    fn end_if_settled(&mut self, now: Instant) {
        let settled = self.outage.as_ref().is_some_and(|outage| {
            outage
                .working_since
                .is_some_and(|since| now.duration_since(since) >= LOG_EVERY)
        });
        if let Some(outage) = self.outage.take_if(|_| settled) {
            tracing::info!(
                failures = outage.failures,
                after_s = now.duration_since(outage.since).as_secs(),
                "wayland socket: accepting again"
            );
            self.said += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn emfile() -> io::Error {
        io::Error::from_raw_os_error(24)
    }

    #[test]
    fn the_wait_doubles_to_a_second_and_starts_over_after_accepts_worked_a_while() {
        let mut retry = Retry::default();
        let now = Instant::now();
        let waits: Vec<u128> = (0..7)
            .map(|_| retry.failed(now, &emfile()).as_millis())
            .collect();
        assert_eq!(waits, [50, 100, 200, 400, 800, 1000, 1000]);
        retry.recovered(now);
        retry.recovered(now + LOG_EVERY);
        assert!(retry.outage.is_none());
        assert_eq!(retry.failed(now + LOG_EVERY, &emfile()), FIRST_WAIT);
        // Cannot accept, accepting again, cannot accept.
        assert_eq!(retry.said, 3);
    }

    #[test]
    fn accepts_flapping_at_the_limit_keep_the_wait_and_log_one_line() {
        let mut retry = Retry::default();
        let start = Instant::now();
        let mut wait = Duration::ZERO;
        // 40 a second for 2 s: every failure followed by one accept.
        for i in 0..80 {
            let now = start + Duration::from_millis(25 * i);
            wait = retry.failed(now, &emfile());
            retry.recovered(now + Duration::from_millis(1));
        }
        assert_eq!(wait, LONGEST_WAIT);
        assert_eq!(retry.said, 1);
        // Past LOG_EVERY, still flapping: one more line.
        retry.failed(start + LOG_EVERY + Duration::from_secs(1), &emfile());
        assert_eq!(retry.said, 2);
    }

    #[test]
    fn a_failed_listen_again_tries_later_and_logs_once_per_period() {
        let mut log = Sample::default();
        let now = Instant::now();
        let again = |log: &mut Sample, at| listen_again(Err("ENOMEM"), log, at);
        assert!(matches!(
            again(&mut log, now),
            TimeoutAction::ToDuration(LONGEST_WAIT)
        ));
        assert!(matches!(
            again(&mut log, now + LONGEST_WAIT),
            TimeoutAction::ToDuration(LONGEST_WAIT)
        ));
        assert_eq!(log.last, Some(now), "the second failure was not logged");
        assert!(matches!(
            listen_again(Ok::<(), &str>(()), &mut log, now),
            TimeoutAction::Drop
        ));
    }

    #[test]
    fn a_failure_of_one_connection_is_not_a_reason_to_wait() {
        assert!(one_connections(&io::Error::from(
            io::ErrorKind::ConnectionAborted
        )));
        assert!(!one_connections(&emfile()));
        assert!(!one_connections(&io::Error::from_raw_os_error(105))); // ENOBUFS
    }
}
