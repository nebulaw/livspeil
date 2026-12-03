// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The desktop and its clients, run together: commands go in, events are
//! carried to the clients, their requests come back through policy.

use std::collections::{HashMap, HashSet};
use std::panic::{AssertUnwindSafe, catch_unwind};

use livspeil_desk::{Actor, ClientId, Command, Desktop, Event, Launch, Rect, Refused, SurfaceId};
use livspeil_ui_core::{Element, div, text};
use livspeil_ui_theme::Theme;

use crate::client::{Client, ClientEvent, Outbox};

/// Rounds of events and requests carried per change before the rest waits
/// for the next one, so two clients cannot keep the desktop busy forever.
const ROUNDS: usize = 32;

struct Slot {
    client: Box<dyn Client>,
    /// Why it stopped, once it failed. A failed client is never called
    /// again; its windows close without asking it.
    failed: Option<String>,
}

/// The desktop of Live Mode with its clients.
pub struct Live {
    desktop: Desktop,
    clients: HashMap<ClientId, Slot>,
    changes: Changes,
}

/// What changed on the desktop since the view last looked, from its
/// events.
#[derive(Debug, Default)]
pub(crate) struct Changes {
    /// Windows opened, closed, or whose place, state, title, marks or
    /// focus changed.
    pub(crate) surfaces: HashSet<SurfaceId>,
    /// Another workspace is shown, workspaces were added or removed, or a
    /// window went to another one.
    pub(crate) workspaces: bool,
}

impl std::fmt::Debug for Live {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Live")
            .field("desktop", &self.desktop)
            .field("clients", &self.clients.len())
            .finish()
    }
}

impl Live {
    /// An empty desktop over `area`.
    #[must_use]
    pub fn new(area: Rect) -> Self {
        Live {
            desktop: Desktop::new(area),
            clients: HashMap::new(),
            changes: Changes::default(),
        }
    }

    /// The desktop, to read.
    #[must_use]
    pub fn desktop(&self) -> &Desktop {
        &self.desktop
    }

    /// What changed since the last call.
    pub(crate) fn take_changes(&mut self) -> Changes {
        std::mem::take(&mut self.changes)
    }

    /// The workspace changed size.
    pub fn set_area(&mut self, area: Rect) {
        if self.desktop.set_area(area).is_ok() {
            self.pump();
        }
    }

    /// Replace the window rules; returns what in them cannot apply.
    pub fn set_rules(&mut self, rules: livspeil_desk::Rules) -> Vec<String> {
        let problems = self.desktop.set_rules(rules);
        self.pump();
        problems
    }

    /// Connect `client` and start it.
    pub fn launch(&mut self, launch: Launch, client: Box<dyn Client>) -> Result<ClientId, Refused> {
        let id = self.desktop.connect(launch)?;
        self.clients.insert(
            id,
            Slot {
                client,
                failed: None,
            },
        );
        self.call(id, |c, out| c.start(out));
        self.pump();
        Ok(id)
    }

    /// Apply a command from the person.
    pub fn command(&mut self, command: Command) -> Result<(), Refused> {
        let done = self.desktop.command(Actor::User, command);
        self.pump();
        done
    }

    /// What the client of `surface` shows in it, or what is shown instead
    /// when that client failed.
    pub fn content(&mut self, surface: SurfaceId, theme: &Theme) -> Element {
        let Some(owner) = self.desktop.surface(surface).map(|s| s.owner()) else {
            return div();
        };
        let shown = self.clients.get_mut(&owner).and_then(|slot| {
            if slot.failed.is_some() {
                return None;
            }
            match catch_unwind(AssertUnwindSafe(|| slot.client.content(surface, theme))) {
                Ok(el) => Some(el),
                Err(_) => {
                    slot.failed = Some("it stopped while drawing".to_owned());
                    None
                }
            }
        });
        shown.unwrap_or_else(|| {
            let colors = theme.colors();
            div()
                .w_full()
                .h_full()
                .flex_col()
                .items_center()
                .justify_center()
                .child(
                    text("This window stopped responding.")
                        .font_size(13.0)
                        .text_color(colors.text_secondary),
                )
        })
    }

    /// Call `f` on the client `id` with a fresh outbox, then send what it
    /// put there. A client that panics is marked failed and never called
    /// again.
    fn call(&mut self, id: ClientId, f: impl FnOnce(&mut dyn Client, &mut Outbox)) {
        let Some(slot) = self.clients.get_mut(&id) else {
            return;
        };
        if slot.failed.is_some() {
            return;
        }
        let mut out = Outbox::default();
        let client = slot.client.as_mut();
        if catch_unwind(AssertUnwindSafe(|| f(client, &mut out))).is_err() {
            slot.failed = Some("it stopped while handling an event".to_owned());
            return;
        }
        for request in out.take() {
            if let Err(e) = self.desktop.request(id, request) {
                eprintln!("livspeil-live: refused a request from {id}: {e}");
            }
        }
    }

    /// Carry the desktop's events to the clients until nothing is left (or
    /// the round limit is reached).
    fn pump(&mut self) {
        for _ in 0..ROUNDS {
            let events = self.desktop.take_events();
            if events.is_empty() {
                return;
            }
            for event in events {
                self.deliver(event);
            }
        }
    }

    fn note(&mut self, event: &Event) {
        let changes = &mut self.changes;
        match *event {
            Event::Opened(s) | Event::Changed(s) | Event::Closed { surface: s, .. } => {
                changes.surfaces.insert(s);
            }
            Event::Focus(s) => changes.surfaces.extend(s),
            Event::Workspaces => changes.workspaces = true,
            Event::CloseRequested { .. } => {}
        }
    }

    fn deliver(&mut self, event: Event) {
        self.note(&event);
        let (client, event) = match event {
            Event::Opened(s) => match self.desktop.surface(s) {
                Some(surface) => (surface.owner(), ClientEvent::Opened(s)),
                None => return,
            },
            Event::CloseRequested { client, surface } => {
                let failed = self
                    .clients
                    .get(&client)
                    .is_none_or(|slot| slot.failed.is_some());
                if failed {
                    // Nobody to ask: the window goes.
                    let _ = self
                        .desktop
                        .command(Actor::User, Command::ForceClose(surface));
                    return;
                }
                (client, ClientEvent::CloseRequested(surface))
            }
            Event::Closed { client, surface } => (client, ClientEvent::Closed(surface)),
            Event::Focus(_) | Event::Changed(_) | Event::Workspaces => return,
        };
        self.call(client, |c, out| c.event(event, out));
        // A client that failed while asked to close cannot answer: the
        // window goes now rather than at the next press.
        if let ClientEvent::CloseRequested(surface) = event
            && self
                .clients
                .get(&client)
                .is_some_and(|s| s.failed.is_some())
        {
            let _ = self
                .desktop
                .command(Actor::User, Command::ForceClose(surface));
        }
    }
}
