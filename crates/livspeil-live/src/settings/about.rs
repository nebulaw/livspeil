// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! About: the release, the host Livspeil runs as, where its settings live,
//! and the person's settings as files: export, import and resetting
//! everything ([`super::archive`]).

use std::path::Path;
use std::sync::LazyLock;

use livspeil_settings::File;
use livspeil_ui_core::{Element, div, text};
use livspeil_ui_widgets::Button;

use super::look::{body, group, heading, margins, note};
use super::rows::{RowCx, row_frame};
use crate::HostMode;

/// The workspace's manifest, which names the release as the release
/// commands read it (D108).
const CARGO_TOML: &str = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../Cargo.toml"));

/// The release of this build with its stage's name ("Eden 0.1.21"), as
/// the release commands name it.
static RELEASE: LazyLock<String> = LazyLock::new(|| {
    livspeil_release::Product::of_workspace(CARGO_TOML).map_or_else(
        |_| format!("Version {}", env!("CARGO_PKG_VERSION")),
        |product| product.to_string(),
    )
});

/// What About shows.
pub(super) fn about(cx: &RowCx<'_>) -> Vec<Element> {
    vec![
        margins(title(cx), 0.0, 22.0),
        margins(facts(cx), 0.0, 22.0),
        yours(cx),
    ]
}

/// Livspeil, and its release.
fn title(cx: &RowCx<'_>) -> Element {
    let theme = cx.theme;
    let c = theme.colors();
    div()
        .key("about")
        .name("about")
        .flex_col()
        .items_center()
        .gap(2.0)
        .py(10.0)
        .child(
            text("Livspeil")
                .heading()
                .font_size(28.0)
                .font_weight(600.0)
                .text_color(c.text_primary),
        )
        .child(
            text(RELEASE.as_str())
                .name("about-release")
                .font_size(theme.metrics().body)
                .text_color(c.text_secondary),
        )
}

/// The host, and where the settings are.
fn facts(cx: &RowCx<'_>) -> Element {
    let theme = cx.theme;
    let c = theme.colors();
    let values = cx.shared.values.read(cx.app);
    let folder = values
        .store()
        .path(File::Rules)
        .and_then(|p| p.parent().and_then(Path::parent).map(Path::to_path_buf))
        .map_or_else(
            || "No settings folder is known".to_owned(),
            |p| home_relative(&p),
        );
    let facts = [
        ("Running as", running_as(cx.shared.host)),
        ("Settings", folder),
    ];
    let rows = facts
        .into_iter()
        .map(|(label, fact)| {
            row_frame(&format!("about-{label}"), theme)
                .child(body(label, theme).grow())
                .child(body(fact, theme).text_color(c.text_secondary))
        })
        .collect();
    group(rows, theme)
}

/// The person's settings as files: export, import, where exports are
/// kept, and resetting everything.
fn yours(cx: &RowCx<'_>) -> Element {
    let theme = cx.theme;
    let archive = &cx.shared.archive;
    let folder = archive.folder();
    let none = folder.is_none();
    let (export, import, reset) = (archive.clone(), archive.clone(), archive.clone());
    let rows = vec![
        action_row(
            cx,
            ("export", "Export"),
            "One file with every settings file in it, as it is.",
            Button::new("Export")
                .disabled(none)
                .on_click(move |_, cx| export.export(cx))
                .render(theme),
        ),
        action_row(
            cx,
            ("import", "Import"),
            "An export or a backup. Every file in it is checked before any is written.",
            Button::new("Import\u{2026}")
                .disabled(none)
                .on_click(move |_, cx| import.open_import(cx))
                .render(theme),
        ),
        kept_in(cx, folder.as_deref()),
        action_row(
            cx,
            ("reset", "Reset everything"),
            "Every setting, window rule and shortcut goes back to Livspeil's default. \
             A backup is made first.",
            Button::new("Reset All Settings\u{2026}")
                .destructive()
                .disabled(none)
                .on_click(move |_, cx| reset.ask_reset(cx))
                .render(theme),
        ),
    ];
    margins(div().flex_col().w_full(), 0.0, 22.0)
        .child(heading("Your settings", theme))
        .child(group(rows, theme))
}

/// A row that does something: its words, and its button.
fn action_row(
    cx: &RowCx<'_>,
    (key, label): (&str, &str),
    description: &str,
    button: Element,
) -> Element {
    let theme = cx.theme;
    let words = div()
        .flex_col()
        .grow()
        .gap(2.0)
        .child(body(label.to_owned(), theme))
        .child(note(
            description.to_owned(),
            theme.colors().text_secondary,
            theme,
        ));
    row_frame(&format!("about-{key}"), theme)
        .child(words)
        .child(button.style(|s| s.flex_shrink = 0.0))
}

/// Where exports are kept, with a button that copies the path.
fn kept_in(cx: &RowCx<'_>, folder: Option<&Path>) -> Element {
    let theme = cx.theme;
    let c = theme.colors();
    let label = body("Exports are kept in", theme).style(|s| s.flex_shrink = 0.0);
    let row = row_frame("about-exports", theme).child(label.grow());
    let Some(folder) = folder else {
        return row.child(body("No folder is known", theme).text_color(c.text_secondary));
    };
    let (env, path) = (cx.shared.env.clone(), folder.display().to_string());
    row.child(
        body(home_relative(folder), theme)
            .name("about-exports-path")
            .text_color(c.text_secondary)
            .truncate()
            .style(|s| {
                s.min_size.width = livspeil_ui_layout::style::LengthPercentageAuto::length(0.0)
            }),
    )
    .child(
        Button::new("Copy")
            .on_click(move |_, _| env.set_clipboard_text(&path))
            .render(theme)
            .key("copy")
            .style(|s| s.flex_shrink = 0.0),
    )
}

/// The host, as a person reads it.
fn running_as(host: HostMode) -> String {
    match host {
        HostMode::Augmented if cfg!(target_os = "macos") => {
            "A demo, in a window on macOS".to_owned()
        }
        HostMode::Augmented => "A demo, in a window".to_owned(),
        HostMode::Nested => "A desktop in a window, with its own apps".to_owned(),
        HostMode::Session => "The session on the seat".to_owned(),
    }
}

/// `path` with the home folder written `~`.
fn home_relative(path: &Path) -> String {
    let home = std::env::var_os("HOME").map(std::path::PathBuf::from);
    match home.and_then(|home| path.strip_prefix(home).ok().map(Path::to_path_buf)) {
        Some(rest) => format!("~/{}", rest.display()),
        None => path.display().to_string(),
    }
}
