// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: MPL-2.0

//! Menus: [`Menu`] (items, separators, submenus), the open-menu view
//! [`MenuPopup`] (Glass levels in the overlay layer, keyboard navigation,
//! submenu hover intent), [`MenuBar`] and [`ContextMenu`].

mod bar;
mod context;
mod level;
mod place;
mod popup;
mod shortcut;

use std::fmt;
use std::rc::Rc;

use livspeil_ui_core::{App, SharedString};

pub use bar::MenuBar;
pub use context::ContextMenu;
pub use place::{MenuAnchor, place_below, place_below_trailing, place_menu, place_submenu};
pub(crate) use popup::key_elsewhere;
pub use popup::{
    MenuPopup, SUBMENU_DELAY, close_menu, open_menu, open_menu_by_keyboard, open_menu_on_rest,
};
pub use shortcut::{format_keystroke, format_keystroke_as, shortcut_for, shortcut_for_as};

/// Called when an item is chosen (after the menu closed).
pub type MenuCallback = Rc<dyn Fn(&mut App)>;

/// A menu item.
#[derive(Clone)]
pub struct MenuItem {
    label: SharedString,
    shortcut: Option<SharedString>,
    action: Option<SharedString>,
    checked: Option<bool>,
    icon: Option<SharedString>,
    disabled: bool,
    on_select: Option<MenuCallback>,
}

impl fmt::Debug for MenuItem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MenuItem")
            .field("label", &self.label)
            .field("action", &self.action)
            .field("checked", &self.checked)
            .field("icon", &self.icon)
            .field("disabled", &self.disabled)
            .finish_non_exhaustive()
    }
}

impl MenuItem {
    /// An item.
    #[must_use]
    pub fn new(label: impl Into<SharedString>) -> Self {
        MenuItem {
            label: label.into(),
            shortcut: None,
            action: None,
            checked: None,
            icon: None,
            disabled: false,
            on_select: None,
        }
    }

    /// Dispatch this keymap action when chosen; its global binding is
    /// shown as the shortcut (unless [`MenuItem::shortcut`] is set).
    #[must_use]
    pub fn action(mut self, action: impl Into<SharedString>) -> Self {
        self.action = Some(action.into());
        self
    }

    /// Shortcut text shown on the right.
    #[must_use]
    pub fn shortcut(mut self, s: impl Into<SharedString>) -> Self {
        self.shortcut = Some(s.into());
        self
    }

    /// Show the icon `name` (a Boxicons name) before the label, in the
    /// check-mark column. Check-mark items ([`MenuItem::checked`]) show
    /// only their check mark.
    #[must_use]
    pub fn icon(mut self, name: impl Into<SharedString>) -> Self {
        self.icon = Some(name.into());
        self
    }

    /// A check-mark item in state `on`.
    #[must_use]
    pub fn checked(mut self, on: bool) -> Self {
        self.checked = Some(on);
        self
    }

    /// Disable.
    #[must_use]
    pub fn disabled(mut self, d: bool) -> Self {
        self.disabled = d;
        self
    }

    /// Run `f` when chosen.
    #[must_use]
    pub fn on_select(mut self, f: impl Fn(&mut App) + 'static) -> Self {
        self.on_select = Some(Rc::new(f));
        self
    }

    /// The label.
    #[must_use]
    pub fn label(&self) -> &str {
        &self.label
    }
}

/// One row of a menu.
#[derive(Clone, Debug)]
pub enum MenuEntry {
    /// An item.
    Item(MenuItem),
    /// A separator line.
    Separator,
    /// An item opening a submenu.
    Submenu {
        /// Label.
        label: SharedString,
        /// The submenu.
        menu: Rc<Menu>,
        /// Disabled.
        disabled: bool,
    },
}

impl MenuEntry {
    fn label(&self) -> &str {
        match self {
            MenuEntry::Item(i) => &i.label,
            MenuEntry::Submenu { label, .. } => label,
            MenuEntry::Separator => "",
        }
    }

    fn enabled(&self) -> bool {
        match self {
            MenuEntry::Item(i) => !i.disabled,
            MenuEntry::Submenu { disabled, .. } => !disabled,
            MenuEntry::Separator => false,
        }
    }
}

/// A menu: items, separators and submenus.
#[derive(Clone, Debug, Default)]
pub struct Menu {
    /// The rows.
    pub entries: Vec<MenuEntry>,
}

impl Menu {
    /// An empty menu.
    #[must_use]
    pub fn new() -> Self {
        Menu::default()
    }

    /// Add an item.
    #[must_use]
    pub fn item(mut self, item: MenuItem) -> Self {
        self.entries.push(MenuEntry::Item(item));
        self
    }

    /// Add a separator.
    #[must_use]
    pub fn separator(mut self) -> Self {
        self.entries.push(MenuEntry::Separator);
        self
    }

    /// Add a submenu.
    #[must_use]
    pub fn submenu(mut self, label: impl Into<SharedString>, menu: Menu) -> Self {
        self.entries.push(MenuEntry::Submenu {
            label: label.into(),
            menu: Rc::new(menu),
            disabled: false,
        });
        self
    }

    fn enabled(&self) -> Vec<bool> {
        self.entries.iter().map(MenuEntry::enabled).collect()
    }
}
