// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! What the service does, without the bus: [`Service::step`] takes one thing
//! that happened and says what is to be done.

use std::collections::HashMap;
use std::time::Duration;

use livspeil_desk::MenuPlace;

use crate::address::{Address, Trees};
use crate::ends::Command;
use crate::menu::{ItemId, Row, Rows, WindowMenus};
use crate::registrar::Registrar;

mod pace;
use pace::{Pace, Why};

/// Something that happened.
#[derive(Debug)]
pub(crate) enum Happened {
    /// There is a bus, for the first time or again.
    Connected,
    /// The shell asked.
    Asked(Command),
    /// The app `owner` has menus for one of its windows.
    Registered {
        owner: String,
        window: u32,
        path: String,
    },
    /// It has them no more.
    Unregistered { owner: String, window: u32 },
    /// The process of an app; none if it is gone.
    Process { owner: String, process: Option<u32> },
    /// An app left the bus.
    Left(String),
    /// Changes in these menus are heard from now on.
    Listening(u32),
    /// Something changed in them.
    Changed(u32),
    /// They were read, by the read of this number.
    Read {
        read: u64,
        result: Result<Vec<Row>, NoAnswer>,
    },
    /// An app knows that a menu opens, and has filled it.
    Prepared {
        id: ItemId,
        result: Result<(), NoAnswer>,
    },
}

/// Why nothing came.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum NoAnswer {
    /// There is no such thing (any more, or yet).
    Refused,
    /// The app does not answer.
    Silent,
}

/// Something to do.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Effect {
    /// Find out the process of an app.
    FindProcess(String),
    /// Listen for changes in these menus, and in no others.
    Listen(u32, Address),
    /// Listen for none.
    Forget,
    /// Read them after a while, and give up any other read.
    Read {
        read: u64,
        tree: u32,
        address: Address,
        after: Duration,
    },
    /// Say that a menu is about to open.
    Prepare(ItemId, Address),
    /// Say what was done with an item.
    Say(ItemId, Address, Done),
    /// Tell the shell.
    Tell(WindowMenus),
}

/// What was done with an item.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Done {
    Opened,
    Closed,
    Clicked,
}

/// The service.
#[derive(Debug, Default)]
pub(crate) struct Service {
    registrar: Registrar,
    trees: Trees,
    shown: Option<Shown>,
    /// The menus that are open.
    open: HashMap<ItemId, Opening>,
    /// The number of the last read that was asked for.
    reads: u64,
}

/// The window whose menus are shown.
#[derive(Debug)]
struct Shown {
    window: u64,
    place: MenuPlace,
    menus: Option<Menus>,
    told: Option<Vec<Row>>,
}

/// Its menus, once it is known where they are.
#[derive(Debug)]
struct Menus {
    tree: u32,
    address: Address,
    /// The number of the last read that was answered, since they are shown.
    read: u64,
    reading: Reading,
    pace: Pace,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Reading {
    /// Not yet: changes are not heard yet.
    NotYet,
    No,
    /// This one is on its way, and whether something changed since.
    On {
        read: u64,
        why: Why,
        stale: bool,
    },
}

/// How far a menu has been opened.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Opening {
    /// Its app has been told.
    Asked,
    /// It is filled from this read on.
    Open(u64),
    /// Its app does not answer.
    Silent,
}

impl Service {
    /// What is to be done, in this order, now that this happened.
    pub(crate) fn step(&mut self, happened: Happened) -> Vec<Effect> {
        let mut effects = Vec::new();
        match happened {
            Happened::Connected => self.connected(&mut effects),
            Happened::Asked(command) => self.asked(command, &mut effects),
            Happened::Registered {
                owner,
                window,
                path,
            } => {
                // An app that is ready now may say it like this.
                let menus = self.shown.as_ref().and_then(|s| s.menus.as_ref());
                let known = menus.filter(|m| m.address.is(&owner, &path));
                if let Some(tree) = known.map(|m| m.tree) {
                    self.changed(tree, &mut effects);
                }
                if self.registrar.register(owner.clone(), window, &path) {
                    effects.push(Effect::FindProcess(owner));
                }
            }
            Happened::Unregistered { owner, window } => self.registrar.unregister(&owner, window),
            Happened::Process { owner, process } => self.registrar.set_process(&owner, process),
            Happened::Left(owner) => self.registrar.left(&owner),
            Happened::Listening(tree) => {
                if self.menus(tree).is_some() {
                    self.read(Why::Wanted, &mut effects);
                }
            }
            Happened::Changed(tree) => {
                self.changed(tree, &mut effects);
                // Nothing to tell before it is read: they may come in floods.
                return effects;
            }
            Happened::Read { read, result } => self.was_read(read, result, &mut effects),
            Happened::Prepared { id, result } => self.prepared(id, result, &mut effects),
        }
        self.look(&mut effects);
        self.tell(&mut effects);
        effects
    }

    /// Nothing that was to be done on the bus before is on its way any more,
    /// and who left meanwhile was not heard: all of it is asked for again.
    fn connected(&mut self, effects: &mut Vec<Effect>) {
        let owners = self.registrar.owners().into_iter();
        effects.extend(owners.map(Effect::FindProcess));
        for (id, how) in &mut self.open {
            if let (Opening::Asked | Opening::Silent, Some(address)) =
                (*how, self.trees.address(id.tree))
            {
                *how = Opening::Asked;
                effects.push(Effect::Prepare(*id, address.clone()));
            }
        }
        if let Some(shown) = &mut self.shown {
            (shown.menus, shown.told) = (None, None);
        }
    }

    fn asked(&mut self, command: Command, effects: &mut Vec<Effect>) {
        match command {
            Command::Show(None) => {
                if self.shown.take().is_some_and(|s| s.menus.is_some()) {
                    effects.push(Effect::Forget);
                }
            }
            Command::Show(Some((window, place))) => {
                // Two windows may have the same menus, which are read then.
                let menus = self.shown.take().and_then(|s| s.menus);
                self.shown = Some(Shown {
                    window,
                    place,
                    menus,
                    told: None,
                });
            }
            Command::Open(id) => {
                if let Some(menus) = self.menus(id.tree) {
                    effects.push(Effect::Prepare(id, menus.address.clone()));
                    self.open.insert(id, Opening::Asked);
                }
            }
            Command::Close(id) => {
                if let Some(Opening::Open(_)) = self.open.remove(&id) {
                    self.say(id, Done::Closed, effects);
                }
            }
            Command::Choose(id) => self.say(id, Done::Clicked, effects),
        }
    }

    /// Say it to the app of the item, also when another window has the
    /// keyboard by now.
    fn say(&self, id: ItemId, done: Done, effects: &mut Vec<Effect>) {
        if let Some(address) = self.trees.address(id.tree) {
            effects.push(Effect::Say(id, address.clone(), done));
        }
    }

    /// The menus that are shown, if they are these.
    fn menus(&mut self, tree: u32) -> Option<&mut Menus> {
        let menus = self.shown.as_mut()?.menus.as_mut()?;
        (menus.tree == tree).then_some(menus)
    }

    /// Follow the window's menus to where they are now.
    fn look(&mut self, effects: &mut Vec<Effect>) {
        let Some(shown) = &mut self.shown else {
            return;
        };
        let address = self.registrar.find(&shown.place);
        if shown.menus.as_ref().map(|m| &m.address) == address.as_ref() {
            return;
        }
        shown.menus = address.map(|address| {
            let tree = self.trees.number(&address);
            effects.push(Effect::Listen(tree, address.clone()));
            Menus {
                tree,
                address,
                read: 0,
                reading: Reading::NotYet,
                pace: Pace::default(),
            }
        });
        if shown.menus.is_none() {
            effects.push(Effect::Forget);
        }
    }

    /// Read the menus, in a while. A read on its way is given up.
    fn read(&mut self, why: Why, effects: &mut Vec<Effect>) {
        let Some(menus) = self.shown.as_mut().and_then(|s| s.menus.as_mut()) else {
            return;
        };
        self.reads += 1;
        menus.reading = Reading::On {
            read: self.reads,
            why,
            stale: false,
        };
        effects.push(Effect::Read {
            read: self.reads,
            tree: menus.tree,
            address: menus.address.clone(),
            after: menus.pace.wait(why),
        });
    }

    fn changed(&mut self, tree: u32, effects: &mut Vec<Effect>) {
        let Some(menus) = self.menus(tree) else {
            return;
        };
        match &mut menus.reading {
            Reading::NotYet => {}
            // It is alive: no need to wait on.
            Reading::No
            | Reading::On {
                why: Why::Again, ..
            } => {
                self.read(Why::Changed, effects);
            }
            Reading::On { stale, .. } => *stale = true,
        }
    }

    fn was_read(
        &mut self,
        read: u64,
        result: Result<Vec<Row>, NoAnswer>,
        effects: &mut Vec<Effect>,
    ) {
        let Some(menus) = self.shown.as_mut().and_then(|s| s.menus.as_mut()) else {
            return;
        };
        let Reading::On {
            read: now,
            why,
            stale,
        } = menus.reading
        else {
            return;
        };
        if now != read {
            // An older one, given up.
            return;
        }
        menus.reading = Reading::No;
        let was = self.trees.rows(menus.tree);
        let next = match result {
            Ok(rows) => {
                let new = was != Some(&rows);
                let mut renamed = false;
                let its = self.open.iter_mut();
                for (id, how) in its.filter(|(id, _)| id.tree == menus.tree) {
                    renamed |= !holds(&rows, *id);
                    // It answers again: what it did not hear is said once more.
                    if *how == Opening::Silent {
                        *how = Opening::Asked;
                        effects.push(Effect::Prepare(*id, menus.address.clone()));
                    }
                }
                menus.pace.answered(why, new, renamed);
                menus.read = read;
                self.trees.set_rows(menus.tree, rows);
                None
            }
            Err(no) => {
                // One that hangs has the menus it had.
                if no == NoAnswer::Refused || was.is_none() {
                    self.trees.set_rows(menus.tree, Vec::new());
                }
                menus.pace.unanswered(why);
                Some(Why::Again)
            }
        };
        if let Some(why) = if stale { Some(Why::Changed) } else { next } {
            self.read(why, effects);
        }
    }

    fn prepared(&mut self, id: ItemId, result: Result<(), NoAnswer>, effects: &mut Vec<Effect>) {
        // Closed again before it was filled.
        if self.open.get(&id) != Some(&Opening::Asked) {
            return;
        }
        if result == Err(NoAnswer::Silent) {
            self.open.insert(id, Opening::Silent);
            // Until it answers again.
            if self.menus(id.tree).is_some() {
                self.read(Why::Again, effects);
            }
            return;
        }
        self.say(id, Done::Opened, effects);
        // Whatever it said about having changed: Electron says that it did not
        // and has filled it.
        self.open.insert(id, Opening::Open(self.reads + 1));
        if self.menus(id.tree).is_some() {
            self.read(Why::Wanted, effects);
        }
    }

    /// Tell the shell, if there is something new.
    fn tell(&mut self, effects: &mut Vec<Effect>) {
        let Some(shown) = &mut self.shown else {
            return;
        };
        let menus = match &shown.menus {
            None => Vec::new(),
            Some(menus) => {
                // Not known yet: the shell shows what it was told before.
                let Some(rows) = self.trees.rows(menus.tree) else {
                    return;
                };
                let mut rows = rows.to_vec();
                fill(&mut rows, &self.open, menus.read);
                rows
            }
        };
        if shown.told.as_ref() != Some(&menus) {
            shown.told = Some(menus.clone());
            effects.push(Effect::Tell(WindowMenus {
                window: shown.window,
                menus,
            }));
        }
    }
}

/// Say of each empty menu why it is, as of the read of number `read`.
fn fill(rows: &mut [Row], open: &HashMap<ItemId, Opening>, read: u64) {
    if open.is_empty() {
        return;
    }
    for row in rows {
        let Row::Submenu { id, rows, .. } = row else {
            continue;
        };
        match (&mut *rows, open.get(id)) {
            (Rows::Known(rows), _) => fill(rows, open, read),
            (rows, Some(Opening::Silent)) => *rows = Rows::Silent,
            (rows, Some(Opening::Open(since))) if read >= *since => *rows = Rows::Known(Vec::new()),
            _ => {}
        }
    }
}

/// Whether the menu `id` is anywhere in `rows`.
fn holds(rows: &[Row], id: ItemId) -> bool {
    rows.iter().any(|row| match row {
        Row::Submenu { id: its, rows, .. } => {
            *its == id || matches!(rows, Rows::Known(rows) if holds(rows, id))
        }
        _ => false,
    })
}

#[cfg(test)]
mod tests;
