// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! `livspeil-live`: Live Mode in a window. For now the desktop is a black
//! background and nothing else.

use std::process::ExitCode;

use livspeil_ui_core::{App, Element, Render, ViewContext, div};
use livspeil_ui_host_winit::{HostOptions, PaintRenderer, Titlebar, run};
use livspeil_ui_paint::{FontSystem, PaintBridge};
use livspeil_ui_theme::Color;

/// The desktop: black, filling the window.
#[derive(Debug)]
struct Desktop;

impl Render for Desktop {
    fn render(&mut self, _cx: &mut ViewContext<'_, Self>) -> Element {
        div().name("desktop").w_full().h_full().bg(Color::BLACK)
    }
}

fn main() -> ExitCode {
    let mut app = App::new();
    let renderer = PaintRenderer::for_theme(PaintBridge::new(FontSystem::new()), app.theme());
    let desktop = app.new_view(Desktop);
    app.set_root(desktop);
    // On macOS the content goes under the native titlebar and its title is
    // hidden, so only the traffic lights are over the black.
    let options = HostOptions::default()
        .title("Livspeil")
        .size(1280.0, 800.0)
        .titlebar(Titlebar::Hidden);
    match run(app, renderer, options) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("livspeil-live: {e}");
            ExitCode::FAILURE
        }
    }
}
