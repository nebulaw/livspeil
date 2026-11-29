// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The bar at the top: the room's name, undo and the file buttons.

use livspeil_ui_core::{Element, Model, Render, ViewContext, div, text};
use livspeil_ui_layout::style::LengthPercentageAuto;
use livspeil_ui_widgets::{Button, Picker};

use super::files::{Files, Then};
use super::{redo, undo};
use crate::canvas::Editor;

const HEIGHT: f32 = 44.0;

pub(super) struct Toolbar {
    editor: Model<Editor>,
    rooms: Picker,
    files: Files,
}

impl Toolbar {
    pub(super) fn new(editor: Model<Editor>, rooms: Picker, files: Files) -> Self {
        Toolbar {
            editor,
            rooms,
            files,
        }
    }
}

impl Render for Toolbar {
    fn render(&mut self, cx: &mut ViewContext<'_, Self>) -> Element {
        let theme = cx.theme().clone();
        let (editor, rooms, files) = (self.editor, self.rooms, self.files);
        let session = editor.read(cx).session();
        let has_file = session.path().is_some();
        let (dirty, can_undo, can_redo) = (session.dirty(), session.can_undo(), session.can_redo());
        let name = if dirty {
            format!("{} — unsaved", session.name())
        } else {
            session.name().to_owned()
        };
        let button = |label: &str| Button::new(label.to_owned());
        div()
            .name("toolbar")
            .w_full()
            .h(HEIGHT)
            .flex_row()
            .items_center()
            .gap(8.0)
            .px(12.0)
            .bg(theme.colors().surface[1])
            // The first to give up room in a narrow window.
            .child(
                div()
                    .key("name")
                    .clip()
                    .style(|s| {
                        s.flex_shrink = 1.0;
                        s.min_size.width = LengthPercentageAuto::length(0.0);
                    })
                    .child(
                        text(name)
                            .key("room")
                            .h(16.0)
                            .font_size(13.0)
                            .text_color(theme.colors().text_secondary),
                    ),
            )
            .child(div().key("space").grow())
            .child(
                button("Undo")
                    .disabled(!can_undo)
                    .on_click(move |_, cx| undo(editor, cx))
                    .render(&theme)
                    .key("undo"),
            )
            .child(
                button("Redo")
                    .disabled(!can_redo)
                    .on_click(move |_, cx| redo(editor, cx))
                    .render(&theme)
                    .key("redo"),
            )
            .child(
                button("New")
                    .on_click(move |_, cx| files.new_room(cx))
                    .render(&theme)
                    .key("new"),
            )
            .child(
                button("Open")
                    .on_click(move |_, cx| rooms.open(cx))
                    .render(&theme)
                    .key("open"),
            )
            .child(
                button("Save")
                    .disabled(!dirty && has_file)
                    .on_click(move |_, cx| files.save(cx, Then::Stay))
                    .render(&theme)
                    .key("save"),
            )
            .child(
                button("Save as")
                    .on_click(move |_, cx| files.save_as(cx))
                    .render(&theme)
                    .key("save-as"),
            )
    }
}
