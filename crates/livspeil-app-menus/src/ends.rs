// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The two ends of the service: who shows the menus, and who gets them.

use std::fmt;
use std::sync::{Arc, Mutex, PoisonError};

use async_channel::{Receiver, Sender};
use livspeil_desk::MenuPlace;

use crate::menu::{ItemId, WindowMenus};

/// What is asked of the service.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    /// Tell the menus of this window, which are at this place, and what
    /// changes in them; or of none. The window is known by a number, which is
    /// told back.
    Show(Option<(u64, MenuPlace)>),
    /// A menu was opened, and is to be filled.
    Open(ItemId),
    /// A menu was closed.
    Close(ItemId),
    /// An item was chosen.
    Choose(ItemId),
}

/// The last thing told and not heard yet. Each is whole, so a newer one takes
/// its place and nothing piles up.
type Slot = Arc<Mutex<Option<WindowMenus>>>;

/// The end of who shows the menus.
#[derive(Debug)]
pub struct AppMenus {
    commands: Sender<Command>,
    told: Slot,
}

impl AppMenus {
    /// Ask for something. It never waits.
    pub fn ask(&self, command: Command) {
        // Closed when there is no service, and then there are no menus.
        let _ = self.commands.try_send(command);
    }

    /// The menus that were told since this was last called.
    #[must_use]
    pub fn hear(&self) -> Option<WindowMenus> {
        lock(&self.told).take()
    }
}

/// The end of who gets the menus.
pub struct Server {
    pub(crate) commands: Receiver<Command>,
    told: Slot,
    wake: Box<dyn Fn() + Send + Sync>,
}

impl fmt::Debug for Server {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Server").finish_non_exhaustive()
    }
}

impl Server {
    /// The next thing that was asked, if one waits.
    #[must_use]
    pub fn asked(&self) -> Option<Command> {
        self.commands.try_recv().ok()
    }

    /// The next thing that is asked; none when nobody will ask any more.
    #[must_use]
    pub fn wait(&self) -> Option<Command> {
        self.commands.recv_blocking().ok()
    }

    /// Tell `menus`, and wake the other end.
    pub fn tell(&self, menus: WindowMenus) {
        *lock(&self.told) = Some(menus);
        (self.wake)();
    }
}

fn lock(slot: &Slot) -> std::sync::MutexGuard<'_, Option<WindowMenus>> {
    slot.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Both ends. `wake` is called, on whatever thread, when there is something to
/// [`AppMenus::hear`].
#[must_use]
pub fn pair(wake: impl Fn() + Send + Sync + 'static) -> (AppMenus, Server) {
    let (commands, asked) = async_channel::unbounded();
    let told = Slot::default();
    let menus = AppMenus {
        commands,
        told: Arc::clone(&told),
    };
    let server = Server {
        commands: asked,
        told,
        wake: Box::new(wake),
    };
    (menus, server)
}
