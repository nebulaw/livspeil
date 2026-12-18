// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The Floor's thread never waits long on a stopped X server (A78).
//!
//! Smithay's window manager asks XWayland and waits for the answer on the
//! Floor's thread, with no time limit. A stopped XWayland answers nobody,
//! and the whole desktop froze with it. The Floor's own requests have a
//! limit ([`super::deadline`]); Smithay's cannot be given one. A watchdog
//! thread looks at how long the Floor's current turn has run ([`Turns`]);
//! when it has run half the reply limit, it asks the X server itself, on
//! its own connection, and waits for that answer. While none comes and the
//! Floor is still in that turn, the server's process state decides
//! ([`cut_off`]): stopped, it is cut off after the reply limit; running or
//! sleeping but not answering (a GPU stall shows so: fence and syncobj
//! waits are interruptible), after the much longer stuck limit; in an
//! uninterruptible kernel wait (a hung network or FUSE file system, a
//! wedged driver), after three stuck limits. Cut off ([`Cutoff`]), every
//! wait on it ends at once (its socket is shut down, which frees the Floor
//! even when the kill cannot end the process) and it is buried and started
//! again as any dead server. A server
//! that does not answer while the Floor does not wait on it (a debugger's
//! stop) is left alone: only its X11 apps wait.

use std::os::fd::OwnedFd;
use std::os::unix::net::UnixStream;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, Instant};

use rustix::process::{Pid, Signal, pidfd_send_signal};
use smithay::reexports::calloop::{
    self, EventIterator, EventSource, Poll, PostAction, Readiness, Token, TokenFactory,
};
use x11rb::connection::{DiscardMode, RequestConnection as _, RequestKind, SequenceNumber};
use x11rb::errors::ConnectionError;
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
    /// The XWayland process, and a descriptor that names it and no other;
    /// `None` when it could not be found.
    process: Option<(Pid, OwnedFd)>,
    /// The window manager's connection (a duplicate of its descriptor).
    wm: UnixStream,
    fired: AtomicBool,
}

impl Cutoff {
    pub(in crate::server::state) fn new(process: Option<(Pid, OwnedFd)>, wm: UnixStream) -> Self {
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
        if let Some((_, process)) = &self.process {
            let _ = pidfd_send_signal(process, Signal::KILL);
        }
    }

    /// What the process is doing, as the kernel says (`Other` if unknown).
    pub(in crate::server::state) fn activity(&self) -> Activity {
        self.process
            .as_ref()
            .and_then(|(pid, _)| {
                std::fs::read_to_string(format!("/proc/{}/stat", pid.as_raw_pid())).ok()
            })
            .and_then(|stat| {
                // The command (field 2) may hold spaces; the state follows
                // its closing parenthesis.
                let after = &stat[stat.rfind(')')? + 1..];
                after.split_whitespace().next()?.chars().next()
            })
            .map_or(Activity::Other, Activity::from_state)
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
    /// Watch the server on `display`, from before its window manager
    /// starts. Its connection is made on its own thread (the server
    /// answers it only once its window manager runs); until then, and
    /// whenever it cannot ask, the process state alone is the evidence.
    pub(in crate::server::state) fn start(
        display: u32,
        limits: Limits,
        turns: Arc<Turns>,
        cutoff: Arc<Cutoff>,
    ) -> std::io::Result<Self> {
        let (stop, stopped) = mpsc::channel();
        std::thread::Builder::new()
            .name(format!("floor-x11-watchdog-{display}"))
            .spawn(move || watch(display, limits, &turns, &cutoff, &stopped))?;
        Ok(Watchdog { _stop: stop })
    }
}

/// The time limits of one server's watch (from `XwaylandPolicy`).
#[derive(Clone, Copy, Debug)]
pub(in crate::server::state) struct Limits {
    pub(in crate::server::state) reply: Duration,
    pub(in crate::server::state) stuck: Duration,
}

impl Limits {
    /// How often the watchdog looks, and how long each of its waits lasts.
    fn look(self) -> Duration {
        (self.reply / 2).max(Duration::from_millis(1))
    }
}

/// What an X server's process is doing, from the state the kernel shows
/// in `/proc/<pid>/stat`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::server::state) enum Activity {
    /// Stopped (`T`, `t`: SIGSTOP, or a debugger): it will not answer
    /// until it is continued.
    Stopped,
    /// In an uninterruptible kernel wait (`D`): disk or network I/O, a
    /// FUSE or NFS mount (fonts), a driver. Usually brief; it may also
    /// never end, and a kill waits for it.
    InKernel,
    /// Exited (`Z`, `X`): its death is seen by the window manager.
    Gone,
    /// Running or sleeping (`R`, `S`, ...), or unknown. A GPU stall shows
    /// here: fence and syncobj waits are interruptible.
    Other,
}

impl Activity {
    fn from_state(state: char) -> Self {
        match state {
            'T' | 't' => Activity::Stopped,
            'D' => Activity::InKernel,
            'Z' | 'X' | 'x' => Activity::Gone,
            _ => Activity::Other,
        }
    }
}

/// Whether to cut off a server that has not answered for `unanswered`
/// while the Floor waits on it: the one rule, for the watchdog and for
/// the Floor's own questions. The longer it may be making progress, the
/// longer it is given: a stopped server, the reply limit; one that runs
/// or sleeps but does not answer (a GPU stall the session survives shows
/// so), the stuck limit; one in an uninterruptible kernel wait, three
/// stuck limits, as such a wait is usually brief but may never end (then
/// the Floor would be held for good). An exited one is left to its burial.
pub(in crate::server::state) fn cut_off(
    activity: Activity,
    unanswered: Duration,
    limits: Limits,
) -> bool {
    match activity {
        Activity::Stopped => unanswered >= limits.reply,
        Activity::Other => unanswered >= limits.stuck,
        Activity::InKernel => unanswered >= limits.stuck * 3,
        Activity::Gone => false,
    }
}

/// A question to the server, waiting for its answer.
struct Question {
    turn: u64,
    sequence: SequenceNumber,
    asked: Instant,
}

fn watch(
    display: u32,
    limits: Limits,
    turns: &Turns,
    cutoff: &Cutoff,
    stopped: &mpsc::Receiver<()>,
) {
    let look = limits.look();
    let mut conn: Option<deadline::Timed> = None;
    let mut question: Option<Question> = None;
    loop {
        // Between looks it sleeps; while a question waits, each wait for
        // its answer is the pause.
        let stop = match &question {
            None => stopped.recv_timeout(look),
            Some(_) => stopped.try_recv().map_err(|e| match e {
                mpsc::TryRecvError::Empty => RecvTimeoutError::Timeout,
                mpsc::TryRecvError::Disconnected => RecvTimeoutError::Disconnected,
            }),
        };
        match stop {
            Err(RecvTimeoutError::Timeout) => {}
            Ok(()) | Err(RecvTimeoutError::Disconnected) => return,
        }
        let turn = match turns.current() {
            Some((turn, ran)) if ran >= look => Some(turn),
            _ => None,
        };
        // A question from a turn that ended was not holding the Floor.
        if let Some(conn) = &conn
            && question.as_ref().is_some_and(|q| Some(q.turn) != turn)
        {
            forget(conn, question.take());
        }
        let Some(conn) = &conn else {
            // Not connected yet (the window manager is starting): how long
            // the turn has run stands for how long the server has not
            // answered; then try to connect (it waits at most a look).
            if let Some((_, ran)) = turns.current()
                && cut_off(cutoff.activity(), ran, limits)
            {
                cutoff.fire();
                return;
            }
            conn = deadline::connect(display, look).ok();
            continue;
        };
        let Some(turn) = turn else {
            continue;
        };
        // The Floor is in a long turn: does the server answer?
        let asked = match question.take() {
            Some(asked) => asked,
            None => match ask(conn, turn) {
                Some(asked) => asked,
                // Gone: its death is seen by the window manager.
                None => return,
            },
        };
        match conn.wait_for_reply_or_raw_error(asked.sequence) {
            // It answers: what holds the Floor is not this server.
            Ok(_) => {}
            Err(ConnectionError::IoError(e)) if e.kind() == std::io::ErrorKind::TimedOut => {
                let still = turns.current().is_some_and(|(now, _)| now == asked.turn);
                if still && cut_off(cutoff.activity(), asked.asked.elapsed(), limits) {
                    cutoff.fire();
                    return;
                }
                question = Some(asked);
            }
            Err(_) => return,
        }
    }
}

/// Ask the server something every server answers at once.
fn ask(conn: &deadline::Timed, turn: u64) -> Option<Question> {
    let cookie = conn.get_input_focus().ok()?;
    let sequence = cookie.sequence_number();
    // The answer is waited for (and forgotten) by its number.
    std::mem::forget(cookie);
    Some(Question {
        turn,
        sequence,
        asked: Instant::now(),
    })
}

/// Drop a question's answer, when it comes.
fn forget(conn: &deadline::Timed, question: Option<Question>) {
    if let Some(question) = question {
        conn.discard_reply(
            question.sequence,
            RequestKind::HasResponse,
            DiscardMode::DiscardReplyAndError,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIMITS: Limits = Limits {
        reply: Duration::from_secs(1),
        stuck: Duration::from_secs(10),
    };

    #[test]
    fn a_stopped_server_is_cut_off_after_the_reply_limit() {
        let stopped = Activity::from_state('T');
        assert_eq!(stopped, Activity::Stopped);
        assert_eq!(Activity::from_state('t'), Activity::Stopped);
        assert!(!cut_off(stopped, Duration::from_millis(999), LIMITS));
        assert!(cut_off(stopped, Duration::from_secs(1), LIMITS));
    }

    #[test]
    fn a_server_in_an_uninterruptible_wait_gets_three_stuck_limits() {
        let waiting = Activity::from_state('D');
        assert_eq!(waiting, Activity::InKernel);
        assert!(!cut_off(waiting, Duration::from_secs(29), LIMITS));
        assert!(cut_off(waiting, Duration::from_secs(30), LIMITS));
    }

    #[test]
    fn a_running_server_that_does_not_answer_gets_the_stuck_limit() {
        for state in ['R', 'S', 'I', '?'] {
            let running = Activity::from_state(state);
            assert_eq!(running, Activity::Other);
            assert!(!cut_off(running, Duration::from_secs(9), LIMITS));
            assert!(cut_off(running, Duration::from_secs(10), LIMITS));
        }
    }

    #[test]
    fn an_exited_server_is_left_to_its_burial() {
        for state in ['Z', 'X'] {
            assert_eq!(Activity::from_state(state), Activity::Gone);
            assert!(!cut_off(Activity::Gone, Duration::from_secs(3600), LIMITS));
        }
    }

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
