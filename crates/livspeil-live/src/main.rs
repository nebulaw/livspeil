// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! `livspeil-live`: Live Mode in a window (`specs/livspeil-desk-spec-v0.md`).
//! The desktop is the model of `livspeil-desk`, shown over a black
//! backdrop, with one empty window to begin with; mod+Enter opens more.

mod client;
mod frame;
mod keys;
mod live;
mod motion;
mod view;

use std::process::ExitCode;

use livspeil_desk::{Launch, RULES_FILE, Rect, Rules};
use livspeil_ui_core::{App, KEYMAP_FILE};
use livspeil_ui_host_winit::{HostOptions, PaintRenderer, Titlebar, run};
use livspeil_ui_paint::{FontSystem, PaintBridge};
use livspeil_ui_theme::{ConfigEvent, ConfigKind, ConfigWatcher, config_dir};
use livspeil_ui_widgets::Env;

use client::Blank;
use live::Live;
use view::DesktopView;

const SIZE: (f32, f32) = (1280.0, 800.0);
/// The tag the rules file is watched under.
const RULES_TAG: &str = "desk-rules";

/// `rules.toml`: in `livspeil/desk/` beside the UI's config folder.
fn rules_path() -> Option<std::path::PathBuf> {
    let ui = config_dir()?;
    Some(ui.parent()?.join("desk").join(RULES_FILE))
}

/// Apply a new `rules.toml`; a file that cannot be read leaves the rules
/// as they were.
fn rules_changed(app: &mut App, live: livspeil_ui_core::Model<Live>, event: &ConfigEvent) {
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

fn main() -> ExitCode {
    let mut app = App::new();
    let renderer = PaintRenderer::for_theme(PaintBridge::new(FontSystem::new()), app.theme());
    renderer.install_measurer(&mut app);
    let env = Env::new(&mut app, livspeil_ui_text::FontSystem::new());
    let mut keymap = app.keymap().clone();
    keymap.extend(&livspeil_ui_widgets::keymap());
    keymap.extend(&keys::keymap());
    app.set_keymap(keymap);

    // On macOS the content goes under the native titlebar, whose buttons
    // stay at the top left: the desktop keeps that strip free.
    let inset = if cfg!(target_os = "macos") {
        Titlebar::MACOS_INSET
    } else {
        0.0
    };
    let mut live = Live::new(Rect::new(0.0, inset, SIZE.0, SIZE.1 - inset));
    // The rules apply from the first window on; later edits are watched.
    if let Some(path) = rules_path() {
        match std::fs::read_to_string(&path) {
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
    if let Err(e) = live.launch(Launch::User, Box::new(Blank::new("Window 1"))) {
        eprintln!("livspeil-live: {e}");
    }
    let live = app.new_model(live);
    let desktop = app.new_view(DesktopView::new(live, env.clone(), inset));
    // The widget root adds the overlay layer menus open in.
    let root = env.root(&mut app, desktop);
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

    let mut options = HostOptions::default()
        .title("Livspeil")
        .size(f64::from(SIZE.0), f64::from(SIZE.1))
        .titlebar(Titlebar::Hidden);
    // Hot reload the desktop's rules and the UI's theme, motion and keymap.
    if let Some(ui) = config_dir() {
        let mut watcher = ConfigWatcher::new();
        if ui.is_dir() {
            watcher.watch_dir(&ui);
            watcher.watch(ui.join(KEYMAP_FILE), ConfigKind::Raw("keymap"));
        }
        if let Some(path) = rules_path() {
            eprintln!("livspeil-live: window rules: {}", path.display());
            watcher.watch(path, ConfigKind::Raw(RULES_TAG));
        }
        options = options
            .config(watcher)
            .on_config(move |app, event| rules_changed(app, live, event));
    }
    match run(app, renderer, options) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("livspeil-live: {e}");
            ExitCode::FAILURE
        }
    }
}
