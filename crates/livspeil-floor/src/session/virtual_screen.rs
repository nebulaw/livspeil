// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! A screen that exists only as its bookkeeping: what the seat's screen
//! does with each of Live's messages, with no buffers, no driver and no
//! clock of its own.
//!
//! It is a [`ScreenDriver`], so everything around a commit is the seat's own
//! code; only the commit itself is replaced by a script: it is accepted and
//! ends at the next [`VirtualScreen::vblank`], unless a [`Fault`] says that
//! it is refused. Its monitor is a script too: unplugged and plugged again,
//! with the same mode or another. The headless screen gives it buffers and a timer; tests of
//! Live's side drive it by hand, with no GPU (feature `testing`).

use std::time::Instant;

use super::driver::{Refusal, ScreenDriver, VblankAt};
use super::monitor::{Look, Output};
use super::recovery::Recovery;
use super::seat_loss::ErrorClass;
use super::{Flips, Frame, FromSession, PointerIn, Step, ToSession};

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
    /// The driver denies access to the next `resets` resets on the seat's
    /// return, as when the seat went again before its pause was heard of.
    DenyResets {
        /// How many resets.
        resets: u32,
    },
    /// The vblanks of the next `commits` commits the driver takes never
    /// come.
    LoseVblanks {
        /// How many commits.
        commits: u32,
    },
    /// The monitor is unplugged, or switched off.
    Unplug,
    /// A monitor is plugged, or switched on, with a mode of `size` pixels:
    /// the one before when the size is the same.
    Plug {
        /// The mode's size in pixels.
        size: (u32, u32),
    },
    /// The next `screens` screens asked for another monitor or mode cannot
    /// be made.
    CannotMake {
        /// How many screens.
        screens: u32,
    },
}

/// The connector's name of a virtual screen's monitor.
const CONNECTOR: &str = "HEADLESS-1";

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

/// Where the pointer is seen.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PointerSeen {
    /// On the cursor plane.
    pub plane: bool,
    /// In the frame, unless Live hides it.
    pub frame: bool,
}

/// See the module.
pub struct VirtualScreen {
    screen: Option<(u64, Flips)>,
    size: (u32, u32),
    refresh_mhz: u32,
    /// The monitor plugged in, as a look finds it.
    plugged: Option<Output>,
    /// The monitor a screen was lent for, whose buffers the owner makes
    /// ([`Self::take_remade`]).
    remade: Option<Output>,
    /// How many buffers the screen lent last has.
    buffers: usize,
    recovery: Recovery,
    seat_active: bool,
    cursor: Option<Cursor>,
    refusing: Vec<Refusing>,
    /// Commits still to be taken whose vblank never comes.
    losing: u32,
    /// Resets on the seat's return still to be denied.
    denying_resets: u32,
    /// Screens for another monitor or mode that still cannot be made.
    cannot_make: u32,
    /// A commit was accepted and its vblank has not come.
    in_flight: bool,
    /// The pointer with the commit in flight, and on the screen now.
    pointer_next: PointerSeen,
    pointer: PointerSeen,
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
    /// A seat with no screen yet, its monitor's mode `size` pixels large at
    /// `refresh_mhz`, with a cursor plane or without. `tell` gets each
    /// message for Live.
    pub(super) fn new(
        (size, refresh_mhz): ((u32, u32), u32),
        cursor: bool,
        tell: impl Fn(FromSession) + Send + 'static,
    ) -> Self {
        let output = monitor(size, refresh_mhz);
        let mut recovery = Recovery::default();
        recovery.monitor.drives(output.clone());
        VirtualScreen {
            screen: None,
            size,
            refresh_mhz,
            plugged: Some(output),
            remade: None,
            buffers: 0,
            recovery,
            seat_active: true,
            cursor: cursor.then(Cursor::default),
            refusing: Vec::new(),
            losing: 0,
            denying_resets: 0,
            cannot_make: 0,
            in_flight: false,
            pointer_next: PointerSeen::default(),
            pointer: PointerSeen::default(),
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
        let mut screen = Self::new(((1, 1), 60_000), true, move |message| {
            let _ = tx.send(message);
        });
        screen.clock = Some(Instant::now());
        screen.lend(1, buffers);
        (screen, rx)
    }

    /// Lend screen `serial` of `buffers` buffers: the ledger starts anew.
    pub fn lend(&mut self, serial: u64, buffers: usize) {
        self.buffers = buffers;
        let mut flips = Flips::new(buffers);
        if !self.seat_active {
            let _ = flips.pause();
        }
        self.recovery.screen_lent(&mut flips);
        self.in_flight = false;
        self.screen = Some((serial, flips));
    }

    /// Let `time` pass, then do what is due.
    #[cfg(any(test, feature = "testing"))]
    pub fn pass(&mut self, time: std::time::Duration) {
        self.clock = self.clock.map(|now| now + time);
        self.due();
    }

    /// A screen was lent for another monitor ([`Fault::Plug`] with another
    /// size): its mode, once. The owner of the buffers makes them for the
    /// screen lent last ([`Self::serial`]).
    pub fn take_remade(&mut self) -> Option<(u32, u32)> {
        self.remade.take().map(|output| output.size)
    }

    /// The number of the screen lent last.
    #[must_use]
    pub fn serial(&self) -> Option<u64> {
        self.screen.as_ref().map(|(serial, _)| *serial)
    }

    /// The seat's epoch, for a screen lent now.
    pub(super) fn epoch(&self) -> u64 {
        self.recovery.seat.epoch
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

    /// Where the pointer is seen since the last vblank.
    #[must_use]
    pub fn pointer(&self) -> PointerSeen {
        self.pointer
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
            Fault::LoseVblanks { commits } => self.losing = commits,
            Fault::DenyResets { resets } => self.denying_resets = resets,
            Fault::Unplug => self.plug(None),
            Fault::Plug { size } => self.plug(Some(monitor(size, self.refresh_mhz))),
            Fault::CannotMake { screens } => self.cannot_make = screens,
        }
    }

    /// The monitor is `plugged` now, and udev says so.
    fn plug(&mut self, plugged: Option<Output>) {
        self.plugged = plugged;
        let now = self.now();
        self.recovery.monitor.changed(now);
    }

    fn pause(&mut self) {
        self.seat_active = false;
        if !self.recovery.seat_changed(false) {
            return;
        }
        self.in_flight = false;
        self.pointer = PointerSeen::default();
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
        if !self.recovery.seat_changed(true) {
            return;
        }
        self.come_back();
    }

    /// Take in one of Live's messages about frames, the cursor or variable
    /// refresh; the others are the owner's of the buffers.
    pub fn message(&mut self, message: ToSession) {
        match message {
            ToSession::Present {
                screen,
                epoch,
                buffer,
                damage,
                pointer,
            } => {
                if self.admits(screen, epoch, Frame::Buffer(buffer)) {
                    self.present(buffer, damage, pointer);
                }
            }
            ToSession::Scanout {
                screen,
                epoch,
                id,
                size,
                ..
            } => {
                if !self.admits(screen, epoch, Frame::Client(id)) {
                    return;
                }
                if size == self.size {
                    self.present_client(id);
                } else {
                    self.tell(FromSession::Refused { screen, id });
                }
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

    /// The next vblank: the commit in flight ends, unless its vblank was
    /// lost ([`Fault::LoseVblanks`]).
    pub fn vblank(&mut self) -> Ended {
        self.sequence = self.sequence.wrapping_add(1);
        if !std::mem::take(&mut self.in_flight) {
            return Ended::default();
        }
        self.pointer = self.pointer_next;
        let flipped = self.ended(VblankAt {
            sequence: self.sequence,
            time: None,
        });
        Ended {
            flipped,
            state: flipped.is_none(),
        }
    }

    /// What the script says about the commit of `step`, if it refuses it.
    fn refusal(&mut self, step: &Step, with_cursor: bool) -> Option<Refusal> {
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

/// The monitor of a virtual screen with a mode of `size` at `refresh_mhz`.
fn monitor(size: (u32, u32), refresh_mhz: u32) -> Output {
    Output {
        connector: CONNECTOR.to_owned(),
        size,
        refresh_mhz,
        size_mm: None,
    }
}

impl ScreenDriver for VirtualScreen {
    type Found = ();

    fn reset(&mut self) -> Result<(), Refusal> {
        if self.denying_resets == 0 {
            return Ok(());
        }
        self.denying_resets -= 1;
        Err(Refusal {
            class: ErrorClass::Permission,
            why: "scripted: reset denied".into(),
        })
    }

    fn look(&mut self) -> Option<Look<()>> {
        self.seat_active.then(|| Look {
            found: self.plugged.clone().map(|output| (output, ())),
            link_bad: false,
        })
    }

    fn new_output(&mut self, output: &Output, (): ()) -> Result<(), String> {
        if self.cannot_make > 0 {
            self.cannot_make -= 1;
            return Err("scripted: no screen can be made".into());
        }
        // As the seat's driver does: the screen is lent here, and its
        // buffers follow.
        self.size = output.size;
        let serial = self.serial().map_or(1, |serial| serial + 1);
        self.lend(serial, self.buffers);
        self.remade = Some(output.clone());
        Ok(())
    }

    fn parts(&mut self) -> Option<(u64, &mut Flips, &mut Recovery)> {
        self.screen
            .as_mut()
            .map(|(serial, flips)| (*serial, flips, &mut self.recovery))
    }

    fn recovery(&mut self) -> &mut Recovery {
        &mut self.recovery
    }

    fn seat_active(&self) -> bool {
        self.seat_active
    }

    fn cursor_size(&self) -> Option<(u32, u32)> {
        self.cursor.as_ref().map(|_| CURSOR_PLANE)
    }

    fn cursor_visible(&self) -> bool {
        self.cursor
            .as_ref()
            .is_some_and(|c| c.image && c.at.is_some())
    }

    fn forget_cursor_place(&mut self) {
        if let Some(cursor) = &mut self.cursor {
            cursor.at = None;
        }
    }

    fn commit(&mut self, step: &Step, pointer: PointerIn) -> Result<(), Refusal> {
        self.tries += 1;
        let seen = PointerSeen {
            plane: pointer == PointerIn::Plane && self.cursor_visible(),
            frame: pointer == PointerIn::Frame,
        };
        if let Some(refusal) = self.refusal(step, seen.plane) {
            return Err(refusal);
        }
        if self.losing > 0 {
            self.losing -= 1;
            return Ok(());
        }
        self.in_flight = true;
        self.pointer_next = seen;
        Ok(())
    }

    fn tell(&mut self, message: FromSession) {
        (self.tell)(message);
    }

    fn now(&self) -> Instant {
        self.clock.unwrap_or_else(Instant::now)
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

#[cfg(test)]
mod tests;
