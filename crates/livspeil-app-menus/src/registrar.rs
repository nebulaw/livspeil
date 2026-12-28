// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Which menus apps have registered, for windows that do not say where theirs
//! are.

use livspeil_desk::MenuPlace;

use crate::address::Address;

/// The most one app can register, and all of them.
const MOST_OF_ONE: usize = 64;
const MOST: usize = 1024;

/// What is registered, the newest last.
#[derive(Debug, Default)]
pub(crate) struct Registrar {
    entries: Vec<Registered>,
}

#[derive(Debug)]
struct Registered {
    /// The connection that registered it: only that one can take it back.
    owner: String,
    /// The process behind it, once it is known.
    process: Option<u32>,
    /// The app's number for the window: an X11 window, or made up.
    window: u32,
    address: Address,
}

impl Registrar {
    /// `owner` has menus for `window` at `path`. Whether its process has to be
    /// found out.
    pub(crate) fn register(&mut self, owner: String, window: u32, path: &str) -> bool {
        let Some(address) = Address::new(&owner, path) else {
            return false;
        };
        let of_its = |e: &&Registered| e.owner == owner;
        let known = self.entries.iter().find(of_its);
        let (first, process) = (known.is_none(), known.and_then(|e| e.process));
        self.unregister(&owner, window);
        let its = self.entries.iter().filter(of_its).count();
        if self.entries.len() >= MOST || its >= MOST_OF_ONE {
            tracing::warn!(owner, "too many menus registered");
            return false;
        }
        self.entries.push(Registered {
            owner,
            process,
            window,
            address,
        });
        first
    }

    pub(crate) fn unregister(&mut self, owner: &str, window: u32) {
        self.entries
            .retain(|e| e.owner != owner || e.window != window);
    }

    /// The process of `owner` was found out; none if it is gone already.
    pub(crate) fn set_process(&mut self, owner: &str, process: Option<u32>) {
        if process.is_none() {
            return self.left(owner);
        }
        for entry in self.entries.iter_mut().filter(|e| e.owner == owner) {
            entry.process = process;
        }
    }

    /// Everybody who registered something, each once.
    pub(crate) fn owners(&self) -> Vec<String> {
        let mut owners: Vec<String> = self.entries.iter().map(|e| e.owner.clone()).collect();
        owners.sort();
        owners.dedup();
        owners
    }

    /// `owner` left the bus.
    pub(crate) fn left(&mut self, owner: &str) {
        self.entries.retain(|e| e.owner != owner);
    }

    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.entries.len()
    }

    /// The menus at `place`, if there are any yet.
    pub(crate) fn find(&self, place: &MenuPlace) -> Option<Address> {
        let newest = |its: &dyn Fn(&Registered) -> bool| {
            let entry = self.entries.iter().rev().find(|e| its(e))?;
            Some(entry.address.clone())
        };
        match place {
            MenuPlace::Address { service, path } => Address::new(service, path),
            // Its number says nothing about which of the process's windows it
            // is (Electron counts from one), and they have the same menus.
            MenuPlace::Process(process) => newest(&|e| e.process == Some(*process)),
            MenuPlace::X11 { window, process } => newest(&|e| {
                e.window == *window
                    && e.process.is_some()
                    && (process.is_none() || e.process == *process)
            }),
        }
    }
}
