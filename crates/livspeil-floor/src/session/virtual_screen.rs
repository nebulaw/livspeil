// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! A screen that exists only as its bookkeeping: what the seat's screen
//! does with each of Live's messages, with no buffers, no driver and no
//! clock of its own.
//!
//! It is a [`ScreenDriver`], so everything around a commit is the seat's own
//! code; only the commit itself is replaced by a script: it is accepted and
//! ends at the next [`VirtualScreen::vblank`], unless a [`Fault`] says that
//! it is refused. The headless screen gives it buffers and a timer; tests of
//! Live's side drive it by hand, with no GPU (feature `testing`).

use std::time::Instant;

use super::driver::{Refusal, ScreenDriver, VblankAt};
use super::seat_epoch::SeatEpoch;
use super::seat_loss::{ErrorClass, SeatLoss, Verdict};
use super::{Flips, Frame, FromSession, Step, ToSession};

/// The size of the cursor plane a virtual screen offers.
pub(super) const CURSOR_PLANE: (u32, u32) = (64, 64);

/// What goes wrong on a screen with no monitor. None does by itself: a test
/// asks for each.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fault {
    /// The driver refuses the next `commits` commits that match.
    Refuse {
        /// Which commits.
        commit: CommitKind,
        /// How many of them.
        commits: u32,
    },
    /// The driver denies access to the next `commits` commits, as it does
    /// when the seat went before its pause was heard of.
    DenyAccess {
        /// How many commits.
        commits: u32,
    },
    /// The seat goes (a console switch away).
    Pause,
    /// The seat comes back.
    Resume,
}

/// Which commits a [`Fault::Refuse`] is about.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CommitKind {
    /// Every commit.
    Any,
    /// One that shows a buffer of the screen's.
    Composed,
    /// One that shows a client's buffer.
    Client,
    /// One that has the pointer on the cursor plane.
    WithCursor,
}

/// Commits still to be refused.
struct Refusing {
    /// `None`: access denied, whatever the commit.
    commit: Option<CommitKind>,
    left: u32,
}

/// The cursor plane as Live set it.
#[derive(Default)]
struct Cursor {
    image: bool,
    at: Option<(i32, i32)>,
}

/// What ended at a vblank.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Ended {
    /// The frame a flip put on the screen, if one did.
    pub flipped: Option<Frame>,
    /// A commit without a frame ended (the cursor, variable refresh).
    pub state: bool,
}

/// See the module.
pub struct VirtualScreen {
    screen: Option<(u64, Flips)>,
    size: (u32, u32),
    seat: SeatEpoch,
    seat_active: bool,
    seat_loss: SeatLoss,
    cursor: Option<Cursor>,
    refusing: Vec<Refusing>,
    /// A commit was accepted and its vblank has not come.
    in_flight: bool,
    sequence: u32,
    vrr: bool,
    stopped: bool,
    tries: u64,
    tell: Box<dyn Fn(FromSession) + Send>,
    /// The time a test set; `None`: the real one.
    clock: Option<Instant>,
}

impl std::fmt::Debug for VirtualScreen {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VirtualScreen")
            .field("screen", &self.screen)
            .field("seat_active", &self.seat_active)
            .field("in_flight", &self.in_flight)
            .field("stopped", &self.stopped)
            .finish_non_exhaustive()
    }
}

impl VirtualScreen {
    /// A seat with no screen yet, `size` pixels large, with a cursor plane
    /// or without. `tell` gets each message for Live.
    pub(super) fn new(
        size: (u32, u32),
        cursor: bool,
        tell: impl Fn(FromSession) + Send + 'static,
    ) -> Self {
        VirtualScreen {
            screen: None,
            size,
            seat: SeatEpoch::default(),
            seat_active: true,
            seat_loss: SeatLoss::default(),
            cursor: cursor.then(Cursor::default),
            refusing: Vec::new(),
            in_flight: false,
            sequence: 0,
            vrr: false,
            stopped: false,
            tries: 0,
            tell: Box::new(tell),
            clock: None,
        }
    }

    /// A screen 1 of `buffers` buffers, one pixel large with a cursor plane,
    /// and what it tells Live. Its time stands still but for
    /// [`Self::pass`].
    #[cfg(any(test, feature = "testing"))]
    #[must_use]
    pub fn scripted(buffers: usize) -> (Self, std::sync::mpsc::Receiver<FromSession>) {
        let (tx, rx) = std::sync::mpsc::channel();
        let mut screen = Self::new((1, 1), true, move |message| {
            let _ = tx.send(message);
        });
        screen.clock = Some(Instant::now());
        screen.lend(1, buffers);
        (screen, rx)
    }

    /// Lend screen `serial` of `buffers` buffers: the ledger starts anew.
    pub fn lend(&mut self, serial: u64, buffers: usize) {
        let mut flips = Flips::new(buffers);
        if !self.seat_active {
            let _ = flips.pause();
        }
        self.in_flight = false;
        self.screen = Some((serial, flips));
    }

    /// Let `time` pass, then do what is due.
    #[cfg(any(test, feature = "testing"))]
    pub fn pass(&mut self, time: std::time::Duration) {
        self.clock = self.clock.map(|now| now + time);
        self.due();
    }

    /// The ledger of the screen's frames, once one was lent.
    pub(super) fn flips(&self) -> Option<&Flips> {
        self.screen.as_ref().map(|(_, flips)| flips)
    }

    /// Whether the screen gave up; it said why ([`FromSession::Stopped`]).
    #[must_use]
    pub fn stopped(&self) -> bool {
        self.stopped
    }

    /// How many commits were tried.
    #[must_use]
    pub fn tries(&self) -> u64 {
        self.tries
    }

    /// Variable refresh as Live last asked for it.
    #[must_use]
    pub fn vrr(&self) -> bool {
        self.vrr
    }

    /// The last vblank's number.
    #[must_use]
    pub fn sequence(&self) -> u32 {
        self.sequence
    }

    /// `fault` happens now.
    pub fn fault(&mut self, fault: Fault) {
        match fault {
            Fault::Refuse { commit, commits } => self.refusing.push(Refusing {
                commit: Some(commit),
                left: commits,
            }),
            Fault::DenyAccess { commits } => self.refusing.push(Refusing {
                commit: None,
                left: commits,
            }),
            Fault::Pause => self.pause(),
            Fault::Resume => self.resume(),
        }
    }

    fn pause(&mut self) {
        self.seat_active = false;
        if !self.seat.transition(false) {
            return;
        }
        self.seat_loss.clear();
        self.in_flight = false;
        if let Some(cursor) = &mut self.cursor {
            cursor.at = None;
        }
        let steps = self
            .parts()
            .map(|(_, flips, _)| flips.pause())
            .unwrap_or_default();
        self.steps(steps, VblankAt::default());
        self.tell(FromSession::Paused);
    }

    fn resume(&mut self) {
        self.seat_active = true;
        if !self.seat.transition(true) {
            return;
        }
        self.seat_loss.clear();
        if let Some((_, flips, _)) = self.parts() {
            flips.resume();
        }
        self.tell(FromSession::Resumed);
    }

    /// Take in one of Live's messages about frames, the cursor or variable
    /// refresh; the others are the owner's of the buffers.
    pub fn message(&mut self, message: ToSession) {
        match message {
            ToSession::Present {
                screen,
                buffer,
                damage,
            } => {
                let steps = match self.parts() {
                    Some((serial, flips, _)) if serial == screen => {
                        flips.present_with_damage(buffer, damage).ok()
                    }
                    _ => None,
                };
                self.steps(steps.unwrap_or_default(), VblankAt::default());
            }
            ToSession::Scanout {
                screen, id, size, ..
            } => {
                let fits = size == self.size;
                let steps = match self.parts() {
                    Some((serial, flips, _)) if serial == screen && fits => {
                        flips.present_client(id)
                    }
                    Some((serial, ..)) if serial == screen => vec![Step::Refused(id)],
                    _ => Vec::new(),
                };
                self.steps(steps, VblankAt::default());
            }
            ToSession::Vrr(on) => {
                self.vrr = on;
                self.state_changed();
            }
            ToSession::CursorImage { .. } => {
                if let Some(cursor) = &mut self.cursor {
                    cursor.image = true;
                    self.state_changed();
                }
            }
            ToSession::CursorAt(at) => {
                if let Some(cursor) = &mut self.cursor {
                    cursor.at = at;
                    self.state_changed();
                }
            }
            ToSession::Targets { .. }
            | ToSession::Forget(_)
            | ToSession::Input(_)
            | ToSession::Shutdown => {}
        }
    }

    fn state_changed(&mut self) {
        if !self.seat_active {
            return;
        }
        let steps = self
            .parts()
            .map(|(_, flips, _)| flips.state_changed())
            .unwrap_or_default();
        self.steps(steps, VblankAt::default());
    }

    /// The next vblank: the commit in flight ends.
    pub fn vblank(&mut self) -> Ended {
        self.sequence = self.sequence.wrapping_add(1);
        if !std::mem::take(&mut self.in_flight) {
            return Ended::default();
        }
        let steps = self
            .parts()
            .map(|(_, flips, _)| flips.flipped())
            .unwrap_or_default();
        let flipped = steps.iter().find_map(|s| match s {
            Step::Shown(b) => Some(Frame::Buffer(*b)),
            Step::ShownClient(id) => Some(Frame::Client(*id)),
            _ => None,
        });
        let vblank = VblankAt {
            sequence: self.sequence,
            time: None,
        };
        self.steps(steps, vblank);
        Ended {
            flipped,
            state: flipped.is_none(),
        }
    }

    /// What the script says about the commit of `step`, if it refuses it.
    fn refusal(&mut self, step: &Step) -> Option<Refusal> {
        let with_cursor = self
            .cursor
            .as_ref()
            .is_some_and(|c| c.image && c.at.is_some());
        let refusing = self.refusing.iter_mut().find(|r| {
            r.left > 0
                && match r.commit {
                    None | Some(CommitKind::Any) => true,
                    Some(CommitKind::Composed) => matches!(step, Step::Flip { .. }),
                    Some(CommitKind::Client) => matches!(step, Step::FlipClient { .. }),
                    Some(CommitKind::WithCursor) => with_cursor,
                }
        })?;
        refusing.left -= 1;
        let refusal = match refusing.commit {
            None => Refusal {
                class: ErrorClass::Permission,
                why: "scripted: permission denied".into(),
            },
            Some(_) => Refusal::other("scripted: refused"),
        };
        self.refusing.retain(|r| r.left > 0);
        Some(refusal)
    }
}

impl ScreenDriver for VirtualScreen {
    fn parts(&mut self) -> Option<(u64, &mut Flips, &mut SeatLoss)> {
        self.screen
            .as_mut()
            .map(|(serial, flips)| (*serial, flips, &mut self.seat_loss))
    }

    fn seat_active(&self) -> bool {
        self.seat_active
    }

    fn has_cursor_plane(&self) -> bool {
        self.cursor.is_some()
    }

    fn commit(&mut self, step: &Step) -> Result<(), Refusal> {
        self.tries += 1;
        if let Some(refusal) = self.refusal(step) {
            return Err(refusal);
        }
        self.in_flight = true;
        Ok(())
    }

    fn cursor_refused(&mut self, _what: &str) -> bool {
        if self.cursor.take().is_some() {
            self.tell(FromSession::CursorDisabled);
        }
        true
    }

    fn tell(&mut self, message: FromSession) {
        (self.tell)(message);
    }

    fn now(&self) -> Instant {
        self.clock.unwrap_or_else(Instant::now)
    }

    fn seat_check(&mut self) -> Verdict {
        self.seat_loss.check(self.now(), self.seat_active)
    }

    fn give_up(&mut self, why: String) {
        if self.stopped {
            return;
        }
        let steps = self
            .parts()
            .map(|(_, flips, _)| flips.pause())
            .unwrap_or_default();
        self.steps(steps, VblankAt::default());
        self.stopped = true;
        self.tell(FromSession::Stopped(why));
    }
}
