// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The Settings window's content: the whole window (its toolbar is the
//! window's bar, D126). One band at the top, a window handle, holds the
//! search over the sidebar and the toolbar over the pane, and keeps Live's
//! buttons free at the end they are at; below it the sidebar's list and the
//! pane, each scrolling on its own; and the window's keys. Made once, when
//! the app starts.

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;

use livspeil_desk::WindowButtons;
use livspeil_ui_core::{
    App, Element, EventCx, Key, KeyEvent, Phase, Render, View, ViewContext, div,
};
use livspeil_ui_widgets::{ScrollView, TextField};

use super::accent::Colour;
use super::archive::Archive;
use super::controls::Controls;
use super::fonts::FontMenu;
use super::nav::Nav;
use super::pane::column;
use super::rules::RulesUi;
use super::shared::Shared;
use super::shortcuts::Shortcuts;
use super::sidebar::{list, list_view, search_field, sidebar};
use super::toolbar::Toolbar;
use super::values::Values;
use crate::builtin::Home;
use crate::client::ButtonsPlace;
use crate::settings_exports::{EXPORTS, Exports};
use crate::settings_store::SettingsStore;

/// The window's content.
pub(super) struct SettingsWindow {
    shared: Shared,
    toolbar: View<Toolbar>,
    /// The sidebar's account and panes, which scroll under its search.
    list: View<ScrollView>,
    /// Where Live's buttons are over the window, as its client was told.
    buttons: Rc<Cell<Option<ButtonsPlace>>>,
}

impl SettingsWindow {
    /// The window of the settings in `store`, on the pane the file at
    /// `state` kept; `title` is where it leaves the title its client sends,
    /// `buttons` where its client leaves where Live's buttons are.
    pub(super) fn mount(
        home: &mut Home<'_>,
        store: SettingsStore,
        state: Option<PathBuf>,
        title: Rc<RefCell<Option<String>>>,
        buttons: Rc<Cell<Option<ButtonsPlace>>>,
    ) -> View<SettingsWindow> {
        // Exports are kept next to the app's state.
        let folder = state
            .as_ref()
            .and_then(|s| s.parent())
            .map(|d| d.join(EXPORTS));
        let exports = folder.map(|folder| Exports::new(store.clone(), folder));
        let live = home.live();
        let app = &mut *home.app;
        let nav = app.new_model(Nav::open(state));
        let values = app.new_model(Values::read(store));
        let colour = Colour::make(app, home.env, values);
        let fonts = FontMenu::make(app, home.env, values);
        let archive = Archive::make(app, home.env, exports, live);
        let search = app.new_view(search_field(home.env));
        let scroll = app.new_view(ScrollView::new(home.env, |_, _| div()).name("settings-scroll"));
        let sidebar_list = app.new_view(list_view(home.env));
        let controls = Controls::make(home, values);
        let rules = RulesUi::make(home.app, home.env);
        let shortcuts = Shortcuts::make(home, values);
        let shared = Shared {
            nav,
            values,
            controls,
            host: home.host,
            env: home.env.clone(),
            scroll,
            search,
            colour,
            fonts: fonts.clone(),
            rules,
            shortcuts,
            archive: archive.clone(),
            title,
            poke: home.poke(),
        };
        // The field and the column are made before what they share, which
        // holds them: what they do is given to them now.
        let typed = shared.clone();
        search.update(home.app, |field, _| {
            let built = std::mem::replace(field, TextField::new(&typed.env, ""));
            *field = built.on_change(move |text, app| typed.search_for(app, text));
        });
        rules.sheet.connect(home.app, &shared);
        let columns = shared.clone();
        scroll.update(home.app, |view, _| {
            view.set_content(move |app, _| column(app, &columns));
        });
        let listed = shared.clone();
        sidebar_list.update(home.app, |view, _| {
            view.set_content(move |app, _| list(app, &listed));
        });
        let toolbar = home.app.new_view(Toolbar {
            shared: shared.clone(),
        });
        let window = home.app.new_view(SettingsWindow {
            shared,
            toolbar,
            list: sidebar_list,
            buttons,
        });
        // A file changed, whoever changed it: read the values again.
        let read = home.settings_read();
        window.update(home.app, |_, cx| {
            cx.watch(read, move |app| {
                values.update(app, |values, cx| {
                    values.read_again();
                    cx.notify();
                });
            });
        });
        let owned = [
            nav.id(),
            values.id(),
            search.id(),
            scroll.id(),
            sidebar_list.id(),
            toolbar.id(),
            window.id(),
        ];
        let parts = colour.entities().into_iter().chain(rules.entities());
        let parts = parts.chain([fonts.entity()]);
        let parts = parts.chain(archive.entities());
        for entity in owned.into_iter().chain(parts) {
            home.own(entity);
        }
        window
    }
}

impl SettingsWindow {
    /// What its window is titled now.
    pub(super) fn title(&self, app: &App) -> &'static str {
        self.shared.nav.read(app).title()
    }
}

impl Render for SettingsWindow {
    fn render(&mut self, cx: &mut ViewContext<'_, Self>) -> Element {
        let shared = self.shared.clone();
        let surface = cx.theme().colors().surface[0];
        let place = self.buttons.get();
        let keys = shared.clone();
        div()
            .name("settings")
            .flex_row()
            .w_full()
            .h_full()
            .bg(surface)
            .focusable()
            .on_key(Phase::Bubble, move |ev, cx| key(&keys, ev, cx))
            .child(sidebar(
                cx,
                &shared,
                &self.list,
                room(place, WindowButtons::Leading),
            ))
            .child(
                div()
                    .flex_col()
                    .grow()
                    .h_full()
                    .child(bar(&self.toolbar, room(place, WindowButtons::Trailing)))
                    .child(div().grow().child(Element::view(&shared.scroll))),
            )
            .child(shared.colour.element())
            .child(shared.fonts.element())
            .children(shared.rules.sheet.element(cx, &shared))
            .children(shared.archive.elements())
    }
}

/// The room Live's buttons take at `end` of the band: their width when
/// they are there.
fn room(place: Option<ButtonsPlace>, end: WindowButtons) -> f32 {
    place.filter(|p| p.end == end).map_or(0.0, |p| p.size.width)
}

/// The band over the pane: the toolbar, then `room` kept free for Live's
/// buttons. Its empty space moves the window.
fn bar(toolbar: &View<Toolbar>, room: f32) -> Element {
    div()
        .key("bar")
        .name("settings-bar")
        .flex_row()
        .w_full()
        .window_handle()
        .child(Element::view(toolbar))
        .child(
            div()
                .key("buttons-room")
                .w(room)
                .style(|s| s.flex_shrink = 0.0),
        )
}

/// The window's keys: Cmd or Ctrl+F and `/` search, Escape clears it,
/// Cmd or Ctrl+[ and ] go back and forward, and Option held shows the keys;
/// none while a sheet is open.
fn key(shared: &Shared, ev: &KeyEvent, cx: &mut EventCx<'_>) {
    if ev.key == Key::Unnamed {
        shared.show_keys(cx, ev.pressed && ev.modifiers.alt);
        return;
    }
    // The sheet over the window takes its keys for itself.
    if !ev.pressed || shared.rules.sheet.is_open(cx) {
        return;
    }
    let m = ev.modifiers;
    let command = (m.cmd || m.ctrl) && !m.alt && !m.shift;
    let in_search = search_has_keys(shared, cx);
    let plain = !m.cmd && !m.ctrl && !m.alt;
    match ev.key {
        Key::Char('f') if command => focus_search(shared, cx),
        Key::Char('/') if plain && !in_search => focus_search(shared, cx),
        Key::Char('[') if command => shared.back(cx),
        Key::Char(']') if command => shared.forward(cx),
        Key::Named(livspeil_ui_core::NamedKey::Escape) if shared.nav.read(cx).searching() => {
            shared.search.update(cx, |field, cx| {
                field.set_text("");
                cx.notify();
            });
            shared.search_for(cx, "");
        }
        _ => return,
    }
    cx.stop_propagation();
}

/// Whether the search field has the keyboard.
fn search_has_keys(shared: &Shared, app: &App) -> bool {
    let name = TextField::element_name(&shared.search, app);
    app.find(&name)
        .is_some_and(|field| app.focused() == Some(field))
}

/// Give the search field the keyboard.
fn focus_search(shared: &Shared, app: &mut App) {
    let name = TextField::element_name(&shared.search, app);
    if let Some(field) = app.find(&name) {
        shared.env.focus(app, field);
    }
}
