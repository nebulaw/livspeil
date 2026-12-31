// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! What About does with the settings files: export them, import an export
//! or a backup chosen in a popover, and reset everything after a
//! confirmation (`crate::settings_exports`). A refusal is told in a
//! dialog, in the parser's words; what was done, in a toast that says how
//! to undo it (import the backup made before).

use std::cell::OnceCell;
use std::path::PathBuf;
use std::rc::Rc;

use livspeil_ui_core::{App, Element, EntityId, Model, View, div};
use livspeil_ui_layout::taffy::style::JustifyContent;
use livspeil_ui_widgets::{Button, Dialog, DialogButton, Env, Popover};

use super::look::{note, sizes};
use crate::config::notify;
use crate::live::{Live, Notice, Topic};
use crate::settings_exports::{ExportError, Exports, Made, Saved};

/// The most exports the popover lists, the newest.
const LISTED: usize = 8;

/// The space between the popover's rows.
const ROW_GAP: f32 = 2.0;

/// The element name of the button that opens the popover.
pub(super) const IMPORT_BUTTON: &str = "button:Import\u{2026}";

/// Export, import and reset, with their popover and dialogs, made once.
#[derive(Clone)]
pub(super) struct Archive {
    /// Where exports are kept; `None` when no state folder is known.
    exports: Option<Rc<Exports>>,
    /// The exports listed when the popover opened.
    listed: Model<Vec<Saved>>,
    popover: View<Popover>,
    /// The reset's confirmation.
    confirm: View<Dialog>,
    /// What was refused, and why.
    refusal: View<Dialog>,
    live: Model<Live>,
    env: Env,
}

impl Archive {
    /// The archive of `exports`, telling what it did through `live`.
    pub(super) fn make(
        app: &mut App,
        env: &Env,
        exports: Option<Exports>,
        live: Model<Live>,
    ) -> Archive {
        let listed = app.new_model(Vec::<Saved>::new());
        let made: Rc<OnceCell<Archive>> = Rc::default();
        let chosen = Rc::clone(&made);
        let popover = Popover::new(env, move |app| {
            chosen.get().map_or_else(div, |a| a.list(app))
        })
        .label("Import settings")
        .trigger(|_| div());
        let popover = app.new_view(popover);
        let confirm = app.new_view(Dialog::new(env, "Reset all settings?"));
        let refusal = app.new_view(Dialog::new(env, "Not done"));
        let archive = Archive {
            exports: exports.map(Rc::new),
            listed,
            popover,
            confirm,
            refusal,
            live,
            env: env.clone(),
        };
        let reset = archive.clone();
        archive.confirm.update(app, |d, _| {
            *d = Dialog::new(env, "Reset all settings?")
                .message(
                    "Every setting, window rule and shortcut goes back to Livspeil's default; \
                     anything else in the files stays. A backup of your settings is made \
                     first: import it to undo.",
                )
                .button(DialogButton::new("Cancel").cancel())
                .button(
                    DialogButton::new("Reset All")
                        .destructive()
                        .on_press(move |app| reset.reset_all(app)),
                );
        });
        let _ = made.set(archive.clone());
        archive
    }

    /// Its views and models, to own with the app.
    pub(super) fn entities(&self) -> [EntityId; 4] {
        [
            self.listed.id(),
            self.popover.id(),
            self.confirm.id(),
            self.refusal.id(),
        ]
    }

    /// Where its popover and dialogs are in the window (they draw nothing
    /// until open).
    pub(super) fn elements(&self) -> [Element; 3] {
        [
            Element::view(&self.popover),
            Element::view(&self.confirm),
            Element::view(&self.refusal),
        ]
    }

    /// Where exports are kept, if anywhere.
    pub(super) fn folder(&self) -> Option<PathBuf> {
        self.exports.as_ref().map(|e| e.folder().to_path_buf())
    }

    /// Export every settings file now.
    pub(super) fn export(&self, app: &mut App) {
        let Some(exports) = &self.exports else {
            return;
        };
        match exports.export(Made::Export, now()) {
            Ok(path) => self.tell(app, "Settings exported", shown_name(&path)),
            Err(error) => self.refuse(app, "Not exported", &error),
        }
    }

    /// Open the popover of exports and backups under the Import button.
    pub(super) fn open_import(&self, app: &mut App) {
        let Some(exports) = &self.exports else {
            return;
        };
        let Some(anchor) = app.find(IMPORT_BUTTON).and_then(|b| app.visual_bounds(b)) else {
            return;
        };
        let mut found = exports.list();
        found.truncate(LISTED);
        // Its note and a row for each, inside the popover's own padding.
        let theme = app.theme();
        let lines = found.len() as f32 + 1.0;
        let pad = theme.tokens.spacing.step(3);
        let height = 2.0 * pad + lines * (theme.metrics().row_height + ROW_GAP);
        let width = sizes(theme).import_width;
        self.listed.update(app, |listed, cx| {
            *listed = found;
            cx.notify();
        });
        self.popover.update(app, |p, _| p.set_size(width, height));
        let restore = app.focused();
        Popover::open_at(self.popover, app, anchor, restore);
    }

    /// Ask before resetting everything.
    pub(super) fn ask_reset(&self, app: &mut App) {
        let restore = app.focused();
        Dialog::open(self.confirm, app, restore);
    }

    /// The popover's content: the exports, the newest first.
    fn list(&self, app: &App) -> Element {
        let theme = app.theme();
        let c = theme.colors();
        let listed = self.listed.read(app);
        let mut panel = div().flex_col().gap(ROW_GAP).w_full();
        let words = if listed.is_empty() {
            "No exports yet: Export makes one."
        } else {
            "Exports and backups, the newest first."
        };
        panel = panel.child(
            div()
                .h(theme.metrics().row_height)
                .flex_row()
                .items_center()
                .child(note(words, c.text_secondary, theme).key("words")),
        );
        for saved in listed.iter() {
            let label = match saved.made {
                Made::Export => saved.title(),
                Made::Backup => format!("{}  (backup)", saved.title()),
            };
            let (archive, path) = (self.clone(), saved.path.clone());
            panel = panel.child(
                Button::new(label)
                    .ghost()
                    .on_click(move |_, cx| {
                        Popover::close(archive.popover, cx);
                        archive.import(cx, path.clone());
                    })
                    .render(theme)
                    .w_full()
                    .style(|s| s.justify_content = JustifyContent::FLEX_START),
            );
        }
        panel
    }

    /// Import the export at `path`.
    fn import(&self, app: &mut App, path: PathBuf) {
        let Some(exports) = &self.exports else {
            return;
        };
        match exports.import(&path, now()) {
            Ok(backup) => self.tell(
                app,
                "Settings imported",
                format!("To undo, import the backup {}.", shown_name(&backup)),
            ),
            Err(error) => self.refuse(app, "Not imported", &error),
        }
    }

    /// Reset everything, after a backup.
    fn reset_all(&self, app: &mut App) {
        let Some(exports) = &self.exports else {
            return;
        };
        match exports.reset_all(now()) {
            Ok(backup) => self.tell(
                app,
                "Settings reset",
                format!("To undo, import the backup {}.", shown_name(&backup)),
            ),
            Err(error) => self.refuse(app, "Not reset", &error),
        }
    }

    /// Tell what was done, in a toast.
    fn tell(&self, app: &mut App, title: &'static str, text: String) {
        let notice = Notice::Show {
            topic: Topic::Exports,
            title: Some(title),
            text,
            sticky: false,
        };
        notify(app, self.live, notice);
    }

    /// Say why it was not done, in a dialog.
    fn refuse(&self, app: &mut App, title: &str, error: &ExportError) {
        tracing::warn!(%error, "{title}");
        let env = self.env.clone();
        let words = error.to_string();
        self.refusal.update(app, |d, _| {
            *d = Dialog::new(&env, title.to_owned())
                .message(words)
                .button(DialogButton::new("OK").default_button());
        });
        let restore = app.focused();
        Dialog::open(self.refusal, app, restore);
    }
}

/// The file's name, as a toast shows it.
fn shown_name(path: &std::path::Path) -> String {
    path.file_name()
        .map_or_else(String::new, |n| n.to_string_lossy().into_owned())
}

/// The local time now.
fn now() -> jiff::civil::DateTime {
    jiff::ZonedDateTime::now().datetime()
}
