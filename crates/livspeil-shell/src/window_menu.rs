// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! A menu of the actions of `livspeil-shell-messages`.

use std::rc::Rc;

use livspeil_shell_messages::{Action, Ask, Entry};
use livspeil_ui_core::App;
use livspeil_ui_widgets::{Menu, MenuItem, shortcut_for_as};

/// A menu that offers `entries`, with the keys that do the same, and gives
/// what is chosen to `ask`.
pub fn menu(app: &App, entries: Vec<Entry>, ask: impl Fn(&mut App, Ask) + 'static) -> Menu {
    let ask = Rc::new(ask);
    let item = |action: Action| {
        let (ask, wanted) = (Rc::clone(&ask), action.ask);
        let item = MenuItem::new(action.label).on_select(move |app| ask(app, wanted.clone()));
        let keys = action.key.as_deref();
        match keys.and_then(|key| shortcut_for_as(app.keymap(), key, app.key_labels())) {
            Some(keys) => item.shortcut(keys),
            None => item,
        }
    };
    let mut menu = Menu::new();
    for entry in entries {
        menu = match entry {
            Entry::Do(action) => menu.item(item(action)),
            Entry::Separator => menu.separator(),
            Entry::More(label, actions) => {
                let more = actions
                    .into_iter()
                    .fold(Menu::new(), |m, a| m.item(item(a)));
                menu.submenu(label, more)
            }
        };
    }
    menu
}
