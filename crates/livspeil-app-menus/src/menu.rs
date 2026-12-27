// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! What is in an app's menus.

/// The menus of a window, whole: what was heard before is no longer so.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WindowMenus {
    /// The window, by the number it was shown by.
    pub window: u64,
    /// The bar's titles, each a [`Row::Submenu`] (an app may put a plain item
    /// there too). None when the app has no menus to show.
    pub menus: Vec<Row>,
}

/// One item of an app's menus. It stays the same item for as long as the app
/// calls it so.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ItemId {
    /// Which menus: numbers are the app's own, and two apps use the same.
    pub(crate) tree: u32,
    pub(crate) item: i32,
}

impl ItemId {
    /// Item `item` of the menus called `tree`.
    #[must_use]
    pub fn new(tree: u32, item: i32) -> ItemId {
        ItemId { tree, item }
    }

    /// Both as one number.
    #[must_use]
    pub fn number(self) -> u64 {
        u64::from(self.tree) << 32 | u64::from(self.item.cast_unsigned())
    }
}

/// One row of a menu.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Row {
    /// Something to choose.
    Item(Item),
    /// A line.
    Separator,
    /// A menu.
    Submenu {
        /// To open and close it.
        id: ItemId,
        /// Its words.
        label: String,
        /// Whether it can be opened.
        enabled: bool,
        /// What is in it.
        rows: Rows,
    },
}

/// Something to choose.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    /// To choose it.
    pub id: ItemId,
    /// Its words.
    pub label: String,
    /// Whether it can be chosen.
    pub enabled: bool,
    /// Whether it is ticked, if it is one that can be.
    pub checked: Option<bool>,
    /// The keys that do the same.
    pub keys: Option<Keys>,
}

/// What is in a submenu.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Rows {
    /// Not known: apps fill a menu when it is opened.
    Waiting,
    /// Not known, and the app does not answer.
    Silent,
    /// This, which may be nothing.
    Known(Vec<Row>),
}

/// Keys pressed together.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Keys {
    /// Control is one of them.
    pub ctrl: bool,
    /// Alt is.
    pub alt: bool,
    /// Shift is.
    pub shift: bool,
    /// The logo key is.
    pub logo: bool,
    /// The last one, by its X11 name in small letters (`n`, `f5`, `page_up`).
    pub key: String,
}
