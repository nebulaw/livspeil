// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Wake Mode as an app (`specs/livspeil-desk-spec-v0.md`): the model of
//! `livspeil-desk` shown over a black backdrop, with its window frames,
//! keys, motion and rules.
//!
//! - [`client`]: programs on the desktop, behind a message boundary.
//! - [`Wake`]: the desktop with its clients.
//! - [`mount`]: the desktop as the app's root view.

#![forbid(unsafe_code)]

pub mod client;
mod frame;
mod keys;
mod motion;
mod view;
pub mod wake;

use std::path::PathBuf;

use livspeil_desk::{RULES_FILE, Rules};
use livspeil_ui_core::{App, Model};
use livspeil_ui_theme::{ConfigEvent, config_dir};
use livspeil_ui_widgets::Env;

pub use client::{Blank, Client, ClientEvent, Outbox};
pub use frame::TITLE_BAR;
pub use keys::MOD;
pub use wake::Wake;

/// The tag `rules.toml` is watched under.
pub const RULES_TAG: &str = "desk-rules";

/// What [`mount`] built.
#[derive(Debug, Clone, Copy)]
pub struct Mounted {
    /// The desktop and its clients.
    pub wake: Model<Wake>,
}

/// Make `wake` the app's root view, with the desktop's keys added to the
/// keymap. `inset` is kept free at the top (the host window's buttons).
pub fn mount(app: &mut App, env: &Env, wake: Wake, inset: f32) -> Mounted {
    let mut keymap = app.keymap().clone();
    keymap.extend(&livspeil_ui_widgets::keymap());
    keymap.extend(&keys::keymap());
    app.set_keymap(keymap);
    // Holding a key repeats only moves, focus moves, workspace steps and
    // resizes; fill, close and the rest happen once per press.
    for action in keys::actions() {
        app.set_action_repeats(action, keys::repeats(action));
    }
    let wake = app.new_model(wake);
    let desktop = app.new_view(view::DesktopView::new(wake, env.clone(), inset));
    // The widget root adds the overlay layer menus open in.
    let root = env.root(app, desktop);
    app.set_root(root);
    // System notices, in the widget overlay.
    let toasts = livspeil_ui_widgets::Toasts::new(env, app);
    desktop.update(app, |d, cx| {
        d.set_toasts(toasts);
        cx.notify();
    });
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
    Mounted { wake }
}

/// `rules.toml`: in `livspeil/desk/` beside the UI's config folder.
#[must_use]
pub fn rules_path() -> Option<PathBuf> {
    let ui = config_dir()?;
    Some(ui.parent()?.join("desk").join(RULES_FILE))
}

/// Read the rules at `path` into `wake`. Problems are printed on stderr
/// and shown as a notice. A missing file is no rules.
pub fn load_rules(wake: &mut Wake, path: &std::path::Path) {
    match std::fs::read_to_string(path) {
        Ok(text) => apply_rules(wake, Some(&text)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => {
            let text = format!("{}: {e}", path.display());
            eprintln!("livspeil-wake: {text}");
            wake.notify(rules_notice(text));
        }
    }
}

/// The notice for a problem with the rules file.
fn rules_notice(text: String) -> wake::Notice {
    wake::Notice::Show {
        topic: wake::Topic::Rules,
        title: Some("Window rules not applied"),
        text,
        sticky: true,
    }
}

/// Apply the rules file `contents` (`None`: it is gone, so no rules). A
/// file that does not parse leaves the rules as they were and says why,
/// with its line and column, on stderr and in a notice that stays until a
/// later version parses.
fn apply_rules(wake: &mut Wake, contents: Option<&str>) {
    let rules = match contents.map(Rules::parse) {
        None => Rules::default(),
        Some(Ok(rules)) => rules,
        Some(Err(e)) => {
            eprintln!("livspeil-wake: {e}");
            wake.notify(rules_notice(e.to_string()));
            return;
        }
    };
    let problems = wake.set_rules(rules);
    for p in &problems {
        eprintln!("livspeil-wake: {RULES_FILE}: {p}");
    }
    wake.notify(if problems.is_empty() {
        wake::Notice::Clear(wake::Topic::Rules)
    } else {
        let lines: Vec<String> = problems
            .iter()
            .map(|p| format!("{RULES_FILE}: {p}"))
            .collect();
        rules_notice(lines.join("\n"))
    });
}

/// Apply a changed `rules.toml` (a config event under [`RULES_TAG`]); a
/// file that cannot be read leaves the rules as they were and says why in
/// a notice, which the next version that parses clears. Other events are
/// left alone.
pub fn rules_changed(app: &mut App, wake: Model<Wake>, event: &ConfigEvent) {
    let ConfigEvent::Raw {
        tag: RULES_TAG,
        contents,
    } = event
    else {
        return;
    };
    wake.update(app, |l, cx| {
        cx.notify();
        apply_rules(l, contents.as_deref());
    });
}
