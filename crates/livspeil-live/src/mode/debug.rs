// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The Debug mode's panels (A28). The header across the top says what the
//! screen and the desktop are and how the canvas is zoomed; below it the
//! panels dock around the canvas (A29), resizable: the side panel has one
//! tab per report (Desktop first,
//! then each source a host added: Pictures, Floor) and shows the visible
//! tab's inspection, scrollable, with rows about a subject selectable.
//!
//! The mode's tick asks only the visible tab, a few times a second, and
//! the panels re-render only when the answer changed. Selection belongs to
//! its tab: it is dropped when the tab changes or when its subject is no
//! longer in the answer (a window closed). Built once at mount, the panels
//! cost nothing while the mode is closed: they are not in the tree and
//! nothing asks.
//!
//! Freeze stops the refresh, so a moment can be read; it ends when the
//! mode closes. Save writes every report and the recent log for a bug
//! report ([`super::save`]), the visible tab as shown when frozen; the
//! file is written off the UI thread. The switches a host offers
//! ([`super::Switches`]) are toggles in the top panel; they turn off when
//! the mode closes.

use std::cell::{Cell, RefCell};
use std::fmt::Write as _;
use std::rc::Rc;

use livspeil_inspect::{Inspect, Inspection, Inspector, Row, Subject};
use livspeil_ui_core::{
    App, Element, KeyEvent, Model, Phase, PointerEvent, PointerFilter, Render, Role, View,
    ViewContext, div, text,
};
use livspeil_ui_layout::{DockEdge, Rect, Size};
use livspeil_ui_widgets::{Button, DockView, Env, ScrollView, Tabs, Toggle};

use super::canvas::{self, Framing, Look};
use super::frame::{self, GAP, RADIUS, STATUS};
use super::input::InputLog;
use super::shell::ShellBar;
use super::status::{Status, StatusStrip};
use super::timeline::TimelinePanel;
use super::viewport::{VIEWPORT_BAR, ViewportBar, ViewportOptions};
use super::{Modes, Switch, Switches};
use crate::Live;

/// The side panel's width when first shown, and its narrowest.
const SIDE: (f32, f32) = (380.0, 240.0);
/// The bottom panel's height when first shown, and its lowest.
const BOTTOM: (f32, f32) = (160.0, 96.0);
/// The canvas is never squeezed below this by the panels.
const CANVAS_MIN: Size = Size::new(320.0, 200.0);

/// Indent per level of an inspection.
const INDENT: f32 = 12.0;
/// The tabs always there, before the hosts' sources: Desk's report and
/// the Input report ([`super::input`]).
const BUILT_IN: [&str; 2] = ["Desktop", "Input"];

/// The report of `tab`, asked now: one rule for the refresh and the save.
fn ask(app: &App, live: Model<Live>, modes: &Modes, input: &InputLog, tab: usize) -> Inspection {
    struct InputNow<'a>(&'a App, &'a Live, &'a InputLog);
    impl Inspect for InputNow<'_> {
        fn inspect(&self, out: &mut Inspector<'_>) {
            super::input::report(self.0, self.1, self.2, out);
        }
    }
    match tab {
        0 => Inspection::of(live.read(app).desktop()),
        1 => Inspection::of(&InputNow(app, live.read(app), input)),
        n => modes.inspect(n - BUILT_IN.len()),
    }
}

/// What the side panel shows: the visible tab's latest answer and the
/// selected subject in it.
#[derive(Debug, Default)]
pub(super) struct DebugState {
    /// The tab `shown` answers for.
    tab: usize,
    shown: Inspection,
    selected: Option<Subject>,
    /// The refresh is stopped.
    frozen: bool,
    /// What the last save did, for the top panel.
    saved: Option<String>,
    /// The motion speed before Slow motion, to give back.
    speed_before_slow: Option<f32>,
}

/// Slow motion's factor.
const SLOW: f32 = 0.2;

/// Turn `switch` on or off, and carry out the switches Live implements
/// itself (Slow motion: the app's motion speed, given back afterwards
/// unless the motion configuration changed meanwhile).
fn apply(app: &mut App, switches: &Switches, state: Model<DebugState>, switch: Switch, on: bool) {
    switches.set(switch, on);
    if switch == Switch::SlowMotion {
        let mut motion = app.motion().clone();
        let before = state.read(app).speed_before_slow;
        let speed = match (switches.is_on(Switch::SlowMotion), before) {
            (true, None) => {
                state.update(app, |s, _| s.speed_before_slow = Some(motion.speed));
                Some(motion.speed * SLOW)
            }
            (false, Some(before)) => {
                state.update(app, |s, _| s.speed_before_slow = None);
                ((motion.speed - before * SLOW).abs() < 1e-6).then_some(before)
            }
            _ => None,
        };
        if let Some(speed) = speed {
            motion.speed = speed;
            app.set_motion(motion);
        }
    }
    state.update(app, |_, cx| cx.notify());
}

impl DebugState {
    /// Take a new answer for `tab`; true when anything shown changed.
    fn answer(&mut self, tab: usize, shown: Inspection) -> bool {
        let selected = self
            .selected
            .filter(|s| tab == self.tab && shown.about(*s).next().is_some());
        let changed = tab != self.tab || shown != self.shown || selected != self.selected;
        self.tab = tab;
        self.shown = shown;
        self.selected = selected;
        changed
    }

    /// Select `subject`, or drop the selection when it is selected.
    fn select(&mut self, subject: Subject) {
        self.selected = (self.selected != Some(subject)).then_some(subject);
    }
}

/// The Debug mode's panels and what they share.
#[derive(Clone)]
pub(super) struct Panels {
    live: Model<Live>,
    modes: Modes,
    state: Model<DebugState>,
    /// A save waiting for its reports.
    saving: Saving,
    /// The canvas's viewport bar, and its options.
    bar: View<ViewportBar>,
    options: Model<ViewportOptions>,
    tab: Model<usize>,
    tabs: View<Tabs>,
    /// The Shell's mode bar, holding the mode's top panel.
    shell: View<ShellBar<TopPanel>>,
    /// The stage card's status strip and what it says.
    strip: View<StatusStrip>,
    status: Model<Status>,
    /// The panels around the canvas.
    dock: View<DockView>,
    /// How the canvas is looked at.
    look: Model<Look>,
    /// The bottom panel, and the timeline's revision it last drew.
    timeline: View<TimelinePanel>,
    drawn: Rc<Cell<u64>>,
    input: Rc<RefCell<InputLog>>,
}

impl Panels {
    pub(super) fn new(
        app: &mut App,
        env: &Env,
        live: Model<Live>,
        modes: Modes,
        drawing: Model<crate::drawing::Drawing>,
    ) -> Self {
        let state = app.new_model(DebugState::default());
        let tab = app.new_model(0_usize);
        let input = Rc::new(RefCell::new(InputLog::default()));
        modes.switches().offer(Switch::SlowMotion);
        let tabs = app.new_view(Tabs::new(env, tab, BUILT_IN).label("Debug reports"));
        let rows = app.new_view(Rows { state });
        let scroll = app.new_view(
            ScrollView::new(env, move |_, _| Element::view(&rows))
                .name("debug-rows")
                .label("Report")
                .focusable(false),
        );
        let side = app.new_view(SidePanel { tabs, scroll });
        let timeline = app.new_view(TimelinePanel {
            timeline: modes.timeline(),
        });
        let dock = app.new_view(
            // The center is the stage card: the viewport bar, the canvas
            // and the status strip are drawn over it.
            DockView::new(|_| div().name("debug-stage").w_full().h_full())
                .panel(DockEdge::Right, SIDE.0, SIDE.1, move |_| {
                    div()
                        .name("debug-side")
                        .w_full()
                        .h_full()
                        .child(Element::view(&side))
                })
                .panel(DockEdge::Bottom, BOTTOM.0, BOTTOM.1, move |_| {
                    div()
                        .name("debug-bottom")
                        .w_full()
                        .h_full()
                        .child(Element::view(&timeline))
                })
                .center_min(CANVAS_MIN.width, CANVAS_MIN.height + VIEWPORT_BAR + STATUS)
                .gap(GAP)
                .margin(GAP)
                .cards(RADIUS)
                .center_card()
                // In with the mode, out with it (see `opened`, `closed`).
                .absent()
                .name("debug-dock"),
        );
        let look = app.new_model(Look::default());
        // A splitter drag (or a panel sliding) moves the canvas's edge: the
        // frame follows it at once.
        app.observe(dock.id(), move |app| {
            look.update(app, |look, cx| {
                look.instant = true;
                cx.notify();
            });
        });
        let bar = ViewportBar::new(app, env, live, look, dock, drawing);
        let options = bar.options();
        let bar = app.new_view(bar);
        let saving = Saving::default();
        let top = app.new_view(TopPanel {
            live,
            modes: modes.clone(),
            state,
            input: input.clone(),
            saving: saving.clone(),
        });
        let shell = app.new_view(ShellBar {
            mode: 1,
            claim: top,
        });
        let status = app.new_model(Status::default());
        let strip = app.new_view(StatusStrip { status });
        let panels = Panels {
            live,
            modes: modes.clone(),
            state,
            saving,
            bar,
            options,
            tab,
            tabs,
            shell,
            strip,
            status,
            dock,
            look,
            timeline,
            drawn: Rc::default(),
            input,
        };
        // A tab chosen is answered at once, not a refresh period later.
        let chosen = panels.clone();
        app.observe(tab.id(), move |app| chosen.refresh(app, live, &modes));
        panels
    }

    /// Ask the visible tab for its report now, and redraw if it changed.
    /// A frame `dt` seconds after the last: a save waiting for its
    /// reports is written once they had time to answer.
    pub(super) fn tick(&self, app: &mut App, dt: f32) {
        let Some(waited) = self.saving.0.get() else {
            return;
        };
        let waited = waited + dt;
        if waited < SAVE_WAIT {
            self.saving.0.set(Some(waited));
            return;
        }
        self.saving.0.set(None);
        save(
            app,
            self.live,
            &self.modes,
            self.state,
            &self.input.borrow(),
        );
    }

    pub(super) fn refresh(&self, app: &mut App, live: Model<Live>, modes: &Modes) {
        self.sync_tabs(app, modes);
        let revision = modes.timeline().revision();
        if self.drawn.replace(revision) != revision {
            self.timeline.update(app, |_, cx| cx.notify());
        }
        if self.state.read(app).frozen && *self.tab.read(app) == self.state.read(app).tab {
            return;
        }
        let tab = *self.tab.read(app);
        let shown = ask(app, live, modes, &self.input.borrow(), tab);
        self.state.update(app, |state, cx| {
            if state.answer(tab, shown) {
                cx.notify();
            }
        });
    }

    /// A key event while the panels are up, for the Input tab.
    pub(super) fn record_key(&self, event: &KeyEvent) {
        self.input.borrow_mut().key(event);
    }

    /// A pointer event while the panels are up, with the element under it;
    /// the status strip follows it on the canvas.
    pub(super) fn record_pointer(&self, app: &mut App, event: &PointerEvent) {
        let under = app.hit_test(event.position).and_then(|id| app.label(id));
        self.input.borrow_mut().pointer(event, under);
        let now = self.status_at(app, event.position);
        self.status.update(app, |status, cx| {
            if *status != now {
                *status = now;
                cx.notify();
            }
        });
    }

    /// What the status strip says with the pointer at `at` (a screen
    /// point): where that is on the frame, and the window there.
    fn status_at(&self, app: &App, at: livspeil_ui_layout::Point) -> Status {
        let area = self.area(app, app.viewport());
        if !area.contains(at) {
            return Status::default();
        }
        let stage = self.stage(app);
        let p = self.look(app).framing.canvas(area, stage).to_canvas(at);
        if p.x < 0.0 || p.y < 0.0 || p.x >= stage.width || p.y >= stage.height {
            return Status::default();
        }
        let desktop = self.live.read(app).desktop();
        let window = desktop
            .window_at(livspeil_desk::Point::new(p.x, p.y))
            .and_then(|id| desktop.surface(id))
            .map(|s| s.title().to_owned());
        #[allow(clippy::cast_possible_truncation)]
        let at = Some((p.x.floor() as i32, p.y.floor() as i32));
        Status { at, window }
    }

    /// The mode opened: the stage drawn as the bar last chose.
    pub(super) fn opened(&self, app: &mut App) {
        let bar = self.bar;
        bar.update(app, |bar, cx| bar.opened(cx));
        // The panels come in from their edges as the canvas shrinks.
        DockView::set_present(self.dock, app, true);
    }

    /// How present the panels are (0: gone, 1: in place), read so a view
    /// drawing in step with them redraws as they move.
    pub(super) fn presence(&self, app: &App) -> f32 {
        self.dock.read(app).presence()
    }

    /// The canvas once the panels are in place: where opening goes.
    pub(super) fn settled_area(&self, app: &App, viewport: Size) -> Rect {
        frame::settled(self.dock.read(app), viewport).canvas
    }

    /// The mode closed: a freeze ends with it, and what it saw is
    /// forgotten.
    pub(super) fn closed(&self, app: &mut App, modes: &Modes) {
        self.input.borrow_mut().clear();
        // The viewport options, the view and the emulated screen are the
        // mode's: the next opening fits the real screen again, every
        // option off.
        let bar = self.bar;
        bar.update(app, |bar, cx| bar.closed(cx));
        self.change_view(app, false, |framing, _, _| *framing = Framing::Fit);
        // The panels go to their edges as the canvas grows to the screen.
        DockView::set_present(self.dock, app, false);
        let switches = modes.switches();
        for switch in Switch::ALL {
            apply(app, &switches, self.state, switch, false);
        }
        self.state.update(app, |state, cx| {
            if state.frozen || state.saved.is_some() {
                state.frozen = false;
                state.saved = None;
                cx.notify();
            }
        });
    }

    /// One tab per source: hosts add sources after the panels are built.
    fn sync_tabs(&self, app: &mut App, modes: &Modes) {
        let titles = modes.titles();
        let have = self.tabs.read(app).items().len();
        let want = BUILT_IN.len() + titles.len();
        if have >= want {
            return;
        }
        let chosen = *self.tab.read(app);
        for title in &titles[have - BUILT_IN.len()..] {
            Tabs::push(self.tabs, app, *title);
        }
        {
            // Pushing chooses the new tab; keep the reader's.
            self.tab.update(app, |tab, _| *tab = chosen);
        }
    }

    /// The selected subject (read, so a view drawing it redraws when it
    /// changes).
    pub(super) fn selected(&self, app: &App) -> Option<Subject> {
        self.state.read(app).selected
    }

    /// The mode bar across the top and the cards below it, on a screen of
    /// `viewport` (see [`frame`]); the canvas is drawn over the stage card
    /// by the mode's view.
    pub(super) fn render(&self, app: &App, root: Element, viewport: Size) -> Element {
        let f = frame::frame(self.dock.read(app), viewport);
        // All the mode's chrome in one place, so one rule keeps the
        // desktop's keys whatever in it is pressed: gaps, bars, panels.
        let chrome = div()
            .key("debug-chrome")
            .name("debug-chrome")
            .absolute(Rect::new(0.0, 0.0, viewport.width, viewport.height))
            .child(
                div()
                    .key("debug-top")
                    .name("debug-top")
                    .absolute(f.shell)
                    .clip()
                    .child(Element::view(&self.shell)),
            )
            .child(
                div()
                    .key("debug-panels")
                    .absolute(f.body)
                    .child(Element::view(&self.dock)),
            )
            .child(
                div()
                    .key("debug-viewport")
                    .absolute(f.bar)
                    .opacity(f.presence)
                    .clip()
                    .child(Element::view(&self.bar)),
            )
            .child(
                div()
                    .key("debug-status")
                    .absolute(f.status)
                    .opacity(f.presence)
                    .clip()
                    .hit_test(false)
                    .child(Element::view(&self.strip)),
            );
        root.child(keep_desktop_focus(chrome))
    }

    /// The canvas on a screen of `viewport`.
    pub(super) fn area(&self, app: &App, viewport: Size) -> Rect {
        canvas::area(app, self.dock, viewport)
    }

    /// The view (read, so a view drawing it redraws when it changes).
    pub(super) fn look(&self, app: &App) -> Look {
        *self.look.read(app)
    }

    /// Change the view; `instant` when a gesture drives it.
    pub(super) fn change_view(
        &self,
        app: &mut App,
        instant: bool,
        f: impl FnOnce(&mut Framing, Rect, Size),
    ) {
        let stage = self.stage(app);
        canvas::change(app, self.look, self.dock, stage, instant, f);
    }

    /// The frame's size: the desktop's screen.
    pub(super) fn stage(&self, app: &App) -> Size {
        super::viewport::stage(app, self.live)
    }

    /// What the viewport options are set to (read, so a view drawing them
    /// redraws when they change).
    pub(super) fn options(&self, app: &App) -> ViewportOptions {
        *self.options.read(app)
    }

    /// Pick the window drawn at `at` (a screen point): select it in the
    /// Desktop tab.
    pub(super) fn pick(&self, app: &mut App, at: livspeil_ui_layout::Point) {
        let (area, stage) = (self.area(app, app.viewport()), self.stage(app));
        let p = self.look(app).framing.canvas(area, stage).to_canvas(at);
        let Some(id) = self
            .live
            .read(app)
            .desktop()
            .window_at(livspeil_desk::Point::new(p.x, p.y))
        else {
            return;
        };
        tracing::info!(window = %id, "debug pick");
        self.tab.update(app, |tab, cx| {
            if *tab != 0 {
                *tab = 0;
                cx.notify();
            }
        });
        let modes = self.modes.clone();
        self.refresh(app, self.live, &modes);
        self.state.update(app, |state, cx| {
            state.selected = Some(Subject::Surface(id.bits()));
            cx.notify();
        });
    }
}

/// Using the mode's chrome with the pointer leaves keyboard focus with
/// the desktop: nothing in it takes keys yet, so a control pressed there
/// (a tab, a toggle) gives focus back. A press on something that takes no
/// focus at all already leaves keys with the desktop, the window's home for
/// keys (`Element::focus_home`).
pub(super) fn keep_desktop_focus(el: Element) -> Element {
    el.on_pointer(PointerFilter::Down, Phase::Bubble, |_, cx| {
        if let Some(desktop) = cx.find("desktop") {
            cx.focus(desktop);
        }
    })
}

/// What the screen and the desktop are, in one line, and the Freeze and
/// Save buttons.
struct TopPanel {
    live: Model<Live>,
    modes: Modes,
    state: Model<DebugState>,
    input: Rc<RefCell<InputLog>>,
    saving: Saving,
}

/// A save under way: how long since every report was asked for. The
/// host's reports (timing, pictures) are answered at its next frame and
/// the Floor's over its channel, so the save is written [`SAVE_WAIT`]
/// later, with their answers.
#[derive(Clone, Debug, Default)]
pub(super) struct Saving(Rc<std::cell::Cell<Option<f32>>>);

/// How long a save waits for the reports it asked for.
const SAVE_WAIT: f32 = 0.3;

/// Ask every report for an answer, so the hosts answer before the save is
/// written (see [`Saving`]).
fn ask_all(
    app: &App,
    live: Model<Live>,
    modes: &Modes,
    state: Model<DebugState>,
    input: &InputLog,
) {
    let tabs = BUILT_IN.len() + modes.titles().len();
    let frozen = {
        let current = state.read(app);
        current.frozen.then_some(current.tab)
    };
    for tab in (0..tabs).filter(|&t| Some(t) != frozen) {
        let _ = ask(app, live, modes, input, tab);
    }
}

/// Save every report (the visible one as shown, if frozen) and the log,
/// written off the UI thread.
fn save(
    app: &mut App,
    live: Model<Live>,
    modes: &Modes,
    state: Model<DebugState>,
    input: &InputLog,
) {
    let mut titles = BUILT_IN.to_vec();
    titles.extend(modes.titles());
    let reports: Vec<(&str, Inspection)> = {
        let current = state.read(app);
        titles
            .iter()
            .enumerate()
            .map(|(i, title)| {
                let inspection = if current.frozen && i == current.tab {
                    current.shown.clone()
                } else {
                    ask(app, live, modes, input, i)
                };
                (*title, inspection)
            })
            .collect()
    };
    let mut reports = reports;
    let frames = Inspection::of(&modes.timeline());
    reports.push(("Frames", frames));
    let saved = super::save::snapshot(&reports, crate::log_ring::LogRing::installed().as_ref());
    let status = match super::save::dir() {
        None => "Not saved: no state directory".to_owned(),
        Some(dir) => {
            let status = format!("Saved {}", dir.join(format!("{}.toml", saved.id)).display());
            let spawned = std::thread::Builder::new()
                .name("debug-save".into())
                .spawn(move || match super::save::write(&dir, &saved) {
                    Ok(path) => tracing::info!(path = %path.display(), "Debug mode saved"),
                    Err(error) => tracing::warn!(%error, "cannot save the Debug mode"),
                });
            match spawned {
                Ok(_) => status,
                Err(error) => format!("Not saved: {error}"),
            }
        }
    };
    state.update(app, |state, cx| {
        state.saved = Some(status);
        cx.notify();
    });
}

impl Render for TopPanel {
    fn render(&mut self, cx: &mut ViewContext<'_, Self>) -> Element {
        let (viewport, real_scale) = (cx.viewport(), cx.scale_factor());
        let live = self.live.read(cx);
        let ((screen, scale), emulated) =
            (live.screen(viewport, real_scale), live.emulated().is_some());
        let colors = *cx.theme().colors();
        let theme = cx.theme().clone();
        let switches = self.modes.switches();
        let (frozen, saved) = {
            let state = self.state.read(cx);
            (state.frozen, state.saved.clone())
        };
        let desktop = self.live.read(cx).desktop();
        let mut summary = String::new();
        let _ = write!(
            summary,
            "{} x {} at {scale}x{}   workspace {} of {}   {} windows",
            screen.width,
            screen.height,
            if emulated { " (emulated)" } else { "" },
            desktop.shown_workspace() + 1,
            desktop.workspaces().len(),
            desktop.stack().count()
        );
        div()
            .w_full()
            .h_full()
            .flex_row()
            .items_center()
            .gap(24.0)
            .px(16.0)
            .child(
                text(summary)
                    .font_size(13.0)
                    .text_color(colors.text_secondary)
                    .truncate()
                    .grow(),
            )
            .children(saved.map(|saved| {
                text(saved)
                    .font_size(12.0)
                    .text_color(colors.text_tertiary)
                    .truncate()
            }))
            .children(
                Switch::ALL
                    .into_iter()
                    .filter(|s| switches.offered(*s))
                    .map(|switch| {
                        let (on, switches, state) =
                            (switches.is_on(switch), switches.clone(), self.state);
                        // The toggle draws its label beside it.
                        div().name(format!("switch:{}", switch.label())).child(
                            Toggle::new(on)
                                .label(switch.label())
                                .on_change(move |on, cx| apply(cx, &switches, state, switch, on))
                                .render(&theme),
                        )
                    }),
            )
            .child({
                let (state, timeline) = (self.state, self.modes.timeline());
                Button::new(if frozen { "Resume" } else { "Freeze" })
                    .ghost()
                    .on_click(move |_, cx| {
                        let frozen = state.update(cx, |state, cx| {
                            state.frozen = !state.frozen;
                            cx.notify();
                            state.frozen
                        });
                        timeline.pause(frozen);
                    })
                    .render(&theme)
                    .name("debug-freeze")
            })
            .child({
                let (live, modes, state) = (self.live, self.modes.clone(), self.state);
                let (input, saving) = (self.input.clone(), self.saving.clone());
                Button::new("Save")
                    .ghost()
                    .disabled(saving.0.get().is_some())
                    .on_click(move |_, cx| {
                        ask_all(cx, live, &modes, state, &input.borrow());
                        saving.0.set(Some(0.0));
                        state.update(cx, |state, cx| {
                            state.saved = Some("Saving...".to_owned());
                            cx.notify();
                        });
                    })
                    .render(&theme)
                    .name("debug-save")
            })
    }
}

/// The tabs over the visible tab's rows.
struct SidePanel {
    tabs: View<Tabs>,
    scroll: View<ScrollView>,
}

impl Render for SidePanel {
    fn render(&mut self, _cx: &mut ViewContext<'_, Self>) -> Element {
        div()
            .w_full()
            .h_full()
            .flex_col()
            .gap(8.0)
            .py(12.0)
            .child(div().px(12.0).child(Element::view(&self.tabs)))
            .child(div().grow().child(Element::view(&self.scroll)))
    }
}

/// The visible tab's rows.
struct Rows {
    state: Model<DebugState>,
}

impl Render for Rows {
    fn render(&mut self, cx: &mut ViewContext<'_, Self>) -> Element {
        let colors = *cx.theme().colors();
        let model = self.state;
        let state = self.state.read(cx);
        let mut list = div()
            .name("debug-report")
            .role(Role::List)
            .flex_col()
            .gap(1.0)
            .px(12.0);
        for row in state.shown.rows() {
            list = list.child(row_element(row, state.selected, model, &colors));
        }
        if state.shown.cut() > 0 {
            list = list.child(
                text(format!("{} more rows not shown", state.shown.cut()))
                    .font_size(12.0)
                    .text_color(colors.text_tertiary),
            );
        }
        list
    }
}

fn row_element(
    row: &Row,
    selected: Option<Subject>,
    state: Model<DebugState>,
    colors: &livspeil_ui_theme::ColorRoles,
) -> Element {
    let label = text(row.label.clone())
        .font_size(12.0)
        .text_color(if row.depth == 0 || row.subject.is_some() {
            colors.text_secondary
        } else {
            colors.text_tertiary
        })
        .truncate();
    let mut el = div()
        .role(Role::ListItem)
        .flex_row()
        .gap(12.0)
        .px(4.0)
        .py(1.0)
        .rounded(4.0)
        .child(div().w(f32::from(row.depth) * INDENT))
        .child(label.grow())
        .child(
            text(row.value.clone())
                .font_size(12.0)
                .text_color(colors.text_secondary)
                .truncate(),
        );
    if let Some(subject) = row.subject {
        el = if selected == Some(subject) {
            el.name("debug-row-selected").bg(colors.row_highlight)
        } else {
            el.name(format!("about:{subject:?}"))
        };
        el = el.on_click(move |_, cx| {
            state.update(cx, |state, cx| {
                state.select(subject);
                cx.notify();
            });
        });
    }
    el
}

#[cfg(test)]
mod tests {
    use super::*;
    use livspeil_inspect::{Inspect, Inspector};

    struct Windows(&'static [u64]);
    impl Inspect for Windows {
        fn inspect(&self, out: &mut Inspector<'_>) {
            for w in self.0 {
                out.row_about("window", w, Subject::Window(*w));
            }
        }
    }

    #[test]
    fn a_selection_lives_in_its_tab_while_its_subject_does() {
        let mut state = DebugState::default();
        assert!(state.answer(0, Inspection::of(&Windows(&[1, 2]))));
        assert!(
            !state.answer(0, Inspection::of(&Windows(&[1, 2]))),
            "same answer: no redraw"
        );
        state.select(Subject::Window(2));
        assert!(!state.answer(0, Inspection::of(&Windows(&[1, 2]))));
        assert_eq!(state.selected, Some(Subject::Window(2)));
        assert!(
            state.answer(0, Inspection::of(&Windows(&[1]))),
            "window 2 closed"
        );
        assert_eq!(state.selected, None);
        state.select(Subject::Window(1));
        assert!(
            state.answer(1, Inspection::of(&Windows(&[1]))),
            "another tab"
        );
        assert_eq!(state.selected, None, "a selection belongs to its tab");
        state.select(Subject::Window(1));
        state.select(Subject::Window(1));
        assert_eq!(state.selected, None, "selecting it again drops it");
    }
}
