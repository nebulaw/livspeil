// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The desktop's modes (A27). Live is the desktop itself. Another mode
//! (Debug now, Dream later) does not stack a surface over it: the desktop's
//! tree is shrunk toward its bottom-left corner and the mode's panels take
//! the edges this frees, on the top and the right. Window layout, client
//! sizes and input are untouched: the desktop is drawn, and reached by the
//! pointer, through one transform.
//!
//! In Live mode this costs one wrapper element: no panels, no per-frame
//! callback and no facts gathered.

use std::cell::RefCell;
use std::fmt::Write as _;
use std::rc::Rc;

use livspeil_desk::{Surface, WindowState};
use livspeil_ui_core::{App, Element, Model, Render, Transition, View, ViewContext, div, text};
use livspeil_ui_layout::{Rect, Size, Vec2};
use livspeil_ui_theme::{Color, MotionClass, Theme};

use crate::Live;
use crate::keys;
use crate::view::DesktopView;

/// Height of the Debug mode's top panel.
pub const DEBUG_TOP: f32 = 56.0;
/// Width of the Debug mode's side panel.
pub const DEBUG_SIDE: f32 = 380.0;
/// The desktop is never shrunk below this, however small the screen.
const MIN_SCALE: f32 = 0.25;
/// How often open panels read their facts again, in seconds.
const REFRESH: f32 = 0.25;
/// Rows listed per section, so a desktop with many windows stays bounded.
const MAX_ROWS: usize = 32;

/// Which mode the desktop is in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    /// The desktop, whole.
    #[default]
    Live,
    /// The desktop shrunk, with what Live knows of it beside.
    Debug,
}

/// Where a mode puts the desktop and its panels on a screen.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Stage {
    /// The desktop's scale (1 in Live mode).
    pub scale: f32,
    /// The desktop's move after scaling about its centre, keeping its
    /// bottom-left corner in place.
    pub translate: Vec2,
    /// The top panel, across the screen.
    pub top: Option<Rect>,
    /// The side panel, right of the shrunk desktop.
    pub side: Option<Rect>,
}

/// The geometry of `mode` on a screen of `viewport`: the one place it is
/// decided.
#[must_use]
pub fn stage(mode: Mode, viewport: Size) -> Stage {
    match mode {
        Mode::Live => Stage {
            scale: 1.0,
            translate: Vec2::ZERO,
            top: None,
            side: None,
        },
        Mode::Debug => {
            let (w, h) = (viewport.width.max(1.0), viewport.height.max(1.0));
            let scale = ((w - DEBUG_SIDE) / w)
                .min((h - DEBUG_TOP) / h)
                .clamp(MIN_SCALE, 1.0);
            let (shown_w, shown_h) = (w * scale, h * scale);
            Stage {
                scale,
                translate: Vec2::new((scale - 1.0) * w / 2.0, (1.0 - scale) * h / 2.0),
                top: Some(Rect::new(0.0, 0.0, w, h - shown_h)),
                side: Some(Rect::new(shown_w, h - shown_h, w - shown_w, shown_h)),
            }
        }
    }
}

/// One fact a host knows, shown in the Debug panel.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fact {
    /// What it is.
    pub label: &'static str,
    /// Its value now.
    pub value: String,
}

/// Facts a host owns (the Wayland server's pictures, the output) that the
/// Debug panel shows. Called only while the panel is open.
pub trait HostFacts {
    /// Add the facts as they are now.
    fn facts(&self, out: &mut Vec<Fact>);
}

/// The mode view's handle for hosts: where they leave their facts.
#[derive(Clone, Default)]
pub struct Modes {
    host: Rc<RefCell<Option<Rc<dyn HostFacts>>>>,
}

impl std::fmt::Debug for Modes {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Modes")
            .field("host_facts", &self.host.borrow().is_some())
            .finish()
    }
}

impl Modes {
    /// Show `facts` in the Debug panel from now on.
    pub fn set_host_facts(&self, facts: Rc<dyn HostFacts>) {
        *self.host.borrow_mut() = Some(facts);
    }

    fn host_facts(&self) -> Vec<Fact> {
        let mut out = Vec::new();
        if let Some(host) = self.host.borrow().as_ref() {
            host.facts(&mut out);
        }
        out.truncate(MAX_ROWS);
        out
    }
}

/// The parent of the desktop: draws it through the mode's transform and,
/// outside Live mode, the mode's panels beneath it.
pub(crate) struct ModeView {
    live: Model<Live>,
    desktop: View<DesktopView>,
    modes: Modes,
    mode: Mode,
    /// The panels stay while the desktop grows back over them.
    panels: bool,
    /// The per-frame refresh is running.
    ticking: bool,
}

impl ModeView {
    pub(crate) fn new(live: Model<Live>, desktop: View<DesktopView>, modes: Modes) -> Self {
        ModeView {
            live,
            desktop,
            modes,
            mode: Mode::Live,
            panels: false,
            ticking: false,
        }
    }

    fn toggle(&mut self, cx: &mut ViewContext<'_, Self>) {
        self.mode = match self.mode {
            Mode::Live => Mode::Debug,
            Mode::Debug => Mode::Live,
        };
        tracing::info!(mode = ?self.mode, "mode changed");
        if self.mode != Mode::Live {
            self.panels = true;
        }
        if !self.ticking {
            self.ticking = true;
            let view = cx.view();
            let mut since = 0.0_f32;
            cx.animate(view.id(), "mode", move |app, dt| {
                since += dt;
                tick(app, view, &mut since)
            });
        }
        cx.notify();
    }
}

/// One frame of an open (or closing) mode: refresh the panels now and then,
/// and once Live mode's desktop has grown back, drop them and stop.
fn tick(app: &mut App, view: View<ModeView>, since: &mut f32) -> bool {
    let (mode, panels) = {
        let m = view.read(app);
        (m.mode, m.panels)
    };
    if mode == Mode::Live {
        let settled = app
            .find("desktop-stage")
            .and_then(|stage| app.scale_of(stage))
            .is_none_or(|scale| (scale - 1.0).abs() < 1e-4);
        if settled || !panels {
            view.update(app, |m, cx| {
                m.panels = false;
                m.ticking = false;
                cx.notify();
            });
            return false;
        }
        return true;
    }
    if *since >= REFRESH {
        *since = 0.0;
        App::notify(app, view.id());
    }
    true
}

impl Render for ModeView {
    fn render(&mut self, cx: &mut ViewContext<'_, Self>) -> Element {
        let viewport = cx.viewport();
        let shown = stage(self.mode, viewport);
        let view = cx.view();
        let mut root = div()
            .name("modes")
            .w_full()
            .h_full()
            .bg(Color::BLACK)
            .on_action(keys::DEBUG, move |cx| view.update(cx, |m, cx| m.toggle(cx)));
        // Beneath the desktop, so leaving the mode grows it back over them.
        if self.panels {
            let theme = cx.theme().clone();
            let open = stage(Mode::Debug, viewport);
            let live = self.live.read(cx);
            let host = self.modes.host_facts();
            if let Some(top) = open.top {
                root = root.child(top_panel(top, live, viewport, cx.scale_factor(), &theme));
            }
            if let Some(side) = open.side {
                root = root.child(side_panel(side, live, &host, &theme));
            }
        }
        root.child(
            div()
                .key("stage")
                .name("desktop-stage")
                .absolute(Rect::new(0.0, 0.0, viewport.width, viewport.height))
                .scale(shown.scale)
                .translate(shown.translate)
                // A key starts it: the large spring, without overshoot.
                .transition_with(Some(Transition::Settled(MotionClass::Large)))
                .child(Element::view(&self.desktop)),
        )
    }
}

fn top_panel(rect: Rect, live: &Live, viewport: Size, scale: f32, theme: &Theme) -> Element {
    let colors = theme.colors();
    let desktop = live.desktop();
    let workspaces = desktop.workspaces().len();
    let mut summary = String::new();
    let _ = write!(
        summary,
        "{} x {} at {scale}x   workspace {} of {workspaces}   {} windows",
        viewport.width,
        viewport.height,
        desktop.shown_workspace() + 1,
        desktop.stack().count()
    );
    div()
        .key("debug-top")
        .name("debug-top")
        .absolute(rect)
        .flex_row()
        .items_center()
        .gap(24.0)
        .px(20.0)
        .child(
            text("Debug")
                .font_size(15.0)
                .font_weight(600.0)
                .text_color(colors.text_primary),
        )
        .child(
            text(summary)
                .font_size(13.0)
                .text_color(colors.text_secondary)
                .truncate(),
        )
}

fn side_panel(rect: Rect, live: &Live, host: &[Fact], theme: &Theme) -> Element {
    let desktop = live.desktop();
    let focus = desktop.focus();
    let windows = desktop
        .stack()
        .take(MAX_ROWS)
        .map(|s| window_row(s, Some(s.id()) == focus, theme));
    let mut panel = div()
        .key("debug-side")
        .name("debug-side")
        .absolute(rect)
        .flex_col()
        .gap(6.0)
        .p(16.0)
        .clip()
        .child(heading("Windows", theme))
        .children(windows);
    if !host.is_empty() {
        panel = panel
            .child(heading("Pictures", theme))
            .children(host.iter().map(|f| fact_row(f.label, &f.value, theme)));
    }
    panel
}

fn heading(title: &'static str, theme: &Theme) -> Element {
    text(title)
        .font_size(12.0)
        .font_weight(600.0)
        .text_color(theme.colors().text_tertiary)
}

fn window_row(surface: &Surface, focused: bool, theme: &Theme) -> Element {
    let colors = theme.colors();
    let r = surface.rect();
    let state = match surface.state() {
        _ if surface.is_fullscreen() => "fullscreen",
        WindowState::Tiled => "tiled",
        WindowState::Floating => "floating",
        _ => "filled",
    };
    let name = if surface.app_id().is_empty() {
        surface.title()
    } else {
        surface.app_id()
    };
    let detail = format!(
        "{:?}  {:.0},{:.0} {:.0}x{:.0}  {state}",
        surface.id(),
        r.x,
        r.y,
        r.width,
        r.height
    );
    div()
        .flex_col()
        .child(
            text(name.to_owned())
                .font_size(13.0)
                .text_color(if focused {
                    colors.text_primary
                } else {
                    colors.text_secondary
                })
                .truncate(),
        )
        .child(
            text(detail)
                .font_size(12.0)
                .text_color(colors.text_tertiary)
                .truncate(),
        )
}

fn fact_row(label: &'static str, value: &str, theme: &Theme) -> Element {
    let colors = theme.colors();
    div()
        .flex_row()
        .gap(12.0)
        .child(
            text(label)
                .font_size(12.0)
                .text_color(colors.text_tertiary)
                .grow(),
        )
        .child(
            text(value.to_owned())
                .font_size(12.0)
                .text_color(colors.text_secondary),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn near(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-3
    }

    #[test]
    fn live_mode_is_the_desktop_whole() {
        let s = stage(Mode::Live, Size::new(1920.0, 1080.0));
        assert_eq!(s.scale, 1.0);
        assert_eq!(s.translate, Vec2::ZERO);
        assert!(s.top.is_none() && s.side.is_none());
    }

    /// The shrunk desktop's corners, as drawn: scaled about the centre,
    /// then moved.
    fn shown(s: &Stage, viewport: Size) -> Rect {
        let (cx, cy) = (viewport.width / 2.0, viewport.height / 2.0);
        let x = cx - cx * s.scale + s.translate.x;
        let y = cy - cy * s.scale + s.translate.y;
        Rect::new(x, y, viewport.width * s.scale, viewport.height * s.scale)
    }

    #[test]
    fn debug_keeps_the_bottom_left_corner_and_frees_the_top_and_right() {
        for viewport in [
            Size::new(1920.0, 1080.0),
            Size::new(1080.0, 1920.0),
            Size::new(3840.0, 2160.0),
        ] {
            let s = stage(Mode::Debug, viewport);
            let desk = shown(&s, viewport);
            assert!(near(desk.x, 0.0), "{viewport:?}: left {}", desk.x);
            assert!(
                near(desk.y + desk.height, viewport.height),
                "{viewport:?}: bottom"
            );
            let (top, side) = (s.top.unwrap(), s.side.unwrap());
            assert!(top.height >= DEBUG_TOP - 1e-3, "{viewport:?}: top {top:?}");
            assert!(
                side.width >= DEBUG_SIDE - 1e-3,
                "{viewport:?}: side {side:?}"
            );
            assert!(
                near(top.y + top.height, desk.y),
                "the top panel ends where the desktop starts"
            );
            assert!(
                near(side.x, desk.x + desk.width),
                "the side panel starts where it ends"
            );
        }
    }

    #[test]
    fn a_screen_too_small_for_the_panels_keeps_a_visible_desktop() {
        for viewport in [Size::new(300.0, 200.0), Size::new(0.0, 0.0)] {
            let s = stage(Mode::Debug, viewport);
            assert!(near(s.scale, MIN_SCALE), "{viewport:?}: {}", s.scale);
            assert!(s.translate.x.is_finite() && s.translate.y.is_finite());
        }
    }
}
