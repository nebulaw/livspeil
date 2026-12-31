// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Apps built into Live, such as Settings: they run in its process and
//! start without a program, from the catalog like any app (`specs/desk.md`
//! 5d, 4).
//!
//! Each is a [`Client`] like any other, behind the same messages, so the
//! boundary for clients out of process stays as it is. What a built-in app
//! has besides is the app it is drawn in: when it starts it is given a
//! [`Home`], to make views and models of its own, and its window's content
//! is one of its views ([`Client::content_view`]).
//!
//! - **Who owns what.** Live owns the client; the app owns its views and
//!   models, under one entity for each run ([`Home::own`]), released when
//!   the run ends: when its last window has closed.
//! - **Where.** Each says the hosts it exists in: Settings in every host,
//!   the sample window only where sample clients exist (not on the seat).
//! - **One copy, or one each time.** Asking for a built-in app that runs
//!   focuses its window; one that opens a new window each time (the sample
//!   window) starts anew.
//! - **Keys.** When the desktop focuses its window, the keyboard goes into
//!   the window's view, as it goes to an app's own window elsewhere.
//! - **Requests.** Its views send requests (a new title) as any client
//!   does, from [`Client::poll`]: they leave them where the client finds
//!   them and [`Poke`] it.

use std::cell::Cell;
use std::fmt;
use std::rc::Rc;

use livspeil_apps::AppEntry;
use livspeil_desk::ClientId;
use livspeil_ui_core::{App, EntityId, Model};
use livspeil_ui_widgets::Env;

use crate::HostMode;
use crate::client::Client;
use crate::live::Live;

/// What a built-in app is given when it starts.
pub struct Home<'a> {
    /// The app it is drawn in, to make its views and models.
    pub app: &'a mut App,
    /// The widgets' environment.
    pub env: &'a Env,
    /// The host Live runs in.
    pub host: HostMode,
    owner: EntityId,
    settings_read: EntityId,
    poke: Poke,
}

impl<'a> Home<'a> {
    pub(crate) fn new(
        app: &'a mut App,
        env: &'a Env,
        host: HostMode,
        owner: EntityId,
        settings_read: EntityId,
        poke: Poke,
    ) -> Self {
        Home {
            app,
            env,
            host,
            owner,
            settings_read,
            poke,
        }
    }

    /// What tells its client that its views left it something to send.
    #[must_use]
    pub fn poke(&self) -> Poke {
        self.poke.clone()
    }

    /// Release `entity`, a view or model the app made, when this run ends.
    pub fn own(&mut self, entity: EntityId) {
        self.app.own(self.owner, entity);
    }

    /// Live, to tell the person something through its notices.
    pub(crate) fn live(&self) -> Model<Live> {
        self.poke.live
    }

    /// Notified each time the settings files were read again after a change
    /// (by anyone: the app, a text editor, the command), once Live applied
    /// it: a view that shows settings watches it.
    #[must_use]
    pub fn settings_read(&self) -> EntityId {
        self.settings_read
    }
}

/// Tells a built-in app's client, from its views, that they left it
/// something to send: Live polls it ([`Client::poll`]) and carries what it
/// sends. Not from inside Live, which is busy then (while it draws a window,
/// or tells the client of an event).
#[derive(Clone)]
pub struct Poke {
    live: Model<Live>,
    client: Rc<Cell<Option<ClientId>>>,
}

impl Poke {
    pub(crate) fn new(live: Model<Live>) -> Self {
        Poke {
            live,
            client: Rc::default(),
        }
    }

    /// The client it pokes, once it is connected.
    pub(crate) fn connected(&self, client: ClientId) {
        self.client.set(Some(client));
    }

    /// Have the client send what was left for it.
    pub fn poke(&self, app: &mut App) {
        if let Some(client) = self.client.get() {
            self.live.update(app, |l, cx| {
                l.poll(client);
                cx.notify();
            });
        }
    }
}

impl fmt::Debug for Poke {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Poke")
            .field("client", &self.client.get())
            .finish_non_exhaustive()
    }
}

impl fmt::Debug for Home<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Home")
            .field("host", &self.host)
            .finish_non_exhaustive()
    }
}

type StartFn = Rc<dyn Fn(&mut Home<'_>) -> Box<dyn Client>>;

/// The hosts there are.
const EVERY_HOST: [HostMode; 3] = [HostMode::Augmented, HostMode::Nested, HostMode::Session];

/// An app built into Live: its entry in the catalog (id, name, picture),
/// the hosts it exists in, and how it starts.
#[derive(Clone)]
pub struct Builtin {
    entry: AppEntry,
    hosts: Vec<HostMode>,
    anew: bool,
    start: StartFn,
}

impl Builtin {
    /// The app of `entry` (its `exec` is not used), in every host, started
    /// by `start`; asked for again while it runs, its window is focused.
    pub fn new(
        entry: AppEntry,
        start: impl Fn(&mut Home<'_>) -> Box<dyn Client> + 'static,
    ) -> Self {
        Builtin {
            entry,
            hosts: EVERY_HOST.to_vec(),
            anew: false,
            start: Rc::new(start),
        }
    }

    /// It exists only where `exists` says.
    #[must_use]
    pub fn only_where(mut self, exists: impl Fn(HostMode) -> bool) -> Self {
        self.hosts.retain(|host| exists(*host));
        self
    }

    /// Each start opens a new window, even while one runs.
    #[must_use]
    pub fn anew_each_start(mut self) -> Self {
        self.anew = true;
        self
    }

    /// Its entry in the catalog.
    #[must_use]
    pub fn entry(&self) -> &AppEntry {
        &self.entry
    }

    /// Whether it exists in `host`.
    #[must_use]
    pub fn exists_in(&self, host: HostMode) -> bool {
        self.hosts.contains(&host)
    }

    pub(crate) fn starts_anew(&self) -> bool {
        self.anew
    }

    pub(crate) fn start(&self, home: &mut Home<'_>) -> Box<dyn Client> {
        (self.start)(home)
    }
}

impl fmt::Debug for Builtin {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Builtin")
            .field("id", &self.entry.id)
            .finish_non_exhaustive()
    }
}
