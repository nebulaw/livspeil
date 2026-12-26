// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The desktop's modes (A27). Live is the desktop itself. Another mode
//! (Debug now, Dream later) does not stack a surface over it: the desktop's
//! tree becomes a frame on a canvas, zoomed and panned freely and fit by
//! default ([`canvas`], A29), and the mode's panels dock around the canvas
//! under a header. Window layout, client sizes and input are untouched:
//! the desktop is drawn, and reached by the pointer, through one transform.
//!
//! In Live mode this costs three wrapper elements: no panels, no handlers,
//! no per-frame callback and no facts gathered.

mod canvas;
mod debug;
mod frame;
mod input;
mod report;
mod shell;
mod status;
mod switches;
mod timeline;
mod viewport;
pub use report::HostReport;
pub use switches::{Switch, Switches};
pub use timeline::{Drawn, FrameMark, Timeline, damaged_share};
pub mod save;

use std::cell::RefCell;
use std::rc::Rc;

use livspeil_inspect::{Inspect, Inspection, Subject};
use livspeil_ui_core::{
    App, DragPhase, Element, KeyEvent, Model, Modifiers, Phase, PointerFilter, PointerKind, Render,
    Transition, View, ViewContext, div,
};
use livspeil_ui_layout::{Point, Rect, Size, Vec2};
use livspeil_ui_theme::{Color, MotionClass};
use livspeil_ui_widgets::Env;
use livspeil_ui_widgets::scroll_zoom;

use crate::Live;
use crate::keys;
use crate::view::DesktopView;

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
    timeline: Timeline,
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

    /// The Debug mode's frame timeline: the host that owns the frame loop
    /// records into it while the mode is open.
    #[must_use]
    pub fn timeline(&self) -> Timeline {
        self.timeline.clone()
    }

    /// Call `f` with true when the Debug mode opens and false when it
    /// closes (a report that keeps more while it is open).
    pub fn on_debug(&self, f: impl Fn(bool) + 'static) {
        self.on_debug.borrow_mut().push(Rc::new(f));
    }

    fn debug_changed(&self, open: bool) {
        self.timeline.set_recording(open);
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
    /// The desktop's modifier, as the keymap writes it (the canvas zooms
    /// with it held).
    modifier: &'static str,
    /// The drag in progress pans the canvas (it began outside the frame);
    /// kept here, as the handlers are rebuilt with every render.
    panning: Rc<std::cell::Cell<bool>>,
}

impl ModeView {
    pub(crate) fn new(
        app: &mut App,
        env: &Env,
        live: Model<Live>,
        desktop: View<DesktopView>,
        modes: Modes,
        modifier: &'static str,
    ) -> Self {
        let drawing = desktop.read(app).drawing();
        let debug = debug::Panels::new(app, env, live, modes.clone(), drawing);
        ModeView {
            live,
            desktop,
            modes,
            debug,
            mode: Mode::Live,
            panels: false,
            ticking: false,
            modifier,
            panning: Rc::default(),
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
            self.debug.opened(cx);
            // Facts at once, not a refresh period later.
            self.debug.refresh(cx, self.live, &self.modes);
        }
        if !self.ticking {
            self.ticking = true;
            let view = cx.view();
            let mut since = 0.0_f32;
            cx.animate(view.id(), "mode", move |app, dt| {
                tick(app, view, dt, &mut since)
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
fn tick(app: &mut App, view: View<ModeView>, dt: f32, since: &mut f32) -> bool {
    *since += dt;
    let (mode, panels) = {
        let m = view.read(app);
        (m.mode, m.panels)
    };
    if mode == Mode::Live {
        // Closed once the panels are gone: the canvas is the screen again.
        let settled = view.read(app).debug.presence(app) <= 0.0;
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
    view.read(app).modes.timeline.tick(dt);
    let debug = view.read(app).debug.clone();
    debug.tick(app, dt);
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
        let full = Rect::new(0.0, 0.0, viewport.width, viewport.height);
        let open = self.mode == Mode::Debug;
        let view = cx.view();
        let mut root = div()
            .name("modes")
            .w_full()
            .h_full()
            .bg(Color::BLACK)
            .on_action(keys::DEBUG, move |cx| view.update(cx, |m, cx| m.toggle(cx)));
        // Where the frame is on the canvas (the whole screen in Live mode).
        let (area, look) = if self.panels {
            (self.debug.area(cx, viewport), self.debug.look(cx))
        } else {
            (full, canvas::Look::default())
        };
        // The frame is the desktop's screen: emulated only while the panels
        // are up (closing gives the real one back). Read only then: Live
        // mode's view never redraws with the desktop.
        let stage = if self.panels {
            self.debug.stage(cx)
        } else {
            viewport
        };
        let shown = look.framing.canvas(area, stage);
        // The panels' presence moves the frame in step with them: between
        // the whole screen (0) and where the view puts it on the settled
        // canvas (1). The canvas grows and shrinks on the same presence,
        // so the frame never leaves it.
        let presence = if self.panels {
            self.debug.presence(cx)
        } else {
            0.0
        };
        let moving = presence > 0.0 && presence < 1.0;
        let (scale, translate) = if !self.panels {
            (1.0, Vec2::ZERO)
        } else if moving {
            let settled = look
                .framing
                .canvas(self.debug.settled_area(cx, viewport), stage);
            let (s, t) = canvas::transform(settled, stage);
            (1.0 + (s - 1.0) * presence, t * presence)
        } else if open {
            canvas::transform(shown, stage)
        } else {
            (1.0, Vec2::ZERO)
        };
        // Beneath the desktop, so leaving the mode grows it back over them.
        if self.panels {
            root = self.debug.render(cx, root, viewport);
            root = self.recorded(root);
        }
        if open {
            root = locked_keys(zoom_keys(root, &self.debug), &self.debug);
        }
        // A gesture moves the frame at once; a command or the mode
        // changing animates it, with the large spring, without overshoot.
        // While the panels come or go, the presence moves it.
        let transition =
            (!(open && look.instant) && !moving).then_some(Transition::Settled(MotionClass::Large));
        let mut desktop = div()
            .key("stage")
            .name("desktop-stage")
            .absolute(Rect::new(0.0, 0.0, stage.width, stage.height))
            .scale(scale)
            .translate(translate)
            .transition_with(transition)
            .child(Element::view(&self.desktop));
        if self.panels {
            // The scale drawn (mid-change it is not the view's zoom).
            desktop = self.annotated(cx, desktop, scale.max(1e-3), stage, presence);
        }
        // The canvas clips the frame while the mode is open; inside it,
        // coordinates stay the screen's, so opening and closing never jump.
        let clip = if self.panels { area } else { full };
        let room = div()
            .key("canvas")
            .name("debug-canvas")
            .absolute(clip)
            .clip();
        // Open, the canvas is the stage card's well: darker than the card,
        // so the frame stands on it.
        let room = if self.panels {
            room.bg(cx.theme().colors().surface[0].with_alpha(presence))
        } else {
            room
        };
        let room = room.child(
            div()
                .key("canvas-space")
                .absolute(Rect::new(-clip.x, -clip.y, viewport.width, viewport.height))
                .child(desktop),
        );
        root.child(if open {
            gestures(room, &self.debug, self.modifier, self.panning.clone())
        } else {
            room
        })
    }
}

impl ModeView {
    /// A key pressed or let go, whoever gets it, for the Input tab.
    pub(crate) fn record_key(&self, ev: &KeyEvent) {
        if self.panels {
            self.debug.record_key(ev);
        }
    }

    /// Whether the Debug mode is shown.
    pub(crate) fn is_debug(&self) -> bool {
        self.mode == Mode::Debug
    }

    /// Whether Lock input holds: keys and the pointer reach nothing but the
    /// mode's own.
    pub(crate) fn input_locked(&self, app: &App) -> bool {
        self.is_debug() && self.debug.options(app).lock_input
    }

    /// What the pointer does to the desktop and the panels, for the Input
    /// tab; seen on the way down, never taken.
    fn recorded(&self, mut root: Element) -> Element {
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
        root
    }

    /// The frame's edge and the selected subject, drawn over the desktop in
    /// its own space (so divided by `zoom` to be the same on screen at any
    /// zoom), never in the pointer's way. The edge's corners and line come
    /// and go with the panels' `presence`, so Live mode's screen is square.
    fn annotated(
        &self,
        cx: &ViewContext<'_, Self>,
        desktop: Element,
        zoom: f32,
        stage: Size,
        presence: f32,
    ) -> Element {
        let colors = cx.theme().colors();
        let radius = STAGE_RADIUS * presence / zoom;
        let mut desktop = desktop.rounded(radius).clip().child(
            div()
                .key("stage-edge")
                .absolute(Rect::new(0.0, 0.0, stage.width, stage.height))
                .rounded(radius)
                .border(
                    1.0 / zoom,
                    colors
                        .edge_unfocused
                        .with_alpha(colors.edge_unfocused.a * presence),
                )
                .hit_test(false),
        );
        if let Some((rect, radius)) = self.debug.selected(cx).and_then(|s| self.outline(cx, s)) {
            desktop = desktop.child(
                div()
                    .key("selection")
                    .name("debug-selection")
                    .absolute(rect)
                    .rounded(radius)
                    .border(2.0 / zoom, colors.focus_ring)
                    .hit_test(false),
            );
        }
        desktop
    }
}

/// Whether the desktop's `modifier` (as the keymap writes it) is held.
fn held(modifier: &str, m: Modifiers) -> bool {
    match modifier {
        "super" | "cmd" | "meta" => m.cmd,
        "alt" => m.alt,
        "ctrl" => m.ctrl,
        _ => false,
    }
}

/// How far a wheel line pans the canvas.
const LINE: f32 = 40.0;

/// The canvas's input filter: its own gestures and the viewport options, in
/// one place, before the desktop sees an event (A29 slices 1 and 7).
///
/// Mod+scroll anywhere zooms about the pointer; outside the frame, scroll
/// and drag pan and ctrl+scroll zooms too (none of it while the view is
/// locked); a press there leaves the keyboard with the desktop. On the
/// frame, the pointer belongs to the desktop and its apps unless Pick
/// (a press selects the window under it) or Lock input holds it: then
/// the press is claimed here, so nothing below is pressed, dragged or
/// clicked by it.
fn gestures(
    room: Element,
    debug: &debug::Panels,
    modifier: &'static str,
    panning: Rc<std::cell::Cell<bool>>,
) -> Element {
    let frame = |app: &App, debug: &debug::Panels| {
        let (area, stage) = (debug.area(app, app.viewport()), debug.stage(app));
        canvas::frame(debug.look(app).framing.canvas(area, stage), stage)
    };
    let (scroll, drag, press) = (debug.clone(), debug.clone(), debug.clone());
    let mut room = room
        .on_pointer(PointerFilter::Scroll, Phase::Capture, move |ev, cx| {
            let PointerKind::Scroll(delta) = ev.kind else {
                return;
            };
            let options = scroll.options(cx);
            let outside = !frame(cx, &scroll).contains(ev.position);
            let at = ev.position;
            if !options.lock_view
                && (held(modifier, ev.modifiers) || (outside && ev.modifiers.ctrl))
            {
                let factor = scroll_zoom(delta);
                scroll.change_view(cx, true, |f, area, stage| {
                    f.zoom_at(area, stage, at, factor);
                });
            } else if !options.lock_view && outside {
                let by = delta.pixels(LINE);
                scroll.change_view(cx, true, |f, area, stage| f.pan_by(area, stage, by));
            } else if outside || !options.holds_pointer() {
                return;
            }
            cx.stop_propagation();
        })
        .on_pointer(PointerFilter::Down, Phase::Capture, move |ev, cx| {
            if !frame(cx, &press).contains(ev.position) {
                if let Some(desktop) = cx.find("desktop") {
                    cx.focus(desktop);
                }
                return;
            }
            let options = press.options(cx);
            if options.pick {
                press.pick(cx, ev.position);
            }
            if options.holds_pointer() {
                cx.stop_propagation();
            }
        });
    for filter in [PointerFilter::Up, PointerFilter::Move] {
        let held_by = debug.clone();
        room = room.on_pointer(filter, Phase::Capture, move |ev, cx| {
            if held_by.options(cx).holds_pointer() && frame(cx, &held_by).contains(ev.position) {
                cx.stop_propagation();
            }
        });
    }
    room.on_drag(move |ev, cx| {
        if ev.phase == DragPhase::Start {
            panning.set(!drag.options(cx).lock_view && !frame(cx, &drag).contains(ev.start));
        }
        if panning.get() {
            let by = ev.delta;
            drag.change_view(cx, true, |f, area, stage| f.pan_by(area, stage, by));
        }
        if matches!(ev.phase, DragPhase::End | DragPhase::Cancel) {
            panning.set(false);
        }
    })
}

/// While Lock input holds, keys reach nothing here: the Debug mode's own were
/// taken above (`root.rs`).
fn locked_keys(root: Element, debug: &debug::Panels) -> Element {
    let debug = debug.clone();
    root.on_key(Phase::Capture, move |_, cx| {
        if debug.options(cx).lock_input {
            cx.stop_propagation();
        }
    })
}

/// Mod+0 fits the frame, mod+equal and mod+minus zoom in and out about the
/// canvas's centre.
fn zoom_keys(root: Element, debug: &debug::Panels) -> Element {
    let centre = |area: Rect| Point::new(area.x + area.width / 2.0, area.y + area.height / 2.0);
    let (fit, zoom_in, zoom_out) = (debug.clone(), debug.clone(), debug.clone());
    root.on_action(keys::DEBUG_FIT, move |cx| {
        fit.change_view(cx, false, |f, _, _| *f = canvas::Framing::Fit);
    })
    .on_action(keys::DEBUG_ZOOM_IN, move |cx| {
        zoom_in.change_view(cx, false, |f, area, stage| {
            f.zoom_at(area, stage, centre(area), canvas::STEP);
        });
    })
    .on_action(keys::DEBUG_ZOOM_OUT, move |cx| {
        zoom_out.change_view(cx, false, |f, area, stage| {
            f.zoom_at(area, stage, centre(area), 1.0 / canvas::STEP);
        });
    })
}
