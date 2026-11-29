// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The bar at the bottom: the transport, the clock and what last went
//! wrong. It stays when a pane is maximized.

use livspeil_ui_core::{Element, Model, Render, ViewContext, div, text};
use livspeil_ui_layout::style::LengthPercentageAuto;
use livspeil_ui_widgets::Button;

use super::{change, set_playing};
use crate::canvas::Editor;
use crate::session::Session;

const HEIGHT: f32 = 40.0;

pub(super) struct Playbar {
    editor: Model<Editor>,
}

impl Playbar {
    pub(super) fn new(editor: Model<Editor>) -> Self {
        Playbar { editor }
    }
}

impl Render for Playbar {
    fn render(&mut self, cx: &mut ViewContext<'_, Self>) -> Element {
        let theme = cx.theme().clone();
        let colors = theme.colors();
        let editor = self.editor;
        let shown = editor.read(cx);
        let message = shown.message().map(str::to_owned);
        let session = shown.session();
        let (playing, frame, time) = (session.playing(), session.frame(), session.time());
        let mut bar = div()
            .name("playbar")
            .w_full()
            .h(HEIGHT)
            .flex_row()
            .items_center()
            .gap(8.0)
            .px(12.0)
            .bg(colors.surface[1])
            .child(
                Button::new("Rewind")
                    .on_click(move |_, cx| change(editor, cx, |e| e.change(Session::rewind)))
                    .render(&theme)
                    .key("rewind"),
            )
            .child(
                Button::new(if playing { "Pause" } else { "Play" })
                    .primary()
                    .on_click(move |_, cx| set_playing(editor, cx, !playing))
                    .render(&theme)
                    .key("play"),
            )
            .child(
                Button::new("Step")
                    .disabled(playing)
                    .on_click(move |_, cx| change(editor, cx, |e| e.change(Session::step)))
                    .render(&theme)
                    .key("step"),
            )
            .child(
                text(format!("frame {frame}   {time:.2} s"))
                    .key("clock")
                    .font_size(13.0)
                    .text_color(colors.text_secondary),
            )
            .child(div().key("space").grow());
        if let Some(message) = message {
            bar = bar.child(
                div()
                    .key("status")
                    .clip()
                    .style(|s| {
                        s.flex_shrink = 1.0;
                        s.min_size.width = LengthPercentageAuto::length(0.0);
                    })
                    .child(
                        text(message)
                            .key("message")
                            .name("message")
                            .h(16.0)
                            .font_size(12.0)
                            .text_color(colors.danger),
                    ),
            );
        }
        bar
    }
}
