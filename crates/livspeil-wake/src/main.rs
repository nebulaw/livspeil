// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! `livspeil-wake`: Wake Mode in a window (`specs/livspeil-desk-spec-v0.md`).
//! One empty window to begin with; mod+Enter opens more.

use std::process::ExitCode;

use livspeil_desk::{Launch, Rect};
use livspeil_ui_core::{App, KEYMAP_FILE};
use livspeil_ui_host_winit::frame_stats::default_log_path;
use livspeil_ui_host_winit::{
    HostOptions, HudOptions, PaintRenderer, SurfaceOptions, Titlebar, run,
};
use livspeil_ui_paint::{FontSystem, PaintBridge};
use livspeil_ui_theme::{ConfigKind, ConfigWatcher, config_dir};
use livspeil_ui_widgets::Env;
use livspeil_wake::{Blank, RULES_TAG, Wake, load_rules, mount, rules_changed, rules_path};

const SIZE: (f32, f32) = (1280.0, 800.0);

const HELP: &str = "\
livspeil-wake: Wake Mode, the desktop, in a window

USAGE:
    livspeil-wake [OPTIONS]     (or: livspeil wake [OPTIONS])

OPTIONS:
    -h, --help      Print this and exit

ENVIRONMENT:
    LIVSPEIL_HUD=1  Start with the frame HUD shown (F3 toggles, F4 logs)
";

fn main() -> ExitCode {
    // Options are checked before anything opens: an unknown one stops
    // here rather than starting a desktop the caller did not ask for.
    if let Some(arg) = std::env::args().nth(1) {
        if matches!(arg.as_str(), "-h" | "--help") {
            print!("{HELP}");
            return ExitCode::SUCCESS;
        }
        eprintln!("livspeil-wake: unknown option '{arg}'\n");
        eprint!("{HELP}");
        return ExitCode::from(2);
    }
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
    let mut wake = Wake::new(Rect::new(0.0, inset, SIZE.0, SIZE.1 - inset));
    // The rules apply from the first window on; later edits are watched.
    if let Some(path) = rules_path() {
        load_rules(&mut wake, &path);
    }
    if let Err(e) = wake.launch(Launch::User, Box::new(Blank::new("Window 1"))) {
        eprintln!("livspeil-wake: {e}");
    }
    let mounted = mount(&mut app, &env, wake, inset);

    // Frame times on the real GPU: F3 shows them, F4 writes the log;
    // `LIVSPEIL_HUD=1` starts with them shown.
    let hud_visible =
        std::env::var("LIVSPEIL_HUD").is_ok_and(|v| !matches!(v.as_str(), "" | "0" | "false"));
    let log_path = default_log_path("wake-frames.log");
    if let Some(p) = &log_path {
        eprintln!(
            "livspeil-wake: frame log: {} (F3 HUD, F4 dump)",
            p.display()
        );
    }
    let mut options = HostOptions::default()
        .title("Livspeil")
        .size(f64::from(SIZE.0), f64::from(SIZE.1))
        .titlebar(Titlebar::Hidden)
        .frame_hud(HudOptions {
            visible: hud_visible,
            log_path,
            ..HudOptions::default()
        });
    options.surface = SurfaceOptions::default().with_env(|k| std::env::var(k).ok());
    // Hot reload the desktop's rules and the UI's theme, motion and keymap.
    if let Some(ui) = config_dir() {
        let mut watcher = ConfigWatcher::new();
        if ui.is_dir() {
            watcher.watch_dir(&ui);
            watcher.watch(ui.join(KEYMAP_FILE), ConfigKind::Raw("keymap"));
        }
        if let Some(path) = rules_path() {
            eprintln!("livspeil-wake: window rules: {}", path.display());
            watcher.watch(path, ConfigKind::Raw(RULES_TAG));
        }
        let wake = mounted.wake;
        options = options
            .config(watcher)
            .on_config(move |app, event| rules_changed(app, wake, event));
    }
    match run(app, renderer, options) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("livspeil-wake: {e}");
            ExitCode::FAILURE
        }
    }
}
