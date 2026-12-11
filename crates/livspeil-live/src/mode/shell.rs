// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The Shell's mode bar (A33, D95's top slot): a strip across the top of
//! the screen, claimed by a mode that is not Live. It holds the mode
//! switch (Live, Debug, Dream; Dream is shown but not offered yet), then
//! what the claiming mode puts there (the Debug mode: what the screen is,
//! its switches, Freeze and Save). Its height is fixed: the person does
//! not resize it.

use livspeil_ui_core::{Element, Render, View, ViewContext, div};
use livspeil_ui_widgets::SegmentedControl;

use crate::keys;

/// The mode bar's height.
pub const SHELL_BAR: f32 = 44.0;

/// The modes, in the switch's order.
const MODES: [&str; 3] = ["Live", "Debug", "Dream"];

/// Dream mode: shown, not offered yet.
const DREAM: usize = 2;

/// The bar, holding the claiming mode's view `claim`.
pub(super) struct ShellBar<V: Render + 'static> {
    /// The mode that claimed the bar (its index in [`MODES`]).
    pub(super) mode: usize,
    pub(super) claim: View<V>,
}

impl<V: Render + 'static> Render for ShellBar<V> {
    fn render(&mut self, cx: &mut ViewContext<'_, Self>) -> Element {
        let theme = cx.theme().clone();
        let mode = self.mode;
        let switch = SegmentedControl::new(MODES, mode)
            .segment_disabled(DREAM)
            .segment_width(72.0)
            .label("Mode")
            .on_change(move |chosen, cx| {
                // Only leaving for Live exists yet: the claiming mode's own
                // key, which closes it.
                if chosen != mode && chosen == 0 {
                    cx.dispatch_action(keys::DEBUG);
                }
            })
            .render(&theme);
        div()
            .name("shell-bar")
            .w_full()
            .h_full()
            .flex_row()
            .items_center()
            .gap(20.0)
            .px(12.0)
            .child(div().name("shell-modes").child(switch))
            .child(
                div()
                    .name("shell-claim")
                    .h_full()
                    .grow()
                    .child(Element::view(&self.claim)),
            )
    }
}
