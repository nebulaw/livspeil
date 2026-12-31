// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! What the scroll view shows: the pane chosen, with its heading, the note
//! of what this host cannot apply or what is not built, and its sections;
//! or the results of a search, grouped by pane; or About.

use livspeil_settings::{Group, Kind, Pane, Row, Section, plan_note};
use livspeil_ui_core::{App, Element, div, text};
use livspeil_ui_theme::Theme;
use livspeil_ui_widgets::glyph_tile;

use super::look::{self, body, centred, glyph, group, heading, margins, note, sizes};
use super::rows::{RowCx, link_row, row_frame, setting_row};
use super::search::{Hits, search};
use super::shared::{COLUMN_NAME, Shared};
use super::{about, locked};

/// The column the scroll view shows.
pub(super) fn column(app: &App, shared: &Shared) -> Element {
    let theme = app.theme();
    let nav = shared.nav.read(app);
    let pane = nav.pane();
    let cx = RowCx {
        app,
        theme,
        shared,
        pane,
    };
    let content = if nav.searching() {
        results(&cx, nav.query())
    } else if pane.group == Group::About {
        about::about(&cx)
    } else {
        shown(&cx)
    };
    let column = div()
        .flex_col()
        .w_full()
        .px(24.0)
        .style(|s| {
            s.padding.top = livspeil_ui_layout::style::LengthPercentage::length(18.0);
            s.padding.bottom = livspeil_ui_layout::style::LengthPercentage::length(40.0);
        })
        .children(content);
    div()
        .name(COLUMN_NAME)
        .flex_col()
        .w_full()
        .child(centred(column, sizes(theme).column_width))
}

/// A pane: its heading, its note, its sections.
fn shown(cx: &RowCx<'_>) -> Vec<Element> {
    let pane = cx.pane;
    let mut parts = vec![head(cx.theme, pane.icon, pane.label, pane.intro)];
    parts.extend(callout(cx.theme, pane, cx.shared.host));
    parts.extend(pane.sections.iter().map(|s| section(cx, s)));
    parts
}

/// A pane's icon on a large tile, its name and one line of what it is for.
pub(super) fn head(theme: &Theme, icon: &str, name: &str, intro: Option<&str>) -> Element {
    let c = theme.colors();
    let mut words = div().key("words").flex_col().gap(3.0).child(
        text(name.to_owned())
            .key("title")
            .heading()
            .font_size(22.0)
            .font_weight(600.0)
            .text_color(c.text_primary),
    );
    if let Some(intro) = intro {
        words = words.child(
            text(intro.to_owned())
                .key("intro")
                .font_size(theme.metrics().body)
                .text_color(c.text_secondary),
        );
    }
    let tile = glyph_tile(
        glyph(icon, 32.0, c.text_primary),
        sizes(theme).head_tile,
        theme,
    );
    margins(div().key("head").name("pane-head"), 0.0, 18.0)
        .flex_row()
        .items_center()
        .gap(14.0)
        .child(tile)
        .child(words)
}

/// Why the pane does not change here, or that it is not built.
fn callout(theme: &Theme, pane: &Pane, host: crate::HostMode) -> Option<Element> {
    let c = theme.colors();
    let (icon, lead, words) = if locked(pane, host) {
        let mut words = pane.host_note.unwrap_or_default().to_owned();
        if let Some(plan) = pane.plan.and_then(plan_note) {
            words = format!("{words} {plan}");
        }
        ("lock-keyhole", Some("Applies on the seat."), words)
    } else {
        let plan = pane.plan.and_then(plan_note)?;
        ("info-circle", None, plan.to_owned())
    };
    let mut line = div().flex_col().grow().gap(2.0);
    if let Some(lead) = lead {
        line = line.child(
            text(lead)
                .font_size(theme.metrics().body)
                .font_weight(600.0)
                .text_color(c.text_primary),
        );
    }
    line = line.child(
        text(words)
            .font_size(theme.metrics().body)
            .text_color(c.text_secondary),
    );
    let callout = div()
        .key("callout")
        .name("pane-note")
        .flex_row()
        .gap(10.0)
        .px(12.0)
        .py(10.0)
        .rounded(theme.tokens.radii.md)
        .bg(c.surface[1])
        .border(1.0, look::hair(theme))
        .semantics(|s| s.label("Note"))
        .child(glyph(icon, 16.0, c.text_primary))
        .child(line);
    Some(margins(callout, 0.0, 18.0))
}

/// A section: its heading, its rows in a group, its footnote. A list is
/// its own group.
fn section(cx: &RowCx<'_>, section: &'static Section) -> Element {
    let theme = cx.theme;
    let mut part = margins(div().flex_col().w_full(), 0.0, 22.0);
    if let Some(title) = section.title {
        part = part.child(heading(title, theme));
    }
    let list = match section.rows {
        [Row::Setting(s)] if matches!(s.kind, Kind::List(_)) => Some(s),
        _ => None,
    };
    part = part.child(match list {
        Some(setting) => setting_row(cx, setting),
        None => {
            let rows = section.rows.iter().map(|row| match row {
                Row::Setting(setting) => setting_row(cx, setting),
                Row::Link { key, label, pane } => link_row(cx, key, label, pane),
            });
            group(rows.collect(), theme)
        }
    });
    if let Some(footnote) = section.footnote {
        let c = theme.colors();
        part = part.child(margins(div().px(2.0), 7.0, 0.0).child(note(
            footnote,
            c.text_tertiary,
            theme,
        )));
    }
    part
}

/// The results of searching `query`, by pane.
fn results(cx: &RowCx<'_>, query: &str) -> Vec<Element> {
    let theme = cx.theme;
    let c = theme.colors();
    let intro = format!("Settings that match \u{201c}{}\u{201d}", query.trim());
    let mut parts = vec![head(theme, "search", "Results", Some(&intro))];
    let hits = search(query);
    if hits.is_empty() {
        parts.push(
            div()
                .name("no-results")
                .flex_col()
                .items_center()
                .gap(4.0)
                .py(60.0)
                .child(body(
                    format!("No settings match \u{201c}{}\u{201d}.", query.trim()),
                    theme,
                ))
                .child(note(
                    "Try another word, such as scale, dark or shortcut.",
                    c.text_tertiary,
                    theme,
                )),
        );
    }
    for hits in &hits {
        parts.push(result_head(theme, hits.pane));
        parts.push(group(result_rows(cx, hits), theme));
    }
    parts
}

/// A pane's name over its results.
fn result_head(theme: &Theme, pane: &Pane) -> Element {
    let c = theme.colors();
    let tile = glyph_tile(
        glyph(pane.icon, 11.0, c.text_primary),
        sizes(theme).result_tile,
        theme,
    );
    margins(div().flex_row().items_center().gap(8.0).px(2.0), 18.0, 6.0)
        .child(tile)
        .child(
            text(pane.label)
                .font_size(look::small(theme))
                .font_weight(600.0)
                .text_color(c.text_tertiary),
        )
}

/// A row per setting found, or one that opens the pane found by its name.
fn result_rows(cx: &RowCx<'_>, hits: &Hits) -> Vec<Element> {
    let theme = cx.theme;
    let c = theme.colors();
    let pane = hits.pane;
    let host = cx.shared.host;
    let found: Vec<Option<&'static livspeil_settings::Setting>> = if hits.settings.is_empty() {
        vec![None]
    } else {
        hits.settings.iter().copied().map(Some).collect()
    };
    found
        .into_iter()
        .map(|setting| {
            let label =
                setting.map_or_else(|| format!("Open {}", pane.label), |s| s.label.to_owned());
            let mut words = div().flex_col().grow().gap(2.0).child(body(label, theme));
            if let Some(description) = setting.and_then(|s| s.description) {
                words = words.child(note(description, c.text_secondary, theme));
            }
            if let Some(setting) = setting.filter(|_| cx.shared.nav.read(cx.app).show_keys()) {
                words = words.child(note(setting.key, c.text_tertiary, theme));
            }
            let mut trailing = div().flex_row().items_center().gap(4.0);
            if locked(pane, host) {
                trailing = trailing
                    .child(glyph("lock-keyhole", 13.0, c.text_tertiary))
                    .child(note("On the seat", c.text_tertiary, theme));
            }
            trailing = trailing.child(glyph("chevron-right", 16.0, c.text_secondary));
            let key = setting.map_or(pane.id, |s| s.key);
            let shared = cx.shared.clone();
            let flash = setting.map(|s| s.key);
            row_frame(&format!("result:{key}"), theme)
                .focusable()
                .focus_visual(|r| r.border_color(c.focus_ring))
                .role(livspeil_ui_core::Role::Button)
                .on_click(move |_, cx| shared.go(cx, pane, flash))
                .child(words)
                .child(trailing)
        })
        .collect()
}
