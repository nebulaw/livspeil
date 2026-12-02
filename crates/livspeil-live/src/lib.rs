// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Live Mode as an app (`specs/livspeil-desk-spec-v0.md`): the model of
//! `livspeil-desk` shown over a black backdrop, with its window frames,
//! keys, motion and rules.
//!
//! - [`client`]: programs on the desktop, behind a message boundary.
//! - [`Live`]: the desktop with its clients.
//! - [`mount`]: the desktop as the app's root view.

#![forbid(unsafe_code)]

pub mod client;
mod frame;
mod keys;
pub mod live;
mod motion;
mod view;

use std::path::PathBuf;

use livspeil_desk::{RULES_FILE, Rules};
use livspeil_ui_core::{App, Model};
use livspeil_ui_theme::{ConfigEvent, config_dir};
use livspeil_ui_widgets::Env;

pub use client::{Blank, Client, ClientEvent, Outbox};
pub use frame::TITLE_BAR;
pub use keys::MOD;
pub use live::Live;

/// The tag `rules.toml` is watched under.
pub const RULES_TAG: &str = "desk-rules";

/// What [`mount`] built.
#[derive(Debug, Clone, Copy)]
pub struct Mounted {
    /// The desktop and its clients.
    pub live: Model<Live>,
}

/// Make `live` the app's root view, with the desktop's keys added to the
/// keymap. `inset` is kept free at the top (the host window's buttons).
pub fn mount(app: &mut App, env: &Env, live: Live, inset: f32) -> Mounted {
    let mut keymap = app.keymap().clone();
    keymap.extend(&livspeil_ui_widgets::keymap());
    keymap.extend(&keys::keymap());
    app.set_keymap(keymap);
    let live = app.new_model(live);
    let desktop = app.new_view(view::DesktopView::new(live, env.clone(), inset));
    // The widget root adds the overlay layer menus open in.
    let root = env.root(app, desktop);
    app.set_root(root);
    // Once laid out, the desktop takes the keyboard so its keys work.
    app.animate(desktop.id(), "focus", |app, _| {
        let Some(root) = app.find("desktop") else {
            return true;
        };
        if app.focused().is_none() {
            app.focus(root);
        }
        false
    });
    Mounted { live }
}

/// `rules.toml`: in `livspeil/desk/` beside the UI's config folder.
#[must_use]
pub fn rules_path() -> Option<PathBuf> {
    let ui = config_dir()?;
    Some(ui.parent()?.join("desk").join(RULES_FILE))
}

/// Read the rules at `path` into `live`, reporting problems on stderr. A
/// missing file is no rules.
pub fn load_rules(live: &mut Live, path: &std::path::Path) {
    match std::fs::read_to_string(path) {
        Ok(text) => match Rules::parse(&text) {
            Ok(rules) => {
                for p in live.set_rules(rules) {
                    eprintln!("livspeil-live: {RULES_FILE}: {p}");
                }
            }
            Err(e) => eprintln!("livspeil-live: {e}"),
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => eprintln!("livspeil-live: {}: {e}", path.display()),
    }
}

/// Apply a changed `rules.toml` (a config event under [`RULES_TAG`]); a
/// file that cannot be read leaves the rules as they were. Other events
/// are left alone.
pub fn rules_changed(app: &mut App, live: Model<Live>, event: &ConfigEvent) {
    let ConfigEvent::Raw {
        tag: RULES_TAG,
        contents,
    } = event
    else {
        return;
    };
    let rules = match contents.as_deref().map(Rules::parse) {
        None => Rules::default(),
        Some(Ok(rules)) => rules,
        Some(Err(e)) => {
            eprintln!("livspeil-live: {e}");
            return;
        }
    };
    let problems = live.update(app, |l, cx| {
        cx.notify();
        l.set_rules(rules)
    });
    for p in problems {
        eprintln!("livspeil-live: {RULES_FILE}: {p}");
    }
}
