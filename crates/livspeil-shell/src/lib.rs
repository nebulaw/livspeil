// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Livspeil's shell (F14): the menubar and the launcher; the dock comes here
//! too. It knows the desktop by the messages of
//! `livspeil-shell-messages` only (D121), so it can become a process of its
//! own (D112).
//!
//! [`Shell::mount`] takes the shell's end of the messages. Its host draws
//! [`Shell::menubar`] at the top of the screen and calls [`Shell::hear`]
//! after the core has told something: before the picture is drawn, and at
//! once for what the next key depends on (the launcher).

#![forbid(unsafe_code)]

mod app_menus;
mod apps;
mod clock;
mod icons;
mod launcher;
mod menubar;
mod names;
mod slide;
mod window_menu;

use std::collections::HashMap;
use std::rc::Rc;
use std::time::Instant;

use livspeil_app_menus::AppMenus;
use livspeil_apps::Catalog;
use livspeil_shell_messages::{Ask, AskId, Refusal, ShellEnd};
use livspeil_ui_core::{App, Element, EntityId, ImageData, Model, View};
use livspeil_ui_widgets::{Env, Toasts};

pub use clock::Clock;
pub use icons::load as load_icons;
pub use launcher::{Recents, recents_path};
pub use menubar::HEIGHT;
pub use window_menu::menu;

use apps::{SharedApps, icon_px};
use launcher::Launcher;
use menubar::{Facts, Menubar};

/// The shell of a mounted desktop: a handle.
#[derive(Clone, Copy, Debug)]
pub struct Shell {
    core: Model<Core>,
    bar: View<Menubar>,
    launcher: Launcher,
}

/// What the shell knows, and its way to ask for more.
#[derive(Debug)]
struct Core {
    end: ShellEnd,
    apps: SharedApps,
    app_menus: app_menus::Known,
}

/// Ask the core for something. It is heard before the next picture.
fn ask(app: &mut App, core: Model<Core>, ask: Ask) -> Result<AskId, Refusal> {
    core.update(app, |core, cx| {
        let asked = core.end.ask(ask);
        match &asked {
            Ok(_) => cx.notify(),
            // The core reads before each picture: it is not running.
            Err(refusal) => tracing::warn!(%refusal, "nothing was asked"),
        }
        asked
    })
}

impl Shell {
    /// The shell at `end` of the messages. It asks for its room at once, and
    /// has its say in `toasts`. `start` is kept free at the left of the
    /// menubar, for the buttons of a host's window that lie over it.
    pub fn mount(
        app: &mut App,
        env: &Env,
        end: ShellEnd,
        toasts: View<Toasts>,
        clock: Clock,
        start: f32,
    ) -> Shell {
        let apps = SharedApps::default();
        let core = app.new_model(Core {
            end,
            apps: Rc::clone(&apps),
            app_menus: app_menus::Known::default(),
        });
        let bar = Menubar::mount(app, env, core, clock, start);
        let launcher = Launcher::mount(app, env, core, apps, toasts);
        // Nothing waits yet, so it is not refused.
        let _ = ask(app, core, Ask::ReserveTop(HEIGHT));
        Shell {
            core,
            bar,
            launcher,
        }
    }

    /// Its host watches this to hear what the shell asks.
    #[must_use]
    pub fn asks(self) -> EntityId {
        self.core.id()
    }

    /// Offer the apps of `catalog`, and know windows' apps by their names.
    pub fn set_apps(self, app: &mut App, catalog: Catalog) {
        let px = icon_px(app.theme());
        self.apps(app).borrow_mut().set(catalog, px);
        self.show(app);
    }

    /// Show the apps with `icons`, by app id (see [`load_icons`]), and not
    /// with those that are being read.
    pub fn set_icons(self, app: &App, icons: HashMap<String, ImageData>) {
        self.apps(app).borrow_mut().set_icons(icons);
    }

    fn apps(self, app: &App) -> SharedApps {
        Rc::clone(&self.core.read(app).apps)
    }

    /// Put the apps launched last first, and remember launches there.
    pub fn set_recents(self, app: &App, recents: Recents) {
        self.launcher.set_recents(app, recents);
    }

    /// The apps launched last, most recent first.
    #[must_use]
    pub fn recents(self, app: &App) -> Vec<String> {
        self.launcher.recents(app)
    }

    /// Whether the launcher is shown.
    #[must_use]
    pub fn shows_launcher(self, app: &App) -> bool {
        self.launcher.is_open(app)
    }

    /// Show the menus of apps as `service` tells them. Its host calls
    /// [`Shell::hear_app_menus`] when the service wakes it.
    pub fn set_app_menus(self, app: &mut App, service: AppMenus) {
        self.core
            .update(app, |core, _| core.app_menus.set_service(service));
        self.show(app);
    }

    /// Hear what the service of app menus told, and show it.
    pub fn hear_app_menus(self, app: &mut App) {
        if self.core.update(app, |core, _| core.app_menus.hear()) {
            self.show(app);
        }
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

    /// Hear what the core told, and show it. A host may do so while it draws:
    /// it is not drawn again for what the shell looks up here.
    pub fn hear(self, app: &mut App) {
        app.untracked_mut(|app| self.hear_core(app));
    }

    fn hear_core(self, app: &mut App) {
        let heard = self.core.update(app, |core, _| core.end.poll());
        let answered = !heard.answers.is_empty();
        for (id, result) in heard.answers {
            if self.launcher.answered(app, id, &result) {
                continue;
            }
            match result {
                // The person sees that it is gone.
                Ok(()) | Err(Refusal::Gone | Refusal::NotShown) => {}
                Err(refusal) => tracing::debug!(%refusal, "the core refused"),
            }
        }
        if heard.changed {
            self.show(app);
        }
        if heard.changed || answered {
            self.launcher.follow(app, move |app| self.look_again(app));
        }
    }

    fn show(self, app: &mut App) {
        let apps = self.apps(app);
        let facts = self.core.update(app, |core, _| {
            let state = core.end.state()?;
            core.app_menus.follow(state);
            Some(Facts::of(state, &mut apps.borrow_mut(), &core.app_menus))
        });
        if let Some(facts) = facts {
            menubar::show(self.bar, app, facts);
        }
        if apps.borrow_mut().missed() {
            // Not now: the desktop is being drawn.
            app.at(Instant::now(), self.core.id(), "names", move |app| {
                self.look_again(app);
            });
        }
    }

    /// Look for apps installed or removed since they were read.
    fn look_again(self, app: &mut App) {
        let px = icon_px(app.theme());
        if self.apps(app).borrow_mut().refresh(px) {
            self.show(app);
        }
    }
}
