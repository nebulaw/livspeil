// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The app launcher (desk spec, slice S1): the board as a panel near the top of
//! the desktop, above the windows, at its search ([`LAUNCHER`]).
//!
//! Typing filters at once ([`crate::board::rank`]); with nothing typed, the apps opened
//! last come first ([`Recents`]). Up and Down move the selection, Enter
//! launches it, Escape or a press outside close it, and the keyboard goes
//! back to where it was.
//!
//! The core says whether it is open (its keys open and close it), and starts
//! the apps. What the person closes here is closed at once and the core is
//! asked to agree; until it has answered, what it said before does not count.

mod recents;

use livspeil_shell_messages::{Ask, AskId};
use livspeil_ui_core::{App, Model};
use livspeil_ui_widgets::Env;

pub use recents::{Recents, recents_path};

use crate::apps::SharedApps;
use crate::board::all::{Act, AllApps};
use crate::board::finder::Finder;
use crate::board::{Board, LAUNCHER, Parts, Tab};
use crate::starts::{NOT_HERE, Starts};
use crate::{Core, ask};

/// The person closed it, and the core is to agree.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Closing {
    /// It did, or it was the core's word.
    No,
    /// It takes no more requests now: it is asked once it has answered some.
    Wanted,
    /// It did not answer yet.
    Asked(AskId),
}

/// The launcher: a handle.
///
/// Its query field is named `launcher-query`, its rows
/// `launcher:<name>`, the line under them `launcher-note`.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Launcher {
    core: Model<Core>,
    board: Board,
    closing: Model<Closing>,
}

impl Launcher {
    pub(crate) fn mount(
        app: &mut App,
        env: &Env,
        core: Model<Core>,
        apps: SharedApps,
        starts: Starts,
    ) -> Launcher {
        let closing = app.new_model(Closing::No);
        let finder = Finder::new(apps, starts.recents(app));
        // Its other tab, for a setup that opens there.
        let slot = app.new_model(None::<Board>);
        let all = AllApps::mount(app, env, "launcher-apps", move |cx, act| {
            let Some(board) = *slot.read(cx) else {
                return;
            };
            match act {
                Act::Choose { id, name } => {
                    board.close(cx);
                    starts.start(cx, id, name);
                }
                Act::Type(text) => board.show(cx, Tab::Search, text),
                Act::Menu { .. } | Act::Drag { .. } => {}
            }
        });
        let name = "launcher";
        let parts = Parts { env, finder, name };
        let board = Board::mount(app, LAUNCHER, parts, all, move |app, id, name| {
            starts.start(app, id, name);
        });
        slot.update(app, |s, _| *s = Some(board));
        board.on_close(app, move |app| closed(app, core, closing));
        Launcher {
            core,
            board,
            closing,
        }
    }

    /// Whether it is shown.
    pub(crate) fn is_open(self, app: &App) -> bool {
        self.board.is_open(app)
    }

    /// Open or close it as the core says. `refresh` looks for apps installed
    /// or removed meanwhile, before it opens.
    pub(crate) fn follow(self, app: &mut App, refresh: impl FnOnce(&mut App)) {
        let Some(state) = self.core.read(app).end.state() else {
            return;
        };
        let (open, starts_apps) = (state.launcher, state.starts_apps);
        let closing = *self.closing.read(app);
        if closing == Closing::Wanted {
            closed(app, self.core, self.closing);
        }
        if closing != Closing::No || open == self.is_open(app) {
            return;
        }
        if open {
            refresh(app);
            // Built-in apps start in every host: the note is for installed
            // ones, where they cannot start.
            let installed = self.core.read(app).apps.borrow().any_installed();
            let note = if starts_apps || !installed {
                ""
            } else {
                NOT_HERE
            };
            self.board.set_note(app, note);
            self.board.open(app);
        } else {
            self.board.close(app);
        }
    }

    /// The core answered `ask`; whether it was the launcher's.
    pub(crate) fn answered(self, app: &mut App, ask: AskId) -> bool {
        self.closing.update(app, |closing, _| {
            let its = *closing == Closing::Asked(ask);
            if its {
                *closing = Closing::No;
            }
            its
        })
    }
}

/// It closed. If that was not the core's word, the core is asked to agree.
fn closed(app: &mut App, core: Model<Core>, closing: Model<Closing>) {
    let open = core.read(app).end.state().is_some_and(|s| s.launcher);
    let now = if open {
        ask(app, core, Ask::ShowLauncher(false)).map_or(Closing::Wanted, Closing::Asked)
    } else {
        Closing::No
    };
    closing.update(app, |c, _| *c = now);
}

#[cfg(test)]
mod tests;
