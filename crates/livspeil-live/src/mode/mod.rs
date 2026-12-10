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

mod debug;
mod input;
mod report;
mod switches;
pub use report::HostReport;
pub use switches::{Switch, Switches};
pub mod save;

use std::cell::RefCell;
use std::rc::Rc;

use livspeil_inspect::{Inspect, Inspection, Subject};
use livspeil_ui_core::{
    App, Element, Model, Phase, PointerFilter, Render, Transition, View, ViewContext, div,
};
use livspeil_ui_layout::{Rect, Size, Vec2};
use livspeil_ui_theme::{Color, MotionClass};
use livspeil_ui_widgets::Env;

use crate::Live;
use crate::keys;
use crate::view::DesktopView;

/// Height of the Debug mode's top panel.
pub const DEBUG_TOP: f32 = 56.0;
/// Width of the Debug mode's side panel.
pub const DEBUG_SIDE: f32 = 380.0;
/// The desktop is never shrunk below this, however small the screen.
const MIN_SCALE: f32 = 0.25;
/// Corner radius of the shrunk desktop, on screen.
const STAGE_RADIUS: f32 = 12.0;
/// How often open panels read their facts again, in seconds.
const REFRESH: f32 = 0.25;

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

/// The mode view's handle for hosts: what they report to the Debug mode
/// (the pictures, the Floor), each under its title, asked only while the
/// mode is open.
#[derive(Clone, Default)]
pub struct Modes {
    sources: Rc<RefCell<Vec<Source>>>,
    locator: Rc<RefCell<Option<Rc<dyn Locate>>>>,
    /// Told when the Debug mode opens (true) and closes (false).
    on_debug: Rc<RefCell<Vec<DebugHook>>>,
    switches: Switches,
}

/// Where a subject of a host's report is on the desktop, so the Debug mode
/// can outline it: its desk surface, and a rectangle in that surface's
/// client content (logical pixels from the content's top-left) when the
/// subject is part of it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Located {
    /// The desk surface showing it.
    pub surface: livspeil_desk::SurfaceId,
    /// Where in the surface's content, if not all of it.
    pub within: Option<livspeil_desk::Rect>,
}

/// A host that can say where its reports' subjects are (the pictures know
/// each Floor window's desk surface and each part's place).
pub trait Locate {
    /// Where `subject` is, if this host knows it.
    fn locate(&self, subject: Subject) -> Option<Located>;
}

/// Told when the Debug mode opens (true) and closes (false).
type DebugHook = Rc<dyn Fn(bool)>;

/// A report shown in the Debug mode, under its title.
type Source = (&'static str, Rc<dyn Inspect>);

impl std::fmt::Debug for Modes {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Modes")
            .field("sources", &self.sources.borrow().len())
            .field("locator", &self.locator.borrow().is_some())
            .field("on_debug", &self.on_debug.borrow().len())
            .finish()
    }
}

impl Modes {
    /// Report `source` in the Debug mode under `title` from now on, after
    /// the sources added before.
    pub fn add(&self, title: &'static str, source: Rc<dyn Inspect>) {
        self.sources.borrow_mut().push((title, source));
    }

    /// Locate the subjects of the hosts' reports with `locator` from now
    /// on.
    pub fn set_locator(&self, locator: Rc<dyn Locate>) {
        *self.locator.borrow_mut() = Some(locator);
    }

    /// The Debug mode's switches: hosts offer the ones they implement and
    /// read them where the behaviour is decided.
    #[must_use]
    pub fn switches(&self) -> Switches {
        self.switches.clone()
    }

    /// Call `f` with true when the Debug mode opens and false when it
    /// closes (a report that keeps more while it is open).
    pub fn on_debug(&self, f: impl Fn(bool) + 'static) {
        self.on_debug.borrow_mut().push(Rc::new(f));
    }

    fn debug_changed(&self, open: bool) {
        let hooks: Vec<_> = self.on_debug.borrow().clone();
        for hook in hooks {
            hook(open);
        }
    }

    fn locate(&self, subject: Subject) -> Option<Located> {
        self.locator.borrow().as_ref()?.locate(subject)
    }

    /// The sources' titles, in order.
    fn titles(&self) -> Vec<&'static str> {
        self.sources
            .borrow()
            .iter()
            .map(|(title, _)| *title)
            .collect()
    }

    /// The inspection of source `index`, asked now; empty past the end.
    fn inspect(&self, index: usize) -> Inspection {
        self.sources
            .borrow()
            .get(index)
            .map(|(_, source)| Inspection::of(&**source))
            .unwrap_or_default()
    }
}

/// The parent of the desktop: draws it through the mode's transform and,
/// outside Live mode, the mode's panels beneath it.
pub(crate) struct ModeView {
    live: Model<Live>,
    desktop: View<DesktopView>,
    modes: Modes,
    /// The Debug mode's panels (built once, drawn only while open).
    debug: debug::Panels,
    mode: Mode,
    /// The panels stay while the desktop grows back over them.
    panels: bool,
    /// The per-frame refresh is running.
    ticking: bool,
}

impl ModeView {
    pub(crate) fn new(
        app: &mut App,
        env: &Env,
        live: Model<Live>,
        desktop: View<DesktopView>,
        modes: Modes,
    ) -> Self {
        let debug = debug::Panels::new(app, env, live, modes.clone());
        ModeView {
            live,
            desktop,
            modes,
            debug,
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
        self.modes.debug_changed(self.mode == Mode::Debug);
        if self.mode == Mode::Live {
            self.debug.closed(cx, &self.modes);
        }
        if self.mode != Mode::Live {
            self.panels = true;
            // Facts at once, not a refresh period later.
            self.debug.refresh(cx, self.live, &self.modes);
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

impl ModeView {
    /// Where `subject` is in the desktop's space (output coordinates), and
    /// the radius of its corners: a desk surface's frame, or a part of its
    /// content.
    fn outline(&self, app: &App, subject: Subject) -> Option<(Rect, f32)> {
        let desktop = self.live.read(app).desktop();
        let (surface, within) = match subject {
            Subject::Surface(bits) => (desktop.stack().find(|s| s.id().bits() == bits)?, None),
            Subject::Workspace(_) | Subject::Client(_) => return None,
            Subject::Window(_) | Subject::Part { .. } => {
                let located = self.modes.locate(subject)?;
                (desktop.surface(located.surface)?, located.within)
            }
        };
        let (r, radius) = match within {
            None => (
                surface.rect(),
                crate::frame::frame_radius(surface, app.theme()),
            ),
            Some(part) => {
                let content = crate::live::content_rect(surface);
                let r = livspeil_desk::Rect::new(
                    content.x + part.x,
                    content.y + part.y,
                    part.width,
                    part.height,
                );
                (r, 0.0)
            }
        };
        Some((Rect::new(r.x, r.y, r.width, r.height), radius))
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
        let (debug, live, modes) = {
            let m = view.read(app);
            (m.debug.clone(), m.live, m.modes.clone())
        };
        debug.refresh(app, live, &modes);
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
            let open = stage(Mode::Debug, viewport);
            root = self.debug.render(root, &open);
            // What reaches the desktop and the panels, for the Input tab;
            // seen on the way down, never taken.
            let keys = self.debug.clone();
            root = root.on_key(Phase::Capture, move |ev, _| keys.record_key(ev));
            for filter in [
                PointerFilter::Down,
                PointerFilter::Up,
                PointerFilter::Move,
                PointerFilter::Scroll,
            ] {
                let pointer = self.debug.clone();
                root = root.on_pointer(filter, Phase::Capture, move |ev, cx| {
                    pointer.record_pointer(cx, ev);
                });
            }
        }
        let mut desktop = div()
            .key("stage")
            .name("desktop-stage")
            .absolute(Rect::new(0.0, 0.0, viewport.width, viewport.height))
            .scale(shown.scale)
            .translate(shown.translate)
            // A key starts it: the large spring, without overshoot.
            .transition_with(Some(Transition::Settled(MotionClass::Large)))
            .child(Element::view(&self.desktop));
        if self.panels {
            // Beside the panels, the desktop shows where it ends: rounded
            // corners and a hairline edge drawn over it (the desktop is
            // opaque), the same on screen at any scale (drawn in the
            // desktop's space, so divided by its scale), never in the
            // pointer's way.
            let open = stage(Mode::Debug, viewport).scale;
            let edge = cx.theme().colors().edge_unfocused;
            let radius = STAGE_RADIUS / open;
            desktop = desktop.rounded(radius).clip().child(
                div()
                    .key("stage-edge")
                    .absolute(Rect::new(0.0, 0.0, viewport.width, viewport.height))
                    .rounded(radius)
                    .border(1.0 / open, edge)
                    .hit_test(false),
            );
            // The selected subject, outlined where it is on the desktop.
            if let Some((rect, radius)) = self.debug.selected(cx).and_then(|s| self.outline(cx, s))
            {
                let ring = cx.theme().colors().focus_ring;
                desktop = desktop.child(
                    div()
                        .key("selection")
                        .name("debug-selection")
                        .absolute(rect)
                        .rounded(radius)
                        .border(2.0 / open, ring)
                        .hit_test(false),
                );
            }
        }
        root.child(desktop)
    }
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
