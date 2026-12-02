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

use livspeil_desk::{Launch, Rect};
use livspeil_ui_core::App;
use livspeil_ui_host_winit::{HostOptions, PaintRenderer, Titlebar, run};
use livspeil_ui_paint::{FontSystem, PaintBridge};
use livspeil_ui_widgets::Env;

use client::Blank;
use live::Live;
use view::DesktopView;

const SIZE: (f32, f32) = (1280.0, 800.0);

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

    let options = HostOptions::default()
        .title("Livspeil")
        .size(f64::from(SIZE.0), f64::from(SIZE.1))
        .titlebar(Titlebar::Hidden);
    match run(app, renderer, options) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("livspeil-live: {e}");
            ExitCode::FAILURE
        }
    }
}
