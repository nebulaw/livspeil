// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! About: the release, the host Livspeil runs as, and where its settings
//! live. Export, import and resetting everything come with A132.

use std::path::Path;

use livspeil_settings::File;
use livspeil_ui_core::{Element, div, text};

use super::look::{body, group, margins};
use super::rows::{RowCx, row_frame};
use crate::HostMode;

/// The release of this build.
const VERSION: &str = env!("CARGO_PKG_VERSION");

/// What About shows.
pub(super) fn about(cx: &RowCx<'_>) -> Vec<Element> {
    let theme = cx.theme;
    let c = theme.colors();
    let title = div()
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
            text(format!("Version {VERSION}"))
                .font_size(theme.metrics().body)
                .text_color(c.text_secondary),
        );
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
    vec![margins(title, 0.0, 22.0), group(rows, theme)]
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
