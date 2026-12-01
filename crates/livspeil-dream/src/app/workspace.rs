// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The panes: the network large, the parameters on its right.

use livspeil_ui_core::{App, Element, View, div};
use livspeil_ui_layout::{Size, SplitNode, SplitTree};
use livspeil_ui_widgets::{Button, Env, NodeCanvas, Pane, PaneView, Picker, ScrollView};

use crate::canvas::Editor;

/// The network's share of the width.
const NETWORK: f32 = 0.68;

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
    picker: Picker,
    canvas: View<NodeCanvas<Editor>>,
    inspector: View<ScrollView>,
) -> PaneView {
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
            NETWORK,
            SplitNode::leaf(network, Size::new(300.0, 160.0)),
            SplitNode::leaf(parameters, Size::new(260.0, 120.0)),
        )),
    )
}
