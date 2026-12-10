// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The Debug mode's panels (A28). The top panel says what the screen and
//! the desktop are; the side panel has one tab per report (Desktop first,
//! then each source a host added: Pictures, Floor) and shows the visible
//! tab's inspection, scrollable, with rows about a subject selectable.
//!
//! The mode's tick asks only the visible tab, a few times a second, and
//! the panels re-render only when the answer changed. Selection belongs to
//! its tab: it is dropped when the tab changes or when its subject is no
//! longer in the answer (a window closed). Built once at mount, the panels
//! cost nothing while the mode is closed: they are not in the tree and
//! nothing asks.

use std::fmt::Write as _;

use livspeil_inspect::{Inspection, Row, Subject};
use livspeil_ui_core::{
    App, Element, Model, Phase, PointerFilter, Render, Role, View, ViewContext, div, text,
};
use livspeil_ui_layout::Rect;
use livspeil_ui_widgets::{Env, ScrollView, Tabs};

use super::{Modes, Stage};
use crate::Live;

/// Indent per level of an inspection.
const INDENT: f32 = 12.0;
/// The first tab, always there: Desk's inspection.
const DESKTOP: &str = "Desktop";

/// What the side panel shows: the visible tab's latest answer and the
/// selected subject in it.
#[derive(Debug, Default)]
pub(super) struct DebugState {
    /// The tab `shown` answers for.
    tab: usize,
    shown: Inspection,
    selected: Option<Subject>,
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
    state: Model<DebugState>,
    tab: Model<usize>,
    tabs: View<Tabs>,
    top: View<TopPanel>,
    side: View<SidePanel>,
}

impl Panels {
    pub(super) fn new(app: &mut App, env: &Env, live: Model<Live>, modes: Modes) -> Self {
        let state = app.new_model(DebugState::default());
        let tab = app.new_model(0_usize);
        let tabs = app.new_view(Tabs::new(env, tab, [DESKTOP]).label("Debug reports"));
        let rows = app.new_view(Rows { state });
        let scroll = app.new_view(
            ScrollView::new(env, move |_, _| Element::view(&rows))
                .name("debug-rows")
                .label("Report")
                .focusable(false),
        );
        let top = app.new_view(TopPanel { live });
        let side = app.new_view(SidePanel { tabs, scroll });
        let panels = Panels {
            state,
            tab,
            tabs,
            top,
            side,
        };
        // A tab chosen is answered at once, not a refresh period later.
        let chosen = panels.clone();
        app.observe(tab.id(), move |app| chosen.refresh(app, live, &modes));
        panels
    }

    /// Ask the visible tab for its report now, and redraw if it changed.
    pub(super) fn refresh(&self, app: &mut App, live: Model<Live>, modes: &Modes) {
        self.sync_tabs(app, modes);
        let tab = *self.tab.read(app);
        let shown = match tab {
            0 => Inspection::of(live.read(app).desktop()),
            n => modes.inspect(n - 1),
        };
        self.state.update(app, |state, cx| {
            if state.answer(tab, shown) {
                cx.notify();
            }
        });
    }

    /// One tab per source: hosts add sources after the panels are built.
    fn sync_tabs(&self, app: &mut App, modes: &Modes) {
        let titles = modes.titles();
        let have = self.tabs.read(app).items().len();
        if have > titles.len() {
            return;
        }
        let chosen = *self.tab.read(app);
        for title in &titles[have - 1..] {
            Tabs::push(self.tabs, app, *title);
        }
        if have < titles.len() + 1 {
            // Pushing chooses the new tab; keep the reader's.
            self.tab.update(app, |tab, _| *tab = chosen);
        }
    }

    /// The selected subject (read, so a view drawing it redraws when it
    /// changes).
    pub(super) fn selected(&self, app: &App) -> Option<Subject> {
        self.state.read(app).selected
    }

    /// Place the panels in the edges `open` frees.
    pub(super) fn render(&self, mut root: Element, open: &Stage) -> Element {
        if let Some(top) = open.top {
            root = root.child(edge("debug-top", top).child(Element::view(&self.top)));
        }
        if let Some(side) = open.side {
            root = root.child(edge("debug-side", side).child(Element::view(&self.side)));
        }
        root
    }
}

/// One edge's panel. Using it with the pointer leaves keyboard focus with
/// the desktop: nothing in the panels takes keys yet, and focus left on
/// the widget root (above the mode) would cut the desktop's keys off,
/// this mode's own key among them.
fn edge(name: &'static str, rect: Rect) -> Element {
    div().key(name).name(name).absolute(rect).clip().on_pointer(
        PointerFilter::Down,
        Phase::Bubble,
        |_, cx| {
            if let Some(desktop) = cx.find("desktop") {
                cx.focus(desktop);
            }
        },
    )
}

/// What the screen and the desktop are, in one line.
struct TopPanel {
    live: Model<Live>,
}

impl Render for TopPanel {
    fn render(&mut self, cx: &mut ViewContext<'_, Self>) -> Element {
        let viewport = cx.viewport();
        let scale = cx.scale_factor();
        let colors = *cx.theme().colors();
        let desktop = self.live.read(cx).desktop();
        let mut summary = String::new();
        let _ = write!(
            summary,
            "{} x {} at {scale}x   workspace {} of {}   {} windows",
            viewport.width,
            viewport.height,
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
                    .truncate(),
            )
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
