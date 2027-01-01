// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! What every part of the Settings app reads and does: where it is, the
//! values, the controls, and the few things the person does (go to a pane,
//! go back, search, change or reset a setting).

use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use livspeil_settings::{Pane, Setting, Value};
use livspeil_ui_core::{App, Model, View};
use livspeil_ui_layout::{Rect, Vec2};
use livspeil_ui_widgets::{Env, ScrollView, TextField};

use super::accent::Colour;
use super::archive::Archive;
use super::controls::Controls;
use super::fonts::FontMenu;
use super::nav::Nav;
use super::rules::RulesUi;
use super::shortcuts::Shortcuts;
use super::values::Values;
use crate::HostMode;
use crate::builtin::Poke;

/// How long a row found by search or a link stays lit.
const FLASH: Duration = Duration::from_millis(1400);

/// The name of the pane's column, the scroll view's content.
pub(super) const COLUMN_NAME: &str = "settings-column";

/// What the parts of the app share.
#[derive(Clone)]
pub(super) struct Shared {
    pub(super) nav: Model<Nav>,
    pub(super) values: Model<Values>,
    pub(super) controls: Rc<Controls>,
    pub(super) host: HostMode,
    pub(super) env: Env,
    pub(super) scroll: View<ScrollView>,
    pub(super) search: View<TextField>,
    pub(super) colour: Colour,
    /// The menu of font families.
    pub(super) fonts: FontMenu,
    pub(super) rules: RulesUi,
    pub(super) shortcuts: Rc<Shortcuts>,
    /// Export, import and resetting everything.
    pub(super) archive: Archive,
    /// The window's title its client is to send, when it changed.
    pub(super) title: Rc<RefCell<Option<String>>>,
    pub(super) poke: Poke,
}

impl Shared {
    /// Show `pane`, with the row of `flash` lit and brought into view.
    pub(super) fn go(&self, app: &mut App, pane: &'static Pane, flash: Option<&'static str>) {
        let searched = self.nav.read(app).searching();
        self.nav.update(app, |nav, cx| {
            nav.go(pane, flash);
            cx.notify();
        });
        if searched {
            self.search.update(app, |field, cx| {
                field.set_text("");
                cx.notify();
            });
        }
        self.shown(app);
    }

    /// Show the pane seen before.
    pub(super) fn back(&self, app: &mut App) {
        if self.nav.update(app, |nav, cx| {
            cx.notify();
            nav.back()
        }) {
            self.shown(app);
        }
    }

    /// Show the pane left by going back.
    pub(super) fn forward(&self, app: &mut App) {
        if self.nav.update(app, |nav, cx| {
            cx.notify();
            nav.forward()
        }) {
            self.shown(app);
        }
    }

    /// Search for `query`, as it is typed.
    pub(super) fn search_for(&self, app: &mut App, query: &str) {
        self.nav.update(app, |nav, cx| {
            nav.set_query(query);
            cx.notify();
        });
        ScrollView::jump_to(self.scroll, app, Vec2::ZERO);
        self.retitle(app);
    }

    /// Set `setting` to `value` in its file.
    pub(super) fn set(&self, app: &mut App, setting: &'static Setting, value: Value) {
        self.values.update(app, |values, cx| {
            values.set(setting, &value);
            cx.notify();
        });
    }

    /// Remove `setting`'s key from its file.
    pub(super) fn reset(&self, app: &mut App, setting: &'static Setting) {
        self.values.update(app, |values, cx| {
            values.reset(setting);
            cx.notify();
        });
    }

    /// Hold the keys shown, or not.
    pub(super) fn show_keys(&self, app: &mut App, on: bool) {
        if self.nav.read(app).show_keys() != on {
            self.nav.update(app, |nav, cx| {
                nav.set_show_keys(on);
                cx.notify();
            });
        }
    }

    /// A pane was chosen: the window says its name, and the pane is seen
    /// from its top, or around the row that is lit.
    fn shown(&self, app: &mut App) {
        self.retitle(app);
        let Some(key) = self.nav.read(app).flash() else {
            ScrollView::jump_to(self.scroll, app, Vec2::ZERO);
            return;
        };
        let scroll = self.scroll;
        app.after_layout(move |app| bring_into_view(app, scroll, key));
        let nav = self.nav;
        app.at(Instant::now() + FLASH, nav.id(), "flash", move |app| {
            nav.update(app, |nav, cx| {
                if nav.flash() == Some(key) {
                    nav.set_flash(None);
                    cx.notify();
                }
            });
        });
    }

    /// Have the window say what is shown.
    fn retitle(&self, app: &mut App) {
        let title = self.nav.read(app).title().to_owned();
        *self.title.borrow_mut() = Some(title);
        self.poke.poke(app);
    }
}

/// The element name of `setting`'s row.
pub(super) fn row_name(key: &str) -> String {
    format!("setting:{key}")
}

/// Scroll so that the row of `key` is in the middle of the view.
fn bring_into_view(app: &mut App, scroll: View<ScrollView>, key: &str) {
    let found = app.find(&row_name(key)).zip(app.find(COLUMN_NAME));
    let Some(row) = found.and_then(|(row, column)| app.bounds_within(row, column)) else {
        return;
    };
    let seen = app
        .find(&ScrollView::element_name(&scroll, app))
        .and_then(|view| app.bounds(view))
        .map_or(row.height, |view| view.height);
    let around = ((seen - row.height) / 2.0).max(0.0);
    let rect = Rect::new(row.x, row.y - around, row.width, row.height + 2.0 * around);
    ScrollView::jump_into_view(scroll, app, rect);
}
