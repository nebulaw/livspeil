// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The panes, laid out after Houdini: the scene view large, parameters
//! over the network on its right.

use livspeil_ui_core::{App, Element, View, div};
use livspeil_ui_layout::{Size, SplitNode, SplitTree};
use livspeil_ui_widgets::{Button, Env, NodeCanvas, Pane, PaneView, Picker, ScrollView};

use crate::canvas::Editor;
use crate::scene_view::{Buttons, SceneView};

/// The scene view's share of the width.
const SCENE: f32 = 0.55;
/// The parameters' share of the right column's height.
const PARAMETERS: f32 = 0.45;

/// The scene view's two views.
#[derive(Clone, Copy)]
pub(super) struct Scene {
    pub(super) view: View<SceneView>,
    pub(super) buttons: View<Buttons>,
}

fn network_actions(app: &App, picker: Picker, canvas: View<NodeCanvas<Editor>>) -> Vec<Element> {
    let theme = app.theme();
    vec![
        Button::new("Add")
            .ghost()
            .on_click(move |_, cx| picker.open(cx))
            .render(theme)
            .key("add"),
        Button::new("Frame all")
            .ghost()
            .on_click(move |_, cx| NodeCanvas::fit(canvas, cx))
            .render(theme)
            .key("frame-all"),
    ]
}

pub(super) fn panes(
    env: &Env,
    scene: Scene,
    picker: Picker,
    canvas: View<NodeCanvas<Editor>>,
    inspector: View<ScrollView>,
) -> PaneView {
    let Scene { view, buttons } = scene;
    let scene = Pane::new("scene", "Scene view", move |_| {
        div().w_full().h_full().child(Element::view(&view))
    })
    .actions(move |_| vec![Element::view(&buttons).key("buttons")]);
    let parameters = Pane::new("parameters", "Parameters", move |_| {
        div()
            .name("inspector")
            .w_full()
            .h_full()
            .child(Element::view(&inspector))
    });
    let network = Pane::new("network", "Network", move |_| {
        div().w_full().h_full().child(Element::view(&canvas))
    })
    .actions(move |app| network_actions(app, picker, canvas))
    .focus_target("node-canvas");
    PaneView::new(
        env,
        SplitTree::new(SplitNode::row(
            SCENE,
            SplitNode::leaf(scene, Size::new(240.0, 160.0)),
            SplitNode::column(
                PARAMETERS,
                SplitNode::leaf(parameters, Size::new(300.0, 120.0)),
                SplitNode::leaf(network, Size::new(300.0, 160.0)),
            ),
        )),
    )
}
