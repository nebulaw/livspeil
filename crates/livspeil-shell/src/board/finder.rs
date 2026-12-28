// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! What the search of a board offers: the installed apps, by what is typed.

use std::cell::RefCell;
use std::rc::Rc;

use livspeil_apps::AppEntry;
use livspeil_ui_widgets::PickerItem;

use super::rank::rank;
use crate::apps::{Apps, SharedApps};
use crate::starts::SharedRecents;

/// Shown for an app that installs no icon of its own, or none yet read.
pub(crate) const NO_ICON: &str = "filled/bx-window";

/// The rows offered last, each with its app: shared by the search, which asks
/// for them, and what it calls with the one that is chosen.
#[derive(Clone)]
pub(crate) struct Finder {
    apps: SharedApps,
    recents: SharedRecents,
    rows: Rc<RefCell<Vec<(PickerItem, String)>>>,
}

impl Finder {
    pub(crate) fn new(apps: SharedApps, recents: SharedRecents) -> Finder {
        let rows = Rc::default();
        Finder {
            apps,
            recents,
            rows,
        }
    }

    /// The apps for `query`, the best first; with nothing typed those started
    /// last come first.
    pub(crate) fn find(&self, query: &str) -> Vec<PickerItem> {
        let apps = &mut *self.apps.borrow_mut();
        apps.take_icons();
        let entries = apps.entries();
        let rows: Vec<(PickerItem, String)> = rank(entries, query, self.recents.borrow().ids())
            .into_iter()
            .map(|i| (row(&entries[i], apps), entries[i].id.clone()))
            .collect();
        let shown = rows.iter().map(|(row, _)| row.clone()).collect();
        *self.rows.borrow_mut() = rows;
        shown
    }

    /// The app of the row `picked`. Two rows that look the same are as good as
    /// each other.
    pub(crate) fn app_of(&self, picked: &PickerItem) -> Option<String> {
        let rows = self.rows.borrow();
        let its = rows.iter().find(|(row, _)| row == picked);
        its.map(|(_, id)| id.clone())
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
