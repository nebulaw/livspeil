// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The app launcher (desk spec, slice S1): a search over the installed apps,
//! floating near the top of the desktop, above the windows. It is the widget
//! [`Picker`] made to float ([`Picker::float`]).
//!
//! Typing filters at once ([`rank`]); with nothing typed, the apps opened
//! last come first ([`Recents`]). Up and Down move the selection, Enter
//! launches it, Escape or a press outside close it, and the keyboard goes
//! back to where it was.
//!
//! The core says whether it is open (its keys open and close it), and starts
//! the apps. What the person closes here is closed at once and the core is
//! asked to agree; until it has answered, what it said before does not count.

mod rank;
mod recents;

use std::cell::RefCell;
use std::rc::Rc;

use livspeil_apps::AppEntry;
use livspeil_shell_messages::{Ask, AskId, Refusal};
use livspeil_ui_core::{App, Model, View};
use livspeil_ui_widgets::{Env, Picker, PickerItem, Toast, ToastTone, Toasts};

pub use recents::{Recents, recents_path};

use crate::apps::{Apps, SharedApps};
use crate::{Core, ask};
use rank::rank;

/// What the launcher says where no app can be started.
const NOT_HERE: &str = "Apps start only in nested Live";

/// Shown for an app that installs no icon of its own, or none yet read.
const NO_ICON: &str = "filled/bx-window";

/// What its toasts are about.
const SUBJECT: &str = "starting an app";

/// What it offers, shared with the picker's callbacks.
struct Offer {
    apps: SharedApps,
    recents: Recents,
    /// The rows last shown, in order, each with its app's id.
    rows: Vec<(PickerItem, String)>,
}

impl Offer {
    fn find(&mut self, query: &str) -> Vec<PickerItem> {
        let apps = &mut *self.apps.borrow_mut();
        apps.take_icons();
        let entries = apps.entries();
        self.rows = rank(entries, query, self.recents.ids())
            .into_iter()
            .map(|i| (row(&entries[i], apps), entries[i].id.clone()))
            .collect();
        self.rows.iter().map(|(row, _)| row.clone()).collect()
    }
}

/// The row of `app`: its own icon, its name, and its generic name (or its
/// program).
fn row(app: &AppEntry, apps: &Apps) -> PickerItem {
    let detail = if app.generic_name.is_empty() {
        app.exec.first().cloned().unwrap_or_default()
    } else {
        app.generic_name.clone()
    };
    let row = PickerItem::new(app.name.clone(), detail);
    match apps.icon(&app.id) {
        Some(icon) => row.image(icon.clone()),
        None => row.icon(NO_ICON),
    }
}

/// An app the core was asked to start.
struct Starting {
    ask: AskId,
    id: String,
    name: String,
}

struct State {
    offer: Rc<RefCell<Offer>>,
    /// No answer yet; at most as many as the core lets wait.
    starting: Vec<Starting>,
    closing: Closing,
}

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
    picker: Picker,
    state: Model<State>,
    toasts: View<Toasts>,
}

impl Launcher {
    pub(crate) fn mount(
        app: &mut App,
        env: &Env,
        core: Model<Core>,
        apps: SharedApps,
        toasts: View<Toasts>,
    ) -> Launcher {
        let offer = Rc::new(RefCell::new(Offer {
            apps,
            recents: Recents::default(),
            rows: Vec::new(),
        }));
        let state = app.new_model(State {
            offer: Rc::clone(&offer),
            starting: Vec::new(),
            closing: Closing::No,
        });
        let source = {
            let offer = Rc::clone(&offer);
            move |query: &str| offer.borrow_mut().find(query)
        };
        let on_pick = move |picked: &PickerItem, app: &mut App| {
            // Two rows that look the same are as good as each other.
            let id = (offer.borrow().rows.iter())
                .find(|(row, _)| row == picked)
                .map(|(_, id)| id.clone());
            if let Some(id) = id {
                start(app, core, state, toasts, id, &picked.label);
            }
        };
        let picker = Picker::new(app, env, "launcher", "Apps", source, on_pick);
        picker.set_hints(app, "Search apps", "No app matches");
        picker.float(app);
        picker.on_close(app, move |app| closed(app, core, state));
        Launcher {
            core,
            picker,
            state,
            toasts,
        }
    }

    /// Put the apps launched last first, and remember launches there.
    pub(crate) fn set_recents(self, app: &App, recents: Recents) {
        self.state.read(app).offer.borrow_mut().recents = recents;
    }

    /// The apps launched last, most recent first.
    pub(crate) fn recents(self, app: &App) -> Vec<String> {
        let offer = self.state.read(app).offer.borrow();
        offer.recents.ids().to_vec()
    }

    /// Whether it is shown.
    pub(crate) fn is_open(self, app: &App) -> bool {
        self.picker.is_open(app)
    }

    /// Open or close it as the core says. `refresh` looks for apps installed
    /// or removed meanwhile, before it opens.
    pub(crate) fn follow(self, app: &mut App, refresh: impl FnOnce(&mut App)) {
        let Some(state) = self.core.read(app).end.state() else {
            return;
        };
        let (open, starts_apps) = (state.launcher, state.starts_apps);
        let closing = self.state.read(app).closing;
        if closing == Closing::Wanted {
            closed(app, self.core, self.state);
        }
        if closing != Closing::No || open == self.is_open(app) {
            return;
        }
        if open {
            refresh(app);
            let note = if starts_apps { "" } else { NOT_HERE };
            self.picker.set_note(app, note);
            self.picker.open(app);
        } else {
            self.picker.close(app);
        }
    }

    /// The core answered `ask`; whether it was the launcher's.
    pub(crate) fn answered(self, app: &mut App, ask: AskId, result: &Result<(), Refusal>) -> bool {
        let (closing, starting) = self.state.update(app, |s, _| {
            let closing = s.closing == Closing::Asked(ask);
            if closing {
                s.closing = Closing::No;
            }
            let starting = s.starting.iter().position(|s| s.ask == ask);
            (closing, starting.map(|at| s.starting.remove(at)))
        });
        let Some(app_asked) = starting else {
            return closing;
        };
        match result {
            Ok(()) => {
                let offer = Rc::clone(&self.state.read(app).offer);
                offer.borrow_mut().recents.note(&app_asked.id);
                Toasts::dismiss_about(self.toasts, app, SUBJECT);
            }
            Err(refusal) => {
                Toasts::show(self.toasts, app, not_started(&app_asked.name, refusal));
            }
        }
        true
    }
}

/// What the person is told when `name` did not start.
fn not_started(name: &str, refusal: &Refusal) -> Toast {
    let toast = match refusal {
        Refusal::NotHere => Toast::new(format!("{NOT_HERE} (make nested)")),
        why => Toast::new(format!("{name}: {why}")).title("App not started"),
    };
    toast.tone(ToastTone::Warning).about(SUBJECT)
}

/// Ask the core to start the app `id`, called `name`.
fn start(
    app: &mut App,
    core: Model<Core>,
    state: Model<State>,
    toasts: View<Toasts>,
    id: String,
    name: &str,
) {
    match ask(app, core, Ask::Start(id.clone())) {
        Ok(ask) => {
            let name = name.to_owned();
            state.update(app, |s, _| s.starting.push(Starting { ask, id, name }));
        }
        Err(refusal) => {
            Toasts::show(toasts, app, not_started(name, &refusal));
        }
    }
}

/// It closed. If that was not the core's word, the core is asked to agree.
fn closed(app: &mut App, core: Model<Core>, state: Model<State>) {
    let open = core.read(app).end.state().is_some_and(|s| s.launcher);
    let closing = if open {
        ask(app, core, Ask::ShowLauncher(false)).map_or(Closing::Wanted, Closing::Asked)
    } else {
        Closing::No
    };
    state.update(app, |s, _| s.closing = closing);
}

#[cfg(test)]
mod tests;
