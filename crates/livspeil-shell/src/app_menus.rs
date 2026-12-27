// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The menus of the app with the keyboard, for the bar: which are known, and
//! how they look as menus of the interface kit.

use std::collections::HashMap;
use std::rc::Rc;

use livspeil_app_menus::{AppMenus, Command, Item, ItemId, Keys, Row, Rows};
use livspeil_desk::{MenuPlace, SurfaceId};
use livspeil_shell_messages::{State, Window};
use livspeil_ui_core::{App, Keystroke, Model};
use livspeil_ui_widgets::{Menu, MenuEntry, MenuItem, format_keystroke_as};

use crate::Core;

/// What was heard of the windows' menus. They are kept while other windows
/// have the keyboard, so that they are there at once when one is back.
#[derive(Debug, Default)]
pub(crate) struct Known {
    service: Option<AppMenus>,
    /// The window the service was asked for.
    asked: Option<(SurfaceId, MenuPlace)>,
    menus: HashMap<u64, Vec<Row>>,
}

impl Known {
    /// Hear of menus from `service` from now on.
    pub(crate) fn set_service(&mut self, service: AppMenus) {
        *self = Known {
            service: Some(service),
            ..Known::default()
        };
    }

    /// Ask for the menus of the window with the keyboard, and forget those of
    /// windows that are gone.
    pub(crate) fn follow(&mut self, state: &State) {
        let Some(service) = &self.service else {
            return;
        };
        let place = |w: &Window| Some((w.id, w.menu.clone()?));
        let now = state.focused().and_then(place);
        if now != self.asked {
            let show = now.clone().map(|(window, place)| (window.bits(), place));
            service.ask(Command::Show(show));
            self.asked = now;
        }
        if !self.menus.is_empty() {
            let has = |id: u64| {
                let mut windows = state.windows.iter();
                windows.any(|w| w.id.bits() == id && w.menu.is_some())
            };
            self.menus.retain(|id, _| has(*id));
        }
    }

    /// Take over what the service told; whether it was anything.
    pub(crate) fn hear(&mut self) -> bool {
        let Some(told) = self.service.as_ref().and_then(AppMenus::hear) else {
            return false;
        };
        self.menus.insert(told.window, told.menus);
        true
    }

    /// The menus of `window`, as far as they are known.
    pub(crate) fn of(&self, window: SurfaceId) -> &[Row] {
        self.menus.get(&window.bits()).map_or(&[], Vec::as_slice)
    }

    fn ask(&self, command: Command) {
        if let Some(service) = &self.service {
            service.ask(command);
        }
    }
}

/// One of an app's menus in the bar.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Titled {
    pub(crate) title: String,
    /// None for an item an app put in its bar by itself.
    id: Option<ItemId>,
    rows: Rows,
    enabled: bool,
}

impl Titled {
    /// The menus in an app's bar.
    pub(crate) fn all(menus: &[Row]) -> Vec<Titled> {
        let titled = |row: &Row| match row {
            Row::Submenu {
                id,
                label,
                enabled,
                rows,
            } => Some(Titled {
                title: label.clone(),
                id: Some(*id),
                rows: rows.clone(),
                enabled: *enabled,
            }),
            Row::Item(item) => Some(Titled {
                title: item.label.clone(),
                id: None,
                rows: Rows::Known(vec![row.clone()]),
                enabled: item.enabled,
            }),
            Row::Separator => None,
        };
        menus.iter().filter_map(titled).collect()
    }

    /// It as a menu.
    pub(crate) fn menu(&self, app: &App, core: Model<Core>) -> Menu {
        menu(app, core, self.id, &self.rows)
    }

    /// Some of them as one menu, for when there is no room for each.
    pub(crate) fn folded(app: &App, core: Model<Core>, menus: &[Titled]) -> Menu {
        let mut folded = Menu::new();
        folded.entries = (menus.iter())
            .map(|m| submenu(&m.title, m.enabled, m.menu(app, core)))
            .collect();
        folded
    }
}

fn submenu(label: &str, enabled: bool, menu: Menu) -> MenuEntry {
    MenuEntry::Submenu {
        label: label.to_owned().into(),
        menu: Rc::new(menu),
        disabled: !enabled,
    }
}

/// The menu `id` with `rows`. Its app hears when it is opened and closed, and
/// what is chosen.
fn menu(app: &App, core: Model<Core>, id: Option<ItemId>, rows: &Rows) -> Menu {
    let mut menu = Menu::new();
    if let Some(id) = id {
        menu = menu.on_show(id.number(), move |app, shown| {
            let command = if shown { Command::Open } else { Command::Close };
            core.read(app).app_menus.ask(command(id));
        });
    }
    let says = |menu: Menu, words: &'static str| menu.item(MenuItem::new(words).disabled(true));
    match rows {
        // It is seen as soon as there is something in it.
        Rows::Waiting => menu,
        Rows::Silent => says(menu, "The app is not answering"),
        Rows::Known(rows) if rows.is_empty() => says(menu, "Empty"),
        Rows::Known(rows) => rows.iter().fold(menu, |menu, row| match row {
            Row::Separator => menu.separator(),
            Row::Item(it) => menu.item(item(app, core, it)),
            Row::Submenu {
                id,
                label,
                enabled,
                rows,
            } => {
                let mut menu = menu;
                let sub = self::menu(app, core, Some(*id), rows);
                menu.entries.push(submenu(label, *enabled, sub));
                menu
            }
        }),
    }
}

fn item(app: &App, core: Model<Core>, it: &Item) -> MenuItem {
    let id = it.id;
    let mut item = MenuItem::new(it.label.clone())
        .disabled(!it.enabled)
        .on_select(move |app| core.read(app).app_menus.ask(Command::Choose(id)));
    if let Some(on) = it.checked {
        item = item.checked(on);
    }
    match it.keys.as_ref().and_then(keystroke) {
        Some(keys) => item.shortcut(format_keystroke_as(&keys, app.key_labels())),
        None => item,
    }
}

/// `keys` as the interface kit has them. Those it has no name for are not
/// shown.
fn keystroke(keys: &Keys) -> Option<Keystroke> {
    let key = match keys.key.as_str() {
        "page_up" | "prior" => "pageup",
        "page_down" | "next" => "pagedown",
        "plus" => "+",
        "minus" => "-",
        "equal" => "=",
        "comma" => ",",
        "period" => ".",
        "slash" => "/",
        "backslash" => "\\",
        "semicolon" => ";",
        "apostrophe" => "'",
        "grave" => "`",
        "bracketleft" => "[",
        "bracketright" => "]",
        key => key,
    };
    let held = [
        (keys.ctrl, "ctrl-"),
        (keys.alt, "alt-"),
        (keys.shift, "shift-"),
        (keys.logo, "super-"),
    ];
    let mut text: String = held.iter().filter(|(on, _)| *on).map(|(_, m)| *m).collect();
    text.push_str(key);
    Keystroke::parse(&text).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_are_named_as_apps_name_them() {
        let keys = |ctrl, key: &str| Keys {
            ctrl,
            key: key.to_owned(),
            ..Keys::default()
        };
        let text = |k: Keys| keystroke(&k).map(|k| k.to_string());
        for (key, is) in [
            ("n", "ctrl-n"),
            ("minus", "ctrl--"),
            ("plus", "ctrl-+"),
            ("page_up", "ctrl-pageup"),
            ("f5", "ctrl-f5"),
        ] {
            assert_eq!(text(keys(true, key)).as_deref(), Some(is));
        }
        assert_eq!(text(keys(false, "f11")).as_deref(), Some("f11"));
        assert_eq!(text(keys(true, "xf86audiomute")), None);
    }
}
