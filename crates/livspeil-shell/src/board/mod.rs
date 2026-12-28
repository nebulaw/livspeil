// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The board: what the dock and the launcher are (F14.2, D123).
//!
//! One component, set up twice. It shows one of its tabs, all apps or the
//! search, over the windows until something is chosen, Escape is pressed or a
//! press goes beside it; the keyboard is in it meanwhile and goes back to
//! where it was. What differs is a [`Setup`]:
//!
//! - [`LAUNCHER`]: a panel near the top of the screen that opens at the search.
//! - [`DOCK`]: at the bottom, on the row of apps that is always there; it
//!   opens at all apps ([`crate::dock`] has the row).

pub(crate) mod all;
pub(crate) mod cells;
pub(crate) mod finder;
pub(crate) mod kept;
pub(crate) mod place;
pub(crate) mod rank;

use livspeil_ui_core::{App, Element, Model, View};
use livspeil_ui_widgets::{Dialog, Env, ListLook, SearchList};

use all::AllApps;
use finder::Finder;

/// What a board is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Setup {
    pub(crate) place: Place,
    /// What it opens at.
    pub(crate) opens: Tab,
}

/// Where a board is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Place {
    /// A panel of its own near the top.
    Floating,
    /// On the dock's row, which draws it.
    OnTheRow,
}

/// What a board shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Tab {
    Apps,
    Search,
}

pub(crate) const LAUNCHER: Setup = Setup {
    place: Place::Floating,
    opens: Tab::Search,
};

pub(crate) const DOCK: Setup = Setup {
    place: Place::OnTheRow,
    opens: Tab::Apps,
};

/// A board: a handle.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Board {
    setup: Setup,
    dialog: View<Dialog>,
    search: SearchList,
    all: AllApps,
    /// The tab that is shown, or was before it closed.
    tab: Model<Tab>,
}

/// What a board needs to be made.
pub(crate) struct Parts<'a> {
    pub(crate) env: &'a Env,
    pub(crate) finder: Finder,
    /// Prefixes the names of its elements.
    pub(crate) name: &'static str,
}

impl Board {
    /// A closed board as `setup` says. `started` is called with the id and the
    /// name of an app chosen in the search, `all` has the apps of the other
    /// tab.
    pub(crate) fn mount(
        app: &mut App,
        setup: Setup,
        parts: Parts<'_>,
        all: AllApps,
        started: impl Fn(&mut App, &str, &str) + 'static,
    ) -> Board {
        let Parts { env, finder, name } = parts;
        let dialog = app.new_view(Dialog::new(env, "Apps").dismiss_on_scrim(true));
        let source = finder.clone();
        let find = move |query: &str| source.find(query);
        let search = SearchList::new(app, env, dialog.id(), name, find, move |picked, app| {
            if !dialog.read(app).is_open() {
                return;
            }
            Dialog::close(dialog, app);
            if let Some(id) = finder.app_of(picked) {
                started(app, &id, &picked.label);
            }
        });
        search.set_hints(app, "Search apps", "No app matches");
        search.set_look(app, ListLook::Panel);
        let tab = app.new_model(setup.opens);
        app.own(dialog.id(), tab.id());
        app.own(dialog.id(), all.id());
        let board = Board {
            setup,
            dialog,
            search,
            all,
            tab,
        };
        dialog.update(app, |d, _| match setup.place {
            Place::Floating => {
                d.set_floating();
                d.set_content(
                    move |app| board.height(app),
                    move |app| board.shown(app).key("body"),
                );
            }
            Place::OnTheRow => d.set_bare(),
        });
        board
    }

    /// Draw `content` in all of the window while it is open: for one on the
    /// row.
    pub(crate) fn set_content(self, app: &mut App, content: impl Fn(&App) -> Element + 'static) {
        self.dialog.update(app, |d, _| {
            d.set_content(|_| 0.0, content);
        });
    }

    /// Call `f` each time it closes, whatever closed it.
    pub(crate) fn on_close(self, app: &mut App, f: impl Fn(&mut App) + 'static) {
        self.dialog.update(app, |d, _| d.set_on_close(f));
    }

    /// A line under what the search found (`""`: none).
    pub(crate) fn set_note(self, app: &mut App, note: &'static str) {
        self.search.set_note(app, note);
    }

    /// The tab that is open.
    pub(crate) fn tab(self, app: &App) -> Option<Tab> {
        let open = self.dialog.read(app).is_open();
        open.then(|| *self.tab.read(app))
    }

    pub(crate) fn is_open(self, app: &App) -> bool {
        self.dialog.read(app).is_open()
    }

    /// Whether it is in the window: also while it goes.
    pub(crate) fn is_drawn(self, app: &App) -> bool {
        Dialog::is_drawn(self.dialog, app)
    }

    /// Open it at what its setup says.
    pub(crate) fn open(self, app: &mut App) {
        self.show(app, self.setup.opens, "");
    }

    /// Open it at `tab`, or go there, with `typed` in the search.
    pub(crate) fn show(self, app: &mut App, tab: Tab, typed: &str) {
        self.tab.update(app, |t, cx| {
            *t = tab;
            cx.notify();
        });
        let keyboard = match tab {
            Tab::Search => {
                self.search.reset(app, typed);
                self.search.query_name(app)
            }
            Tab::Apps => {
                self.all.reset(app);
                self.all.name().to_owned()
            }
        };
        if !self.is_open(app) {
            Dialog::open(self.dialog, app, None);
        }
        Dialog::focus_content(self.dialog, app, keyboard);
    }

    pub(crate) fn close(self, app: &mut App) {
        Dialog::close(self.dialog, app);
    }

    /// The tab that is shown, as wide as what it is put in.
    pub(crate) fn shown(self, app: &App) -> Element {
        match self.tab.read(app) {
            Tab::Search => self.search.element(),
            Tab::Apps => self.all.element(),
        }
    }

    /// All apps, for who draws the board.
    pub(crate) fn all(self) -> AllApps {
        self.all
    }

    /// Be `height` high at either tab.
    pub(crate) fn set_height(self, app: &mut App, height: f32) {
        self.search.set_height(app, Some(height));
    }

    fn height(self, app: &App) -> f32 {
        match self.tab.read(app) {
            Tab::Search => self.search.height(app),
            Tab::Apps => self.all.height(app),
        }
    }
}
