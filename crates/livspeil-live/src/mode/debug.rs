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
use livspeil_ui_widgets::{Button, DockView, Env, ScrollView, Select, Tabs, Toggle};

use super::canvas::{self, Framing, Look};
use super::input::InputLog;
use super::timeline::TimelinePanel;
use super::{DEBUG_TOP, Modes, Switch, Switches};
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
    state: Model<DebugState>,
    /// The emulated screen's resolution and scale, as chosen (0: the real
    /// screen's).
    emulate: [Model<Option<usize>>; 2],
    tab: Model<usize>,
    tabs: View<Tabs>,
    top: View<TopPanel>,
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
    pub(super) fn new(app: &mut App, env: &Env, live: Model<Live>, modes: Modes) -> Self {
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
            DockView::new(|_| div().name("debug-canvas-room"))
                .panel(DockEdge::Right, SIDE.0, SIDE.1, move |_| {
                    keep_desktop_focus(
                        div()
                            .name("debug-side")
                            .w_full()
                            .h_full()
                            .child(Element::view(&side)),
                    )
                })
                .panel(DockEdge::Bottom, BOTTOM.0, BOTTOM.1, move |_| {
                    keep_desktop_focus(
                        div()
                            .name("debug-bottom")
                            .w_full()
                            .h_full()
                            .child(Element::view(&timeline)),
                    )
                })
                .center_min(CANVAS_MIN.width, CANVAS_MIN.height)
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
        let emulate = [app.new_model(Some(0_usize)), app.new_model(Some(0_usize))];
        let resolutions = std::iter::once("This screen".to_owned()).chain(
            crate::screen::PRESETS
                .iter()
                .map(|(w, h)| format!("{w} x {h}")),
        );
        let scales = std::iter::once("Its scale".to_owned())
            .chain(crate::screen::SCALES.iter().map(|s| format!("{s}x")));
        let screen = [
            app.new_view(
                Select::new(env, emulate[0], resolutions)
                    .label("Emulated resolution")
                    .width(132.0)
                    .name("debug-resolution"),
            ),
            app.new_view(
                Select::new(env, emulate[1], scales)
                    .label("Emulated scale")
                    .width(104.0)
                    .name("debug-scale"),
            ),
        ];
        for model in emulate {
            app.observe(model.id(), move |app| emulate_screen(app, live, emulate));
        }
        let top = app.new_view(TopPanel {
            live,
            modes: modes.clone(),
            state,
            input: input.clone(),
            dock,
            look,
            screen,
        });
        let panels = Panels {
            live,
            state,
            emulate,
            tab,
            tabs,
            top,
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

    /// A pointer event while the panels are up, with the element under it.
    pub(super) fn record_pointer(&self, app: &App, event: &PointerEvent) {
        let under = app.hit_test(event.position).and_then(|id| app.label(id));
        self.input.borrow_mut().pointer(event, under);
    }

    /// The mode closed: a freeze ends with it, and what it saw is
    /// forgotten.
    pub(super) fn closed(&self, app: &mut App, modes: &Modes) {
        self.input.borrow_mut().clear();
        // The view and the emulated screen are the mode's: the next
        // opening fits the real screen again.
        for model in self.emulate {
            model.update(app, |chosen, cx| {
                if *chosen != Some(0) {
                    *chosen = Some(0);
                    cx.notify();
                }
            });
        }
        self.change_view(app, false, |framing, _, _| *framing = Framing::Fit);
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

    /// The header across the top and the dock below it, on a screen of
    /// `viewport`.
    pub(super) fn render(&self, root: Element, viewport: Size) -> Element {
        let header = Rect::new(0.0, 0.0, viewport.width, DEBUG_TOP);
        let below = Rect::new(
            0.0,
            DEBUG_TOP,
            viewport.width,
            (viewport.height - DEBUG_TOP).max(0.0),
        );
        root.child(
            keep_desktop_focus(
                div()
                    .key("debug-top")
                    .name("debug-top")
                    .absolute(header)
                    .clip(),
            )
            .child(Element::view(&self.top)),
        )
        .child(
            div()
                .key("debug-panels")
                .absolute(below)
                .child(Element::view(&self.dock)),
        )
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
        stage(app, self.live)
    }
}

/// The desktop's screen, logical: the stage's size on the canvas.
fn stage(app: &App, live: Model<Live>) -> Size {
    live.read(app).screen(app.viewport(), app.scale_factor()).0
}

/// Using a panel with the pointer leaves keyboard focus with the desktop:
/// nothing in the panels takes keys yet, and focus left on the widget root
/// (above the mode) would cut the desktop's keys off, this mode's own key
/// among them.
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
    dock: View<DockView>,
    look: Model<Look>,
    /// The emulated resolution and scale.
    screen: [View<Select>; 2],
}

/// Lay the desktop out for the resolution and scale chosen (index 0 of
/// each: the real screen's).
fn emulate_screen(app: &mut App, live: Model<Live>, chosen: [Model<Option<usize>>; 2]) {
    let pick = |model: Model<Option<usize>>, app: &App| {
        (*model.read(app)).filter(|&i| i > 0).map(|i| i - 1)
    };
    let emulated = crate::screen::Emulated {
        resolution: pick(chosen[0], app).and_then(|i| crate::screen::PRESETS.get(i).copied()),
        scale: pick(chosen[1], app).and_then(|i| crate::screen::SCALES.get(i).copied()),
    };
    live.update(app, |live, cx| {
        let before = live.emulated();
        live.set_emulated(Some(emulated));
        if live.emulated() != before {
            cx.notify();
        }
    });
}

impl TopPanel {
    /// How far the canvas is zoomed, with Fit and 100%.
    fn zoom(&self, cx: &mut ViewContext<'_, Self>, theme: &livspeil_ui_theme::Theme) -> Element {
        let framing = self.look.read(cx).framing;
        let viewport = cx.viewport();
        let area = canvas::area(cx, self.dock, viewport);
        let percent = (framing.zoom(area, stage(cx, self.live)) * 100.0).round();
        let (look, dock, live) = (self.look, self.dock, self.live);
        div()
            .name("debug-zoom")
            .flex_row()
            .items_center()
            .gap(4.0)
            .child(
                text(format!("{percent}%"))
                    .name("debug-zoom-level")
                    .font_size(12.0)
                    .text_color(theme.colors().text_secondary),
            )
            .child(
                Button::new("Fit")
                    .ghost()
                    .disabled(framing == Framing::Fit)
                    .on_click(move |_, cx| {
                        let stage = stage(cx, live);
                        canvas::change(cx, look, dock, stage, false, |f, _, _| {
                            *f = Framing::Fit;
                        });
                    })
                    .render(theme)
                    .name("debug-fit"),
            )
            .child(
                Button::new("100%")
                    .ghost()
                    .on_click(move |_, cx| {
                        let stage = stage(cx, live);
                        canvas::change(cx, look, dock, stage, false, |f, area, stage| {
                            f.actual_size(area, stage);
                        });
                    })
                    .render(theme)
                    .name("debug-actual"),
            )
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
            .px(20.0)
            .child(
                text("Debug")
                    .font_size(15.0)
                    .font_weight(600.0)
                    .text_color(colors.text_primary)
                    .role(Role::Heading),
            )
            .child(
                text(summary)
                    .font_size(13.0)
                    .text_color(colors.text_secondary)
                    .truncate()
                    .grow(),
            )
            .child(Element::view(&self.screen[0]))
            .child(Element::view(&self.screen[1]))
            .child(self.zoom(cx, &theme))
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
                let input = self.input.clone();
                Button::new("Save")
                    .ghost()
                    .on_click(move |_, cx| save(cx, live, &modes, state, &input.borrow()))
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
