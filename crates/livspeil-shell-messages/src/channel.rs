// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The two ends and the bounded queues between them.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use crate::message::{Ask, AskId, Change, Refusal, Told};
use crate::state::State;

/// The most that waits for the shell. The next change puts the whole state in
/// the place of the changes that wait.
pub const TOLD: usize = 256;

/// The most that waits for the core; more is refused with [`Refusal::Busy`].
pub const ASKS: usize = 64;

/// What the shell sends.
#[derive(Debug)]
enum Sent {
    /// It missed something: tell it everything.
    Again,
    /// It asks for something.
    Ask(AskId, Ask),
}

#[derive(Debug, Default)]
struct Queues {
    told: Mutex<VecDeque<Told>>,
    sent: Mutex<VecDeque<Sent>>,
}

/// A queue, also after a panic elsewhere: each change to one is complete.
fn lock<T>(queue: &Mutex<T>) -> MutexGuard<'_, T> {
    queue.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The core's end and the shell's, for a desktop that is `state` now.
#[must_use]
pub fn channel(state: State) -> (CoreEnd, ShellEnd) {
    let queues = Arc::new(Queues::default());
    let core = CoreEnd {
        queues: Arc::clone(&queues),
        state,
        serial: 0,
    };
    core.tell_all();
    let shell = ShellEnd {
        queues,
        state: None,
        serial: 0,
        lost: false,
        answers: Vec::new(),
        next: 0,
    };
    (core, shell)
}

/// The core's end.
#[derive(Debug)]
pub struct CoreEnd {
    queues: Arc<Queues>,
    /// What the shell was told, or will have read once its queue is empty.
    state: State,
    serial: u64,
}

impl CoreEnd {
    /// Tell the shell `changes`, without those it knows already.
    pub fn tell(&mut self, mut changes: Vec<Change>) {
        changes.retain(|change| self.state.apply(change));
        if changes.is_empty() {
            return;
        }
        self.serial += 1;
        let mut told = lock(&self.queues.told);
        if told.len() < TOLD {
            told.push_back(Told::Changed {
                serial: self.serial,
                changes,
            });
        } else {
            drop(told);
            self.tell_all();
        }
    }

    /// Everything, in the place of what the shell has not read. The answers
    /// stay, after it: what they are about is in it.
    fn tell_all(&self) {
        let mut told = lock(&self.queues.told);
        told.retain(|t| matches!(t, Told::Answer { .. }));
        told.push_front(Told::Snapshot {
            serial: self.serial,
            state: self.state.clone(),
        });
    }

    /// The next thing the shell asks, to be done and then answered
    /// ([`CoreEnd::answer`]). `None` also while the shell does not read its
    /// answers, so that they cannot pile up. Changes it has not read hold
    /// nothing back: they do not pile up, and nothing would say when to go on.
    pub fn next_ask(&mut self) -> Option<(AskId, Ask)> {
        loop {
            let answers = lock(&self.queues.told)
                .iter()
                .filter(|told| matches!(told, Told::Answer { .. }))
                .count();
            if answers >= TOLD {
                return None;
            }
            let sent = lock(&self.queues.sent).pop_front();
            match sent? {
                Sent::Again => self.tell_all(),
                Sent::Ask(id, ask) => return Some((id, ask)),
            }
        }
    }

    /// Answer `ask`, after telling what it changed.
    pub fn answer(&mut self, ask: AskId, result: Result<(), Refusal>) {
        lock(&self.queues.told).push_back(Told::Answer { ask, result });
    }
}

/// What the shell heard.
#[derive(Debug, Default, PartialEq)]
#[must_use]
pub struct Heard {
    /// The state is another one.
    pub changed: bool,
    /// The answers, in order.
    pub answers: Vec<(AskId, Result<(), Refusal>)>,
}

/// The shell's end, with its copy of the desktop.
#[derive(Debug)]
pub struct ShellEnd {
    queues: Arc<Queues>,
    state: Option<State>,
    serial: u64,
    /// It missed something and asked for everything.
    lost: bool,
    /// Answers read while it was lost: what they are about is not known yet.
    answers: Vec<(AskId, Result<(), Refusal>)>,
    next: u64,
}

impl ShellEnd {
    /// The desktop as last heard; `None` before the first [`ShellEnd::poll`].
    #[must_use]
    pub fn state(&self) -> Option<&State> {
        self.state.as_ref()
    }

    /// Read everything the core told.
    pub fn poll(&mut self) -> Heard {
        let told = std::mem::take(&mut *lock(&self.queues.told));
        let mut changed = false;
        for told in told {
            match told {
                Told::Snapshot { serial, state } => {
                    changed |= self.state.as_ref() != Some(&state);
                    self.state = Some(state);
                    self.serial = serial;
                    self.lost = false;
                }
                Told::Changed { serial, changes } => changed |= self.change(serial, &changes),
                Told::Answer { ask, result } => self.answers.push((ask, result)),
            }
        }
        let answers = if self.lost {
            Vec::new()
        } else {
            std::mem::take(&mut self.answers)
        };
        Heard { changed, answers }
    }

    /// Take the changes of message `serial` over, or ask for everything if
    /// one before it is missing.
    fn change(&mut self, serial: u64, changes: &[Change]) -> bool {
        if self.lost {
            return false;
        }
        match &mut self.state {
            Some(state) if serial == self.serial + 1 => {
                self.serial = serial;
                // All of them, whatever the first says.
                changes.iter().fold(false, |new, c| state.apply(c) | new)
            }
            _ => {
                self.lost = true;
                lock(&self.queues.sent).push_back(Sent::Again);
                false
            }
        }
    }

    /// Ask the core for something; its answer comes with a later
    /// [`ShellEnd::poll`] under the same name.
    ///
    /// # Errors
    ///
    /// [`Refusal::Busy`] when [`ASKS`] wait already; nothing was sent.
    pub fn ask(&mut self, ask: Ask) -> Result<AskId, Refusal> {
        let mut sent = lock(&self.queues.sent);
        if sent.len() >= ASKS {
            return Err(Refusal::Busy);
        }
        let id = AskId(self.next);
        self.next += 1;
        sent.push_back(Sent::Ask(id, ask));
        Ok(id)
    }
}

#[cfg(test)]
mod tests;
