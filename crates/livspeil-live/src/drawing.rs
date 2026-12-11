// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! How Live draws the stage's windows (A29 slice 7, the Debug mode's
//! window drawing): in full, the app's picture alone, outlines, or not at
//! all, with or without labels. It is Live's drawing only: clients are
//! never told, their windows keep their places and sizes.
//!
//! One [`Drawing`] model, created with the desktop, is read by every
//! window view; the Debug mode's viewport bar writes it while the mode is
//! open and puts [`Drawing::default`] (everything in full) back when it
//! closes.

use livspeil_desk::{Rect, Surface};
use livspeil_ui_core::{Element, div, text};
use livspeil_ui_theme::Theme;

use crate::frame::{self, Layers, TITLE_BAR};

/// How windows are drawn.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Windows {
    /// Frame and picture, as in Live.
    #[default]
    Full,
    /// The app's picture alone, without Live's frame.
    Content,
    /// Each window and its parts as labelled rectangles, nothing filled.
    Outlines,
    /// Not drawn.
    Hidden,
}

impl Windows {
    pub(crate) const ALL: [Windows; 4] = [
        Windows::Full,
        Windows::Content,
        Windows::Outlines,
        Windows::Hidden,
    ];
}

/// What the stage draws.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Drawing {
    pub(crate) windows: Windows,
    /// A label (name and surface id) on every window drawn.
    pub(crate) labels: bool,
}

/// Where a window's picture is: below the title bar, or all of it when
/// fullscreen (which has no frame).
fn content_rect(surface: &Surface, rect: Rect) -> Rect {
    if surface.is_fullscreen() {
        return rect;
    }
    let bar = TITLE_BAR.min(rect.height);
    Rect::new(rect.x, rect.y + bar, rect.width, rect.height - bar)
}

fn absolute(rect: Rect) -> livspeil_ui_layout::Rect {
    livspeil_ui_layout::Rect::new(rect.x, rect.y, rect.width, rect.height)
}

/// The window drawn as `drawing` says, at `rect`; `full` builds Live's
/// own frame. The element carries the frame's layer, so the window's
/// motion (moves, fades) applies in every drawing.
pub(crate) fn window(
    drawing: Drawing,
    surface: &Surface,
    rect: Rect,
    layers: Layers,
    content: Element,
    theme: &Theme,
    full: impl FnOnce(Element) -> Element,
) -> Element {
    let id = surface.id();
    let root = || {
        div()
            .key(format!("window-{id}"))
            .name(format!("drawn:{}", surface.title()))
            .layer(layers.frame)
    };
    let drawn = match drawing.windows {
        Windows::Full => full(content),
        Windows::Hidden => return root(),
        Windows::Content => root().child(
            div()
                .key("content")
                .name("content-only")
                .absolute(absolute(content_rect(surface, rect)))
                .clip()
                .child(content),
        ),
        Windows::Outlines => root().child(outline(surface, rect, theme)),
    };
    if drawing.labels && drawing.windows != Windows::Outlines {
        div()
            .key(format!("labelled-{id}"))
            .child(drawn)
            .child(label(surface, rect, theme))
    } else {
        drawn
    }
}

/// The window and its parts (the title bar, the picture) as hairline
/// rectangles, labelled.
fn outline(surface: &Surface, rect: Rect, theme: &Theme) -> Element {
    let colors = theme.colors();
    let edge = |r: Rect, key: &'static str| {
        div()
            .key(key)
            .name(key)
            .absolute(absolute(r))
            .border(1.0, colors.text_tertiary)
            .hit_test(false)
    };
    let mut drawn = div()
        .key("outline")
        .name("outline")
        .child(edge(rect, "outline-window"));
    if !surface.is_fullscreen() {
        let bar = Rect::new(rect.x, rect.y, rect.width, TITLE_BAR.min(rect.height));
        drawn = drawn.child(edge(bar, "outline-title-bar"));
    }
    drawn
        .child(edge(content_rect(surface, rect), "outline-content"))
        .child(label(surface, rect, theme))
}

/// The window's name and surface id, in a tag at its top-left corner.
fn label(surface: &Surface, rect: Rect, theme: &Theme) -> Element {
    let colors = theme.colors();
    div()
        .key("label")
        .name("window-label")
        .absolute(livspeil_ui_layout::Rect::new(
            rect.x,
            (rect.y - 18.0).max(0.0),
            rect.width.max(1.0),
            18.0,
        ))
        .hit_test(false)
        .child(
            div()
                .flex_row()
                .px(4.0)
                .rounded(3.0)
                .bg(colors.surface[3])
                .child(
                    text(format!(
                        "{} · {}",
                        frame::window_name(surface),
                        surface.id()
                    ))
                    .font_size(10.0)
                    .text_color(colors.text_secondary)
                    .truncate(),
                ),
        )
}
