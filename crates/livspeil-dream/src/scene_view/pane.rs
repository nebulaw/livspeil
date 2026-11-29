// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The scene view pane: the picture, what the pointer does to it, and its
//! header buttons.

use livspeil_node_api::Scene;
use livspeil_ui_core::{
    App, Element, Model, MouseButton, PointerKind, Render, ScrollDelta, ViewContext, div, text,
};
use livspeil_ui_widgets::Button;

use super::{Look, SCENE_SURFACE, View3d, room_camera};
use crate::canvas::Editor;

/// Keymap context of the picture.
pub(crate) const CONTEXT: &str = "SceneView";
/// Fit all objects in the view.
pub(crate) const FRAME_ALL: &str = "scene.frame_all";
/// Wheel lines per pixel of a precise scroll.
const LINES_PER_PIXEL: f64 = 0.02;

/// Whether the drag under way moves instead of turning.
#[derive(Default)]
struct Moving(bool);

/// The room's number and the scene it shows, if it shows one.
fn shown(editor: Model<Editor>, app: &App) -> (u64, Option<Result<Scene, String>>) {
    let editor = editor.read(app);
    let scene = editor.session().scene();
    (editor.room(), scene.map(|s| s.map_err(|e| e.to_string())))
}

/// Move the person's eye, taking over from where the picture is seen.
fn steer(
    editor: Model<Editor>,
    view: Model<View3d>,
    app: &mut App,
    change: impl FnOnce(&mut super::Orbit, &Scene),
) {
    let (room, Some(Ok(scene))) = shown(editor, app) else {
        return;
    };
    view.update(app, |v, cx| {
        let mut orbit = v.orbit(room, &scene);
        change(&mut orbit, &scene);
        v.set_look(room, Look::Free(orbit));
        cx.notify();
    });
}

fn frame_all(editor: Model<Editor>, view: Model<View3d>, app: &mut App) {
    steer(editor, view, app, |orbit, scene| {
        *orbit = orbit.framing(scene);
    });
}

pub(crate) struct SceneView {
    editor: Model<Editor>,
    view: Model<View3d>,
}

impl SceneView {
    pub(crate) fn new(editor: Model<Editor>, view: Model<View3d>) -> Self {
        SceneView { editor, view }
    }
}

/// What stands where the picture would be.
fn notice(theme: &livspeil_ui_theme::Theme, content: String) -> Element {
    div()
        .name("scene-view")
        .w_full()
        .h_full()
        .items_center()
        .justify_center()
        .p(16.0)
        .child(
            text(content)
                .key("notice")
                .name("scene-notice")
                .font_size(13.0)
                .text_color(theme.colors().text_secondary),
        )
}

impl Render for SceneView {
    fn render(&mut self, cx: &mut ViewContext<'_, Self>) -> Element {
        let theme = cx.theme().clone();
        let (editor, view) = (self.editor, self.view);
        if let Some(problem) = view.read(cx).problem() {
            return notice(&theme, problem.to_owned());
        }
        match shown(editor, cx).1 {
            None => {
                return notice(
                    &theme,
                    "Add output.scene from the node list to see the room.".to_owned(),
                );
            }
            Some(Err(why)) => return notice(&theme, why),
            Some(Ok(_)) => {}
        }
        div()
            .name("scene-view")
            .w_full()
            .h_full()
            .surface(SCENE_SURFACE)
            .focusable()
            .key_context(CONTEXT)
            .on_pointer_down(|ev, cx| {
                cx.state::<Moving>().0 =
                    ev.modifiers.shift || matches!(ev.kind, PointerKind::Down(MouseButton::Middle));
            })
            .on_drag(move |ev, cx| {
                let moving = cx.state::<Moving>().0;
                let height = f64::from(cx.bounds().height);
                let (dx, dy) = (f64::from(ev.delta.x), f64::from(ev.delta.y));
                steer(editor, view, cx, |orbit, _| {
                    if moving {
                        orbit.pan(dx, dy, height);
                    } else {
                        orbit.turn(dx, dy);
                    }
                });
            })
            .on_scroll(move |ev, cx| {
                let PointerKind::Scroll(delta) = ev.kind else {
                    return;
                };
                let lines = match delta {
                    ScrollDelta::Lines(l) => f64::from(l.y),
                    ScrollDelta::Pixels(p) => f64::from(p.y) * LINES_PER_PIXEL,
                };
                steer(editor, view, cx, |orbit, _| orbit.zoom(lines));
                cx.stop_propagation();
            })
            .on_action(FRAME_ALL, move |cx| frame_all(editor, view, cx))
    }
}

/// The pane's header buttons: a view, so that only they follow the room.
pub(crate) struct Buttons {
    editor: Model<Editor>,
    view: Model<View3d>,
}

impl Buttons {
    pub(crate) fn new(editor: Model<Editor>, view: Model<View3d>) -> Self {
        Buttons { editor, view }
    }
}

impl Render for Buttons {
    fn render(&mut self, cx: &mut ViewContext<'_, Self>) -> Element {
        let theme = cx.theme().clone();
        let (editor, view) = (self.editor, self.view);
        let (room, scene) = shown(editor, cx);
        let scene = scene.and_then(Result::ok);
        let has_camera = scene.as_ref().is_some_and(|s| room_camera(s).is_some());
        let following = has_camera && view.read(cx).look(room) == Look::Room;
        let frame = Button::new("Frame all")
            .ghost()
            .disabled(scene.is_none())
            .on_click(move |_, cx| frame_all(editor, view, cx));
        let camera = Button::new("Room camera")
            .ghost()
            .disabled(!has_camera || following)
            .on_click(move |_, cx| {
                let room = editor.read(cx).room();
                view.update(cx, |v, vcx| {
                    v.set_look(room, Look::Room);
                    vcx.notify();
                });
            });
        div()
            .flex_row()
            .items_center()
            .gap(8.0)
            // The network has a "Frame all" too.
            .child(frame.render(&theme).key("frame").name("frame-scene"))
            .child(camera.render(&theme).key("room-camera"))
    }
}
