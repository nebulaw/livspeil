// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! What of the dock is on its way to its place.

use livspeil_ui_core::Animated;
use livspeil_ui_layout::Rect;
use livspeil_ui_theme::MotionSpec;

/// A rectangle that goes to its place, taken over from where it is seen.
#[derive(Clone, Debug)]
pub(super) struct Moving([Animated<f32>; 4]);

impl Moving {
    pub(super) fn new(at: Rect) -> Self {
        Moving([at.x, at.y, at.width, at.height].map(Animated::new))
    }

    /// Where it is seen.
    pub(super) fn seen(&self) -> Rect {
        let [x, y, width, height] = self.0.each_ref().map(Animated::value);
        Rect::new(x, y, width, height)
    }

    /// Be at `to` now.
    pub(super) fn set(&mut self, to: Rect) {
        *self = Moving::new(to);
    }

    /// Go to `to` as `spec` says.
    pub(super) fn go(&mut self, to: Rect, spec: MotionSpec) {
        for (side, to) in (self.0.iter_mut()).zip([to.x, to.y, to.width, to.height]) {
            if side.target() != to {
                side.animate_to(to, spec);
            }
        }
    }

    /// Go on for `dt` seconds, and whether it is still on its way.
    pub(super) fn step(&mut self, dt: f32) -> bool {
        // All of them, whichever is there first.
        let moves = self.0.each_mut().map(|side| side.step(dt));
        moves.contains(&true)
    }
}
