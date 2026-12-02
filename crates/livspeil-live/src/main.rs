// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! `livspeil-live`: Live Mode in a window (`specs/livspeil-desk-spec-v0.md`).
//! One empty window to begin with; mod+Enter opens more.

use std::process::ExitCode;

use livspeil_desk::{Launch, Rect};
use livspeil_live::{Blank, Live, RULES_TAG, load_rules, mount, rules_changed, rules_path};
use livspeil_ui_core::{App, KEYMAP_FILE};
use livspeil_ui_host_winit::{HostOptions, PaintRenderer, Titlebar, run};
use livspeil_ui_paint::{FontSystem, PaintBridge};
use livspeil_ui_theme::{ConfigKind, ConfigWatcher, config_dir};
use livspeil_ui_widgets::Env;

const SIZE: (f32, f32) = (1280.0, 800.0);

fn main() -> ExitCode {
    let mut app = App::new();
    let renderer = PaintRenderer::for_theme(PaintBridge::new(FontSystem::new()), app.theme());
    renderer.install_measurer(&mut app);
    let env = Env::new(&mut app, livspeil_ui_text::FontSystem::new());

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
        load_rules(&mut live, &path);
    }
    if let Err(e) = live.launch(Launch::User, Box::new(Blank::new("Window 1"))) {
        eprintln!("livspeil-live: {e}");
    }
    let mounted = mount(&mut app, &env, live, inset);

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
        let live = mounted.live;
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
