// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Apps the person starts, from wherever in the shell: what is told when one
//! does not, which were started last, and which are still on their way.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;
use std::time::{Duration, Instant};

use livspeil_shell_messages::{Ask, AskId, Refusal};
use livspeil_ui_core::{App, EntityId, Model, View};
use livspeil_ui_widgets::{Toast, ToastTone, Toasts};

use crate::launcher::Recents;
use crate::{Core, ask};

/// What is said where installed apps cannot be started: the apps built
/// into the desktop (Settings) start in every host.
pub(crate) const NOT_HERE: &str = "Installed apps start only in nested Live";

/// What its toasts are about.
const SUBJECT: &str = "starting an app";

/// How long an app is on its way at most: one that opens no window by then has
/// none, or its window belongs to another app.
const PATIENCE: Duration = Duration::from_secs(10);

/// The apps started last, shared with what offers them.
pub(crate) type SharedRecents = Rc<RefCell<Recents>>;

/// An app the core was asked to start, and has not answered yet.
#[derive(Debug)]
struct Asked {
    ask: AskId,
    id: String,
    name: String,
}

/// An app that was started, and what tells that it is there.
#[derive(Clone, Copy, Debug)]
struct Waiting {
    /// It had this many windows before.
    windows: usize,
    until: Instant,
}

#[derive(Debug, Default)]
struct State {
    recents: SharedRecents,
    /// At most as many as the core lets wait.
    asked: Vec<Asked>,
    waiting: BTreeMap<String, Waiting>,
    /// How many windows each installed app has.
    windows: BTreeMap<String, usize>,
}

/// Starts apps: a handle.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Starts {
    core: Model<Core>,
    state: Model<State>,
    toasts: View<Toasts>,
}

impl Starts {
    pub(crate) fn mount(app: &mut App, core: Model<Core>, toasts: View<Toasts>) -> Starts {
        let state = app.new_model(State::default());
        Starts {
            core,
            state,
            toasts,
        }
    }

    /// Watch this to hear that another app is on its way, or no longer.
    pub(crate) fn id(self) -> EntityId {
        self.state.id()
    }

    pub(crate) fn recents(self, app: &App) -> SharedRecents {
        Rc::clone(&self.state.read(app).recents)
    }

    /// Ask the core to start the app `id`, called `name`.
    pub(crate) fn start(self, app: &mut App, id: &str, name: &str) {
        match ask(app, self.core, Ask::Start(id.to_owned())) {
            Ok(ask) => {
                let (id, name) = (id.to_owned(), name.to_owned());
                self.state.update(app, |s, cx| {
                    s.asked.push(Asked { ask, id, name });
                    cx.notify();
                });
            }
            Err(refusal) => {
                Toasts::show(self.toasts, app, not_started(name, &refusal));
            }
        }
    }

    /// The core answered `ask`; whether that was to start an app.
    pub(crate) fn answered(self, app: &mut App, ask: AskId, result: &Result<(), Refusal>) -> bool {
        let asked = self.state.update(app, |s, cx| {
            let at = s.asked.iter().position(|a| a.ask == ask)?;
            cx.notify();
            let asked = s.asked.remove(at);
            if result.is_ok() {
                s.recents.borrow_mut().note(&asked.id);
                let windows = s.windows.get(&asked.id).copied().unwrap_or(0);
                let until = Instant::now() + PATIENCE;
                s.waiting
                    .insert(asked.id.clone(), Waiting { windows, until });
            }
            Some(asked)
        });
        let Some(asked) = asked else {
            return false;
        };
        match result {
            Ok(()) => {
                Toasts::dismiss_about(self.toasts, app, SUBJECT);
                self.look_later(app);
            }
            Err(refusal) => {
                Toasts::show(self.toasts, app, not_started(&asked.name, refusal));
            }
        }
        true
    }

    /// The installed apps have so many `windows`: one with a new one is there.
    pub(crate) fn saw(self, app: &mut App, windows: BTreeMap<String, usize>) {
        self.state.update(app, |s, cx| {
            s.windows = windows;
            let (before, seen) = (s.waiting.len(), &s.windows);
            s.waiting.retain(|id, w| {
                let now = seen.get(id).copied().unwrap_or(0);
                // One of its windows may close meanwhile.
                w.windows = w.windows.min(now);
                now <= w.windows
            });
            if s.waiting.len() != before {
                cx.notify();
            }
        });
    }

    /// Notices stand on what is `room` high at the bottom of the screen.
    pub(crate) fn set_floor(self, app: &mut App, room: u16) {
        Toasts::set_floor(self.toasts, app, f32::from(room));
    }

    /// The apps on their way.
    pub(crate) fn on_their_way(self, app: &App) -> BTreeSet<String> {
        let s = self.state.read(app);
        let asked = s.asked.iter().map(|a| a.id.clone());
        asked.chain(s.waiting.keys().cloned()).collect()
    }

    /// Give up on the first that takes too long, when it does.
    fn look_later(self, app: &mut App) {
        let waiting = self.state.read(app).waiting.values();
        let Some(first) = waiting.map(|w| w.until).min() else {
            return;
        };
        app.at(first, self.state.id(), "patience", move |app| {
            self.state.update(app, |s, cx| {
                s.waiting.retain(|_, w| w.until > first);
                cx.notify();
            });
            self.look_later(app);
        });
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
