// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The window rules' list: a row per rule (what it matches, how the window
//! opens, its workspace and its layer), a selected row, and under them +
//! to add a rule, - to remove the selected one and Edit… to change it. A
//! double-click or Return on a row changes it too, in the sheet
//! ([`RuleSheet`]).
//!
//! Every change writes the whole list through the store, which changes in
//! the file only the entry that differs and checks the file with
//! `Rules::parse` first.

use std::time::Duration;

use livspeil_settings::{Setting, Value};
use livspeil_ui_core::{App, Element, EventCx, Key, KeyEvent, Model, NamedKey, Phase, div, text};
use livspeil_ui_layout::style::{Dimension, LengthPercentage, LengthPercentageAuto};
use livspeil_ui_theme::Theme;
use livspeil_ui_widgets::{Button, Env, IconButton, IconSize, Role, SemanticAction, Semantics};

use super::look::{group, hair, note, sizes, small};
use super::rows::RowCx;
use super::rule::Rule;
use super::rule_sheet::{RuleSheet, entries};
use super::shared::Shared;

/// How soon a second press on a row is a double-click.
const DOUBLE_CLICK: Duration = Duration::from_millis(400);

/// How much of a row each column takes: the match, how it opens, its
/// workspace, its layer.
const COLUMNS: [f32; 4] = [1.6, 0.9, 0.8, 0.8];

/// Which rule is selected, and the last press on a row.
#[derive(Debug, Default)]
struct Selection {
    rule: Option<usize>,
    /// The row pressed last and when.
    pressed: Option<(usize, Duration)>,
}

/// The list's selection and its sheet, made once.
#[derive(Clone, Copy)]
pub(super) struct RulesUi {
    selection: Model<Selection>,
    pub(super) sheet: RuleSheet,
}

impl RulesUi {
    /// Nothing selected, the sheet closed.
    pub(super) fn make(app: &mut App, env: &Env) -> RulesUi {
        RulesUi {
            selection: app.new_model(Selection::default()),
            sheet: RuleSheet::make(app, env),
        }
    }

    /// Its entities, to own with the app.
    pub(super) fn entities(self) -> impl Iterator<Item = livspeil_ui_core::EntityId> {
        std::iter::once(self.selection.id()).chain(self.sheet.entities())
    }

    /// The selected rule's place.
    pub(super) fn selected(self, app: &App) -> Option<usize> {
        self.selection.read(app).rule
    }

    /// Select the rule at `at`, or none.
    pub(super) fn select(self, app: &mut App, at: Option<usize>) {
        self.selection.update(app, |s, cx| {
            if s.rule != at {
                s.rule = at;
                cx.notify();
            }
        });
    }

    /// Give the selected row the keyboard.
    pub(super) fn focus_selected(self, app: &mut App, env: &Env) {
        let Some(at) = self.selected(app) else {
            return;
        };
        if let Some(row) = app.find(&row_name(at)) {
            env.focus(app, row);
        }
    }

    /// A press on the row at `at` at `time`: it selects it, and a second
    /// one soon after changes it.
    fn pressed(
        self,
        app: &mut App,
        shared: &Shared,
        setting: &'static Setting,
        at: usize,
        time: Duration,
    ) {
        let double = self.selection.update(app, |s, cx| {
            let double = matches!(s.pressed, Some((row, then)) if row == at && time.saturating_sub(then) <= DOUBLE_CLICK);
            s.pressed = (!double).then_some((at, time));
            s.rule = Some(at);
            cx.notify();
            double
        });
        if double {
            self.sheet.open(app, shared, setting, Some(at));
        }
    }

    /// Remove the selected rule.
    fn remove(self, app: &mut App, shared: &Shared, setting: &'static Setting) {
        let Some(at) = self.selected(app) else {
            return;
        };
        let mut list = entries(&shared.values.read(app).get(setting));
        if at >= list.len() {
            return;
        }
        list.remove(at);
        shared.set(app, setting, Value::List(list));
        self.select(app, None);
    }
}

/// The element name of the row of the rule at `at`.
fn row_name(at: usize) -> String {
    format!("rule:{at}")
}

/// The list of `setting`, `rules.toml`'s rules.
pub(super) fn rules_list(cx: &RowCx<'_>, setting: &'static Setting) -> Element {
    let theme = cx.theme;
    let c = theme.colors();
    let values = cx.shared.values.read(cx.app);
    let rules: Vec<Rule> = entries(&values.get(setting))
        .iter()
        .map(Rule::read)
        .collect();
    let selected = cx
        .shared
        .rules
        .selected(cx.app)
        .filter(|at| *at < rules.len());
    let mut rows = vec![head(theme)];
    if rules.is_empty() {
        rows.push(line(theme).child(note(
            "No rules. Every window opens as the settings above say.",
            c.text_tertiary,
            theme,
        )));
    }
    for (at, rule) in rules.iter().enumerate() {
        rows.push(rule_row(cx, setting, at, rule, selected == Some(at)));
    }
    let list = group(rows, theme)
        .key(format!("list:{}", setting.key))
        .name("rules-list");
    let mut list = Semantics::new(Role::ListBox)
        .label("Window rules")
        .apply(list);
    if let Some(refused) = values.note(setting) {
        list = list.child(
            line(theme)
                .child(note(refused.to_owned(), c.danger, theme))
                .key("refused"),
        );
    }
    list.child(div().h(1.0).w_full().bg(hair(theme)))
        .child(bar(cx, setting, selected.is_some()))
}

/// A row's box: the list's padding, its columns.
fn line(theme: &Theme) -> Element {
    div()
        .flex_row()
        .items_center()
        .gap(10.0)
        .w_full()
        .py(7.0)
        .style(|s| {
            s.padding.left = LengthPercentage::length(sizes(theme).row_inset);
            s.padding.right = LengthPercentage::length(12.0);
        })
}

/// `content` in the column `index`.
fn cell(index: usize, content: Element) -> Element {
    let share = COLUMNS.get(index).copied().unwrap_or(1.0);
    div()
        .flex_col()
        .style(move |s| {
            s.flex_grow = share;
            s.flex_basis = Dimension::length(0.0);
            s.min_size.width = LengthPercentageAuto::length(0.0);
        })
        .child(content)
}

/// The columns' names.
fn head(theme: &Theme) -> Element {
    let c = theme.colors();
    let names = ["Windows that match", "Open", "Workspace", "Layer"];
    let mut row = line(theme).key("head").h(28.0);
    for (index, name) in names.into_iter().enumerate() {
        row = row.child(cell(index, note(name, c.text_tertiary, theme)));
    }
    row
}

/// The row of `rule`, at `at`.
fn rule_row(
    cx: &RowCx<'_>,
    setting: &'static Setting,
    at: usize,
    rule: &Rule,
    selected: bool,
) -> Element {
    let theme = cx.theme;
    let c = theme.colors();
    let matches = div()
        .flex_col()
        .child(note(rule.matches_words(), c.text_tertiary, theme).font_size(small(theme) - 1.0))
        .child(
            text(rule.pattern.clone())
                .font_size(theme.metrics().body - 1.0)
                .font_weight(500.0)
                .text_color(c.text_primary)
                .truncate(),
        );
    let words = |w: String| {
        text(w)
            .font_size(theme.metrics().body)
            .text_color(c.text_primary)
            .truncate()
    };
    let (rules, shared) = (cx.shared.rules, cx.shared.clone());
    let keys = (cx.shared.clone(), setting, at);
    let label = format!("{} {}", rule.matches_words(), rule.pattern);
    let mut row = line(theme)
        .key(format!("rule-{at}"))
        .name(row_name(at))
        .style(|s| {
            s.min_size.height = LengthPercentageAuto::length(34.0);
        })
        .focusable()
        .on_pointer_down(move |ev, cx| rules.pressed(cx, &shared, setting, at, ev.time))
        .on_key(Phase::Bubble, move |ev, cx| row_key(&keys, ev, cx))
        .child(cell(0, matches))
        .child(cell(1, words(rule.opens_words())))
        .child(cell(2, words(rule.workspace_words())))
        .child(cell(3, words(rule.layer_words())));
    row = Semantics::new(Role::ListBoxOption)
        .label(label)
        .selected(selected)
        .interactive(false, &[SemanticAction::Click, SemanticAction::Focus])
        .apply(row);
    if selected {
        row = row.bg(c.row_highlight);
    }
    row
}

/// Return on a row changes its rule.
fn row_key(
    (shared, setting, at): &(Shared, &'static Setting, usize),
    ev: &KeyEvent,
    cx: &mut EventCx<'_>,
) {
    if ev.pressed && ev.key == Key::Named(NamedKey::Enter) {
        shared.rules.select(cx, Some(*at));
        shared.rules.sheet.open(cx, shared, setting, Some(*at));
        cx.stop_propagation();
    }
}

/// + and - at the leading side, Edit… at the trailing side.
fn bar(cx: &RowCx<'_>, setting: &'static Setting, selected: bool) -> Element {
    let theme = cx.theme;
    let (add, remove, edit) = (cx.shared.clone(), cx.shared.clone(), cx.shared.clone());
    div()
        .key("bar")
        .flex_row()
        .items_center()
        .gap(2.0)
        .w_full()
        .px(6.0)
        .py(4.0)
        .child(
            IconButton::new("basic/bx-plus", "Add a rule")
                .size(IconSize::S14)
                .quiet()
                .on_click(move |_, cx| add.rules.sheet.open(cx, &add, setting, None))
                .render(theme)
                .key("add"),
        )
        .child(
            IconButton::new("basic/bx-minus", "Remove the rule")
                .size(IconSize::S14)
                .quiet()
                .disabled(!selected)
                .on_click(move |_, cx| remove.rules.remove(cx, &remove, setting))
                .render(theme)
                .key("remove"),
        )
        .child(div().grow())
        .child(
            Button::new("Edit\u{2026}")
                .disabled(!selected)
                .on_click(move |_, cx| {
                    let at = edit.rules.selected(cx);
                    edit.rules.sheet.open(cx, &edit, setting, at);
                })
                .render(theme)
                .key("edit"),
        )
}
