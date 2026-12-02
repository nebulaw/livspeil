// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The desktop as a view: the black backdrop and every window over it,
//! back to front.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use livspeil_desk::{Launch, Layout, Rect, Surface, SurfaceId};
use livspeil_ui_core::{App, Element, Model, Render, ViewContext, div, text};
use livspeil_ui_theme::Color;
use livspeil_ui_widgets::Env;

use crate::client::Blank;
use crate::frame::{self, Hover, Shared, command};
use crate::keys::{self, Act};
use crate::live::Live;
use crate::motion::Motion;

/// The root view of Live Mode.
pub(crate) struct DesktopView {
    live: Model<Live>,
    env: Env,
    /// Space kept free at the top for the host window's own buttons.
    inset: f32,
    /// The window being resized and where the resize has it now.
    preview: Option<(SurfaceId, Rect)>,
    hover: Rc<Cell<Hover>>,
    motion: Rc<RefCell<Motion>>,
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
            motion: Rc::default(),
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
    let cmd = act.command(live.read(app).desktop());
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
        let (surfaces, focus, workspaces, shown) = {
            let desktop = live.read(cx).desktop();
            let surfaces: Vec<Surface> = desktop.stack().cloned().collect();
            let workspaces: Vec<Layout> = desktop.workspaces().iter().map(|w| w.layout()).collect();
            (
                surfaces,
                desktop.focus(),
                workspaces,
                desktop.shown_workspace(),
            )
        };
        {
            let desktop = live.read(cx).desktop();
            let alive = |id| desktop.surface(id).is_some();
            self.motion.borrow_mut().keep(alive);
        }
        let shared = Shared {
            live,
            view: cx.view(),
            env: self.env.clone(),
            hover: self.hover.clone(),
            motion: self.motion.clone(),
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
        root = root.child(indicator(
            &workspaces,
            shown,
            self.inset,
            viewport.width,
            &theme,
        ));
        let mut moving = false;
        for surface in surfaces {
            let id = surface.id();
            let rect = match self.preview {
                Some((p, rect)) if p == id => rect,
                _ => surface.rect(),
            };
            let layer = cx.layer(&format!("window-{id}"));
            // A resize is drawn where it is; everything else moves to its
            // new place from where it was seen.
            if self.preview.is_some_and(|(p, _)| p == id) {
                self.motion.borrow_mut().seen_at(id, rect);
            }
            moving |= self.motion.borrow_mut().lay(cx, id, rect, layer);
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
        if moving {
            let motion = self.motion.clone();
            let owner = cx.view().id();
            cx.animate(owner, "windows", move |app, dt| {
                motion.borrow_mut().step(app, dt)
            });
        }
        root
    }
}

/// The workspaces, as dots at the top: the shown one bright, and the
/// layout of the shown one beside them.
fn indicator(
    workspaces: &[Layout],
    shown: usize,
    inset: f32,
    width: f32,
    theme: &livspeil_ui_theme::Theme,
) -> Element {
    let colors = theme.colors();
    let height = inset.max(20.0);
    let dots = workspaces.iter().enumerate().map(|(i, _)| {
        div()
            .key(format!("dot-{i}"))
            .size(6.0, 6.0)
            .rounded(3.0)
            .bg(if i == shown {
                colors.text_primary
            } else {
                colors.text_tertiary
            })
    });
    let layout = match workspaces.get(shown) {
        Some(Layout::Dwindle) => "Tiled",
        _ => "Floating",
    };
    div()
        .key("workspaces")
        .name("workspaces")
        .absolute(livspeil_ui_layout::Rect::new(0.0, 0.0, width, height))
        .flex_row()
        .items_center()
        .justify_center()
        .gap(6.0)
        .hit_test(false)
        .children(dots)
        .child(
            text(layout)
                .key("layout")
                .name("layout")
                .font_size(11.0)
                .text_color(colors.text_tertiary)
                .style(|s| {
                    s.margin.left = livspeil_ui_layout::style::LengthPercentageAuto::length(6.0)
                }),
        )
}
