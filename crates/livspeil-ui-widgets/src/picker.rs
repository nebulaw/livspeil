// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: MPL-2.0

//! [`Picker`]: choose one of many by typing part of its name.

use livspeil_ui_core::{App, SharedString, View};

use crate::dialog::Dialog;
use crate::env::Env;
use crate::search_list::{ListLook, PickerItem, SearchList};

/// Width of a picker in a dialog; one that floats has the launcher's.
const WIDTH: f32 = 680.0;

/// A modal list narrowed by typing: a [`SearchList`] in a [`Dialog`].
///
/// - Opens with the keyboard in the query field and an empty query.
/// - Escape closes it. Choosing closes it, returns focus to what had it,
///   then calls the callback with the item.
/// - The panel's height follows the matches; the opening itself is never
///   height-animated.
/// - [`Picker::float`] makes it a search panel near the top (a
///   launcher); [`Picker::set_rows`] and [`Picker::set_note`] change how
///   many rows show and add a line under them.
///
/// Its elements are named as the [`SearchList`]'s.
#[derive(Debug, Clone, Copy)]
pub struct Picker {
    dialog: View<Dialog>,
    list: SearchList,
}

impl Picker {
    /// A picker titled `title` over what `source` offers; `on_pick` gets the
    /// chosen item. `name` prefixes its element names.
    pub fn new(
        app: &mut App,
        env: &Env,
        name: &'static str,
        title: impl Into<SharedString>,
        source: impl Fn(&str) -> Vec<PickerItem> + 'static,
        on_pick: impl Fn(&PickerItem, &mut App) + 'static,
    ) -> Picker {
        let dialog = app.new_view(Dialog::new(env, title).width(WIDTH).dismiss_on_scrim(true));
        // Releasing the dialog releases the whole picker.
        let list = SearchList::new(app, env, dialog.id(), name, source, move |item, app| {
            if dialog.read(app).is_open() {
                Dialog::close(dialog, app);
                on_pick(item, app);
            }
        });
        dialog.update(app, |d, _| {
            d.set_content(
                move |app| list.height(app),
                move |_| list.element().key("body"),
            );
        });
        Picker { dialog, list }
    }

    /// [`SearchList::set_hints`].
    pub fn set_hints(
        self,
        app: &mut App,
        placeholder: impl Into<SharedString>,
        nothing: impl Into<SharedString>,
    ) {
        self.list.set_hints(app, placeholder, nothing);
    }

    /// Float near the top of the window, as a launcher does
    /// ([`Dialog::floating`]): no title drawn, a dimmed scrim (a press on it
    /// closes the picker), a short fade and scale. Its look is the theme's
    /// `[components.launcher]` and its list's [`ListLook::Panel`].
    pub fn float(self, app: &mut App) {
        self.dialog.update(app, |d, cx| {
            d.set_floating();
            cx.notify();
        });
        self.list.set_look(app, ListLook::Panel);
    }

    /// Call `f` each time it closes, whatever closed it; before the callback
    /// that gets the chosen item.
    pub fn on_close(self, app: &mut App, f: impl Fn(&mut App) + 'static) {
        self.dialog.update(app, |d, _| d.set_on_close(f));
    }

    /// [`SearchList::set_rows`].
    pub fn set_rows(self, app: &mut App, rows: usize) {
        self.list.set_rows(app, rows);
    }

    /// [`SearchList::set_note`].
    pub fn set_note(self, app: &mut App, note: impl Into<SharedString>) {
        self.list.set_note(app, note);
    }

    /// Open with an empty query and the keyboard in it.
    pub fn open(self, app: &mut App) {
        self.list.reset(app, "");
        Dialog::open(self.dialog, app, None);
        let query = self.list.query_name(app);
        Dialog::focus_content(self.dialog, app, query);
    }

    /// Close without choosing.
    pub fn close(self, app: &mut App) {
        Dialog::close(self.dialog, app);
    }

    /// Whether it is open.
    #[must_use]
    pub fn is_open(self, app: &App) -> bool {
        self.dialog.read(app).is_open()
    }
}
