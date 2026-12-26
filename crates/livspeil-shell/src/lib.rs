// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Livspeil's shell (F14): the menubar now; the launcher and the dock come
//! here too. It knows the desktop by the messages of
//! `livspeil-shell-messages` only (D121), so it can become a process of its
//! own (D112).
//!
//! [`Shell::mount`] takes the shell's end of the messages. Its host draws
//! [`Shell::menubar`] at the top of the screen and calls [`Shell::hear`]
//! after the core has told something, before the picture is drawn.

#![forbid(unsafe_code)]

mod clock;
mod menubar;
mod names;
mod slide;
mod window_menu;

use std::time::Instant;

use livspeil_shell_messages::{Ask, Refusal, ShellEnd};
use livspeil_ui_core::{App, Element, EntityId, Model, View};
use livspeil_ui_widgets::Env;

pub use clock::Clock;
pub use menubar::HEIGHT;
pub use window_menu::menu;

use menubar::{Facts, Menubar};
use names::Names;

/// The shell of a mounted desktop: a handle.
#[derive(Clone, Copy, Debug)]
pub struct Shell {
    core: Model<Core>,
    bar: View<Menubar>,
}

/// What the shell knows, and its way to ask for more.
#[derive(Debug)]
struct Core {
    end: ShellEnd,
    names: Names,
}

/// Ask the core for something. It is heard before the next picture.
fn ask(app: &mut App, core: Model<Core>, ask: Ask) {
    core.update(app, |core, cx| {
        match core.end.ask(ask) {
            Ok(_) => cx.notify(),
            // The core reads before each picture: it is not running.
            Err(refusal) => tracing::warn!(%refusal, ?ask, "nothing was asked"),
        }
    });
}

impl Shell {
    /// The shell at `end` of the messages. It asks for its room at once.
    /// `start` is kept free at the left of the menubar, for the buttons of a
    /// host's window that lie over it.
    pub fn mount(app: &mut App, env: &Env, end: ShellEnd, clock: Clock, start: f32) -> Shell {
        let core = app.new_model(Core {
            end,
            names: Names::default(),
        });
        let bar = Menubar::mount(app, env, core, clock, start);
        ask(app, core, Ask::ReserveTop(HEIGHT));
        Shell { core, bar }
    }

    /// Its host watches this to hear what the shell asks.
    #[must_use]
    pub fn asks(self) -> EntityId {
        self.core.id()
    }

    /// Know the apps in `installed` by their names.
    pub fn watch_installed(self, app: &mut App, installed: livspeil_apps::Installed) {
        self.core
            .update(app, |core, _| core.names = Names::new(installed));
        self.show(app);
    }

    /// Read the time from `clock`.
    pub fn set_clock(self, app: &mut App, clock: Clock) {
        menubar::set_clock(self.bar, app, clock);
    }

    /// The bar, for the top of the screen: [`HEIGHT`] high and as wide as
    /// what it is put in.
    #[must_use]
    pub fn menubar(self) -> Element {
        Element::view(&self.bar)
    }

    /// Hear what the core told, and show it.
    pub fn hear(self, app: &mut App) {
        let heard = self.core.update(app, |core, _| core.end.poll());
        for (_, result) in heard.answers {
            match result {
                // The person sees that it is gone.
                Ok(()) | Err(Refusal::Gone | Refusal::NotShown) => {}
                Err(refusal) => tracing::debug!(%refusal, "the core refused"),
            }
        }
        if heard.changed {
            self.show(app);
        }
    }

    fn show(self, app: &mut App) {
        let facts = self.core.update(app, |core, _| {
            let state = core.end.state()?;
            Some(Facts::of(state, &mut core.names))
        });
        if let Some(facts) = facts {
            menubar::show(self.bar, app, facts);
        }
        if self.core.update(app, |core, _| core.names.missed()) {
            // Not now: the desktop is being drawn.
            app.at(Instant::now(), self.core.id(), "names", move |app| {
                if self.core.update(app, |core, _| core.names.look_again()) {
                    self.show(app);
                }
            });
        }
    }
}
