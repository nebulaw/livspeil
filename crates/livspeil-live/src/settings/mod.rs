// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The Settings app (F14.5, `specs/desk.md` 5d), built into Live: one
//! window, its panes drawn from the schema (`livspeil-settings`).
//!
//! - **Values.** Rows show what the settings files hold now, read again
//!   when the watcher reports a file changed, whoever changed it. A change
//!   is written through the checked writer; Live's watcher applies it. The
//!   app never applies a value itself.
//! - **Where it applies.** A row this host cannot apply is dimmed, does not
//!   change, and says why; a pane of the seat says it once, at its top.
//! - **One window.** Asked for again, it is focused (`crate::builtin`); it
//!   opens on the pane seen last, kept in a small state file.
//!
//! Each part is a module of one responsibility: where the app is (`nav`),
//! the values (`values`), the controls that are views (`controls`), the
//! window and its keys (`window`), the sidebar, the toolbar, the pane and
//! its rows, search, the accent, the scheme's pictures, the lists, About.

mod about;
mod accent;
mod archive;
mod bindings;
mod controls;
mod fonts;
mod format;
mod lists;
mod look;
mod nav;
mod pane;
mod rows;
mod rule;
mod rule_sheet;
mod rules;
mod scheme;
mod search;
mod shared;
mod shortcuts;
mod sidebar;
mod toolbar;
mod values;
mod window;

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;

use livspeil_apps::AppEntry;
use livspeil_desk::{Request, Size, SurfaceId, WindowStyle};
use livspeil_settings::Pane;
use livspeil_ui_core::{Element, EntityId, View};
use livspeil_ui_theme::Theme;

use crate::HostMode;
use crate::builtin::{Builtin, Home};
use crate::client::{ButtonsPlace, Client, ClientEvent, Outbox};
use crate::settings_store::SettingsStore;
use window::SettingsWindow;

/// The application id of its window.
pub const APP_ID: &str = "livspeil.settings";

/// The name of the state file that keeps the pane seen last.
pub const STATE_FILE: &str = "settings.toml";

/// The Settings app, built into Live: the settings of `store`, the pane seen
/// last kept in the file at `state`.
#[must_use]
pub fn builtin(store: SettingsStore, state: Option<PathBuf>) -> Builtin {
    Builtin::new(entry(), move |home: &mut Home<'_>| {
        Box::new(Settings::start(home, store.clone(), state.clone()))
    })
}

/// Its entry in the catalog: named Settings, with the settings picture.
fn entry() -> AppEntry {
    AppEntry {
        id: livspeil_apps::SETTINGS.to_owned(),
        name: "Settings".to_owned(),
        generic_name: "System Settings".to_owned(),
        keywords: ["preferences", "configuration", "options", "control panel"]
            .map(str::to_owned)
            .to_vec(),
        categories: ["Settings".to_owned()].to_vec(),
        icon: Some("preferences-system".to_owned()),
        exec: Vec::new(),
        terminal: false,
        try_exec: None,
        window_class: None,
    }
}

/// Whether `pane` is the seat's and this host is not the seat: its
/// settings are shown, dimmed, and do not change.
fn locked(pane: &Pane, host: HostMode) -> bool {
    pane.host_note.is_some() && host != HostMode::Session
}

/// The Settings app's client: its one window, drawn by its view.
struct Settings {
    window: View<SettingsWindow>,
    surface: Option<SurfaceId>,
    /// The title its views want the window to have.
    title: Rc<RefCell<Option<String>>>,
    /// Where Live's buttons are over its window, as Live last said.
    buttons: Rc<Cell<Option<ButtonsPlace>>>,
    /// The title it opens with.
    first_title: String,
    /// The size it opens at, frame included.
    size: Size,
}

impl Settings {
    fn start(home: &mut Home<'_>, store: SettingsStore, state: Option<PathBuf>) -> Self {
        let title = Rc::new(RefCell::new(None));
        let buttons = Rc::new(Cell::new(None));
        let window =
            SettingsWindow::mount(home, store, state, Rc::clone(&title), Rc::clone(&buttons));
        let first_title = window.read(home.app).title(home.app).to_owned();
        let look = look::sizes(home.app.theme());
        Settings {
            window,
            surface: None,
            title,
            buttons,
            first_title,
            size: Size::new(look.window_width, look.window_height),
        }
    }
}

impl Client for Settings {
    fn start(&mut self, out: &mut Outbox) {
        out.send(Request::OpenWindow {
            title: self.first_title.clone(),
            app_id: APP_ID.to_owned(),
            size: self.size,
            // Its toolbar and search are the bar: one band, not two.
            style: WindowStyle::Unified,
        });
    }

    fn event(&mut self, event: ClientEvent, out: &mut Outbox) {
        match event {
            ClientEvent::Opened(surface) => self.surface = Some(surface),
            ClientEvent::CloseRequested(surface) => out.send(Request::Destroy(surface)),
            ClientEvent::Closed(surface) if self.surface == Some(surface) => self.surface = None,
            // Live draws its view again when this changes.
            ClientEvent::Configure(_, configure) => self.buttons.set(configure.buttons),
            _ => {}
        }
    }

    fn content(&mut self, _surface: SurfaceId, _theme: &Theme) -> Element {
        Element::view(&self.window)
    }

    fn content_view(&self, _surface: SurfaceId) -> Option<EntityId> {
        Some(self.window.id())
    }

    fn poll(&mut self, out: &mut Outbox) {
        let title = self.title.borrow_mut().take();
        if let Some((surface, title)) = self.surface.zip(title) {
            out.send(Request::SetTitle { surface, title });
        }
    }
}
