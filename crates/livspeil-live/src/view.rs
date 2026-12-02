// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The desktop as a view: the black backdrop and every window over it,
//! back to front.

use std::cell::Cell;
use std::rc::Rc;

use livspeil_desk::{Launch, Rect, Surface, SurfaceId};
use livspeil_ui_core::{App, Element, Model, Render, ViewContext, div};
use livspeil_ui_theme::Color;
use livspeil_ui_widgets::Env;

use crate::client::Blank;
use crate::frame::{self, Hover, Shared, command};
use crate::keys::{self, Act};
use crate::live::Live;

/// The root view of Live Mode.
pub(crate) struct DesktopView {
    live: Model<Live>,
    env: Env,
    /// Space kept free at the top for the host window's own buttons.
    inset: f32,
    /// The window being resized and where the resize has it now.
    preview: Option<(SurfaceId, Rect)>,
    hover: Rc<Cell<Hover>>,
    /// Windows opened with the launch key, for their titles.
    launched: Rc<Cell<u32>>,
}

impl DesktopView {
    pub(crate) fn new(live: Model<Live>, env: Env, inset: f32) -> Self {
        DesktopView {
            live,
            env,
            inset,
            preview: None,
            hover: Rc::default(),
            launched: Rc::new(Cell::new(1)),
        }
    }

    /// Draw `surface` at `rect` until the resize ends.
    pub(crate) fn preview(&mut self, surface: SurfaceId, rect: Rect) {
        self.preview = Some((surface, rect));
    }

    /// The resize ended; the desktop has the window's place again.
    pub(crate) fn preview_done(&mut self) {
        self.preview = None;
    }
}

/// Do what `act` does, to the focused window if it is about one.
fn run(live: Model<Live>, app: &mut App, act: Act) {
    let cmd = match act {
        Act::Desktop(cmd) => Some(cmd),
        Act::Focused(make) => live.read(app).desktop().focus().map(make),
    };
    if let Some(cmd) = cmd {
        command(live, app, cmd);
    }
}

/// Open another blank window.
fn launch(live: Model<Live>, app: &mut App, count: &Cell<u32>) {
    let n = count.get() + 1;
    count.set(n);
    live.update(app, |l, cx| {
        if let Err(e) = l.launch(Launch::User, Box::new(Blank::new(format!("Window {n}")))) {
            eprintln!("livspeil-live: {e}");
        }
        cx.notify();
    });
}

impl Render for DesktopView {
    fn render(&mut self, cx: &mut ViewContext<'_, Self>) -> Element {
        let theme = cx.theme().clone();
        let live = self.live;
        let viewport = cx.viewport();
        let area = Rect::new(
            0.0,
            self.inset,
            viewport.width,
            (viewport.height - self.inset).max(1.0),
        );
        // The workspace follows the window; this changes no view.
        live.update(cx, |l, _| l.set_area(area));
        let (surfaces, focus): (Vec<Surface>, _) = {
            let desktop = live.read(cx).desktop();
            (desktop.stack().cloned().collect(), desktop.focus())
        };
        let shared = Shared {
            live,
            view: cx.view(),
            env: self.env.clone(),
            hover: self.hover.clone(),
        };
        let launched = self.launched.clone();
        let mut root = div()
            .name("desktop")
            .w_full()
            .h_full()
            .bg(Color::BLACK)
            // Desktop keys reach here from whatever is focused inside.
            .focusable()
            .on_action(keys::LAUNCH, move |cx| launch(live, cx, &launched));
        for &(action, _, act) in keys::ACTIONS {
            root = root.on_action(action, move |cx| run(live, cx, act));
        }
        for surface in surfaces {
            let id = surface.id();
            let rect = match self.preview {
                Some((p, rect)) if p == id => rect,
                _ => surface.rect(),
            };
            let layer = cx.layer(&format!("window-{id}"));
            let content = live.update(cx, |l, _| l.content(id, &theme));
            root = root.child(frame::window(
                &surface,
                rect,
                focus == Some(id),
                layer,
                &shared,
                content,
                &theme,
            ));
        }
        root
    }
}
