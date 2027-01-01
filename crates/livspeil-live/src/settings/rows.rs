// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! One row of a pane: its label and what it does at the leading side, its
//! control at the trailing side, a reset button when it is not the default,
//! and under its words why it does not apply here, what its file refused,
//! or, while Option is held, its key, default and plan id.

use livspeil_settings::{ChoiceStyle, Kind, Pane, Setting, Value, pane, plan_note};
use livspeil_ui_core::{App, Element, KeyLabels, div, text};
use livspeil_ui_theme::Theme;
use livspeil_ui_widgets::{
    Button, ButtonVariant, DISABLED_OPACITY, IconButton, IconSize, SegmentedControl, Toggle,
};

use super::look::{body, note, sizes};
use super::shared::{Shared, row_name};
use super::{accent, fonts, format, lists, scheme};
use crate::HostMode;

/// What a row is drawn with.
pub(super) struct RowCx<'a> {
    pub(super) app: &'a App,
    pub(super) theme: &'a Theme,
    pub(super) shared: &'a Shared,
    /// The pane it is in.
    pub(super) pane: &'static Pane,
}

/// The row of `setting`: a list fills its row with its items.
pub(super) fn setting_row(cx: &RowCx<'_>, setting: &'static Setting) -> Element {
    if matches!(setting.kind, Kind::List(_)) {
        return lists::list(cx, setting);
    }
    let host = cx.shared.host;
    let applies = setting.applies_in(host);
    let values = cx.shared.values.read(cx.app);
    let nav = cx.shared.nav.read(cx.app);
    let c = cx.theme.colors();
    let mut words = div().key("words").flex_col().grow().gap(2.0).child(
        body(setting.label, cx.theme).text_color(if applies {
            c.text_primary
        } else {
            c.text_secondary
        }),
    );
    if let Some(description) = setting.description {
        words = words.child(note(description, c.text_secondary, cx.theme));
    }
    if let Some(why) = why_not(setting, cx.pane, host) {
        words = words.child(note(why, c.text_secondary, cx.theme));
    }
    if let Some(refused) = values.note(setting) {
        words = words.child(note(refused.to_owned(), c.danger, cx.theme).key("refused"));
    }
    if nav.show_keys() {
        words = words.child(note(keys_line(setting), c.text_tertiary, cx.theme).key("keys"));
    }
    let mut trailing = div().key("trailing").flex_row().items_center().gap(8.0);
    if applies && values.changed(setting) {
        let shared = cx.shared.clone();
        let default = setting
            .default_value()
            .map(|v| format::value(setting, &v))
            .unwrap_or_default();
        trailing = trailing.child(
            IconButton::new("basic/bx-rotate-ccw", format!("Reset to {default}"))
                .size(IconSize::S14)
                .quiet()
                .on_click(move |_, cx| shared.reset(cx, setting))
                .render(cx.theme)
                .key("reset"),
        );
    }
    let control = control(cx, setting, applies);
    trailing = trailing.child(if applies {
        control
    } else {
        control.opacity(DISABLED_OPACITY).hit_test(false)
    });
    let mut row = row_frame(setting.key, cx.theme)
        .child(words)
        .child(trailing);
    if nav.flash() == Some(setting.key) {
        row = row.bg(c.row_highlight);
    }
    row
}

/// A row that leads to `key`, a setting kept in `to`.
pub(super) fn link_row(
    cx: &RowCx<'_>,
    key: &'static str,
    label: &'static str,
    to: &str,
) -> Element {
    let c = cx.theme.colors();
    let Some(target) = pane(to) else {
        return div();
    };
    let state = livspeil_settings::setting(key)
        .and_then(|s| Some(format::value(s, &cx.shared.values.read(cx.app).get(s)?)))
        .unwrap_or_default();
    let shared = cx.shared.clone();
    let words = div()
        .flex_col()
        .grow()
        .gap(2.0)
        .child(body(label, cx.theme))
        .child(note(
            format!("In {}.", target.label),
            c.text_secondary,
            cx.theme,
        ));
    let trailing = div()
        .flex_row()
        .items_center()
        .gap(8.0)
        .child(note(state, c.text_secondary, cx.theme).font_size(cx.theme.metrics().body))
        .child(
            Button::new(format!("Open {}", target.label))
                .on_click(move |_, cx| shared.go(cx, target, Some(key)))
                .render(cx.theme),
        );
    row_frame(&format!("link:{key}"), cx.theme)
        .child(words)
        .child(trailing)
}

/// A row's box.
pub(super) fn row_frame(key: &str, theme: &Theme) -> Element {
    div()
        .key(row_name(key))
        .name(row_name(key))
        .flex_row()
        .items_center()
        .gap(14.0)
        .w_full()
        .style(|s| {
            s.min_size.height = livspeil_ui_layout::style::LengthPercentageAuto::length(
                theme.metrics().row_height + 10.0,
            );
            s.padding.left =
                livspeil_ui_layout::style::LengthPercentage::length(sizes(theme).row_inset);
            s.padding.right = livspeil_ui_layout::style::LengthPercentage::length(12.0);
        })
        .py(8.0)
        .rounded(theme.tokens.radii.md)
}

/// Why `setting` does not change here, when its pane does not say it.
fn why_not(setting: &Setting, pane: &Pane, host: HostMode) -> Option<&'static str> {
    if setting.applies_in(host) || super::locked(pane, host) || pane.plan.is_some() {
        return None;
    }
    match setting.plan {
        Some(plan) => plan_note(plan),
        None => Some("Applies only when Livspeil runs on the seat."),
    }
}

/// What Option shows of `setting`: its key, default and plan id.
fn keys_line(setting: &Setting) -> String {
    let mut line = setting.key.to_owned();
    if let Some(default) = setting.default_value() {
        line.push_str(&format!(
            "  \u{b7}  default {}",
            format::value(setting, &default)
        ));
    }
    if let Some(plan) = setting.plan {
        line.push_str(&format!("  \u{b7}  {plan}"));
    }
    line
}

/// The control of `setting`.
fn control(cx: &RowCx<'_>, setting: &'static Setting, applies: bool) -> Element {
    let now = cx.shared.values.read(cx.app).get(setting);
    let shared = cx.shared.clone();
    match setting.kind {
        Kind::Switch { default } => {
            let on = match now {
                Some(Value::Bool(on)) => on,
                _ => default,
            };
            Toggle::new(on)
                .disabled(!applies)
                .on_change(move |on, cx| shared.set(cx, setting, Value::Bool(on)))
                .render(cx.theme)
        }
        Kind::Choice {
            options,
            style: ChoiceStyle::Segments,
            ..
        } => {
            let index = now.as_ref().and_then(|v| {
                options
                    .iter()
                    .position(|p| super::values::same(&p.value.value(), v))
            });
            SegmentedControl::new(options.iter().map(|p| p.label), index.unwrap_or(0))
                .label(setting.label)
                .segment_width(68.0)
                .disabled(!applies)
                .on_change(move |i, cx| {
                    if let Some(pick) = options.get(i) {
                        shared.set(cx, setting, pick.value.value());
                    }
                })
                .render(cx.theme)
        }
        Kind::Choice {
            options,
            style: ChoiceStyle::Scheme,
            ..
        } => scheme::thumbnails(cx, setting, options, now.as_ref()),
        Kind::Accent => accent::swatches(cx, setting, now.as_ref(), applies),
        Kind::Family { .. } => fonts::control(cx, setting, now.as_ref()),
        Kind::Info => text(info(setting, cx.shared.host, cx.app.key_labels()))
            .nowrap()
            .font_size(cx.theme.metrics().body)
            .text_color(cx.theme.colors().text_secondary),
        Kind::Action { label } => Button::new(label)
            .variant(ButtonVariant::Secondary)
            .disabled(!applies)
            .render(cx.theme),
        _ => cx.shared.controls.element(setting).unwrap_or_else(div),
    }
    .key("control")
}

/// What a fact says in `host`, keys written with `labels`, the app's, as
/// every keycap is (`App::key_labels`): the platform the host runs on, not
/// the one the program was built for.
fn info(setting: &Setting, host: HostMode, labels: KeyLabels) -> String {
    match (setting.key, labels) {
        ("keys.desktop", _) if host == HostMode::Session => "Super".to_owned(),
        ("keys.desktop", KeyLabels::Mac) => "\u{2325} Option".to_owned(),
        ("keys.desktop", KeyLabels::Words) => "Alt".to_owned(),
        _ => String::new(),
    }
}
