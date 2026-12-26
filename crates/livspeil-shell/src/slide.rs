// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! How the bar goes out over the top edge and comes back: from where it is
//! seen, at the speed it has. Under Reduce Motion it fades where it is.

use std::cell::Cell;
use std::rc::Rc;

use livspeil_ui_core::{App, EntityId, Layer};
use livspeil_ui_layout::{Transform2D, Vec2};
use livspeil_ui_theme::{Motion, MotionClass, MotionSpec, PropertyKind, Rest};

/// Closer than this to where it goes is there.
const REST: Rest = Rest::of(0.004);

/// How far out it is, from 0 to 1, and how fast that changes.
#[derive(Clone, Debug, Default)]
pub(crate) struct Slide(Rc<Cell<(f32, f32)>>);

impl Slide {
    /// Move `layer`, `height` high, of the view `owner`, all the way out or
    /// in, and then do `then`.
    pub(crate) fn go(
        &self,
        app: &mut App,
        (owner, layer, height): (EntityId, Layer, f32),
        out: bool,
        then: impl Fn(&mut App) + 'static,
    ) {
        let still = app.motion().reduce_motion(None);
        let kind = if still {
            PropertyKind::Appearance
        } else {
            PropertyKind::Movement
        };
        let place = move |app: &mut App, at: f32| {
            let (up, seen) = if still { (0.0, 1.0 - at) } else { (at, 1.0) };
            layer.set_transform(app, Transform2D::translate(Vec2::new(0.0, -up * height)));
            layer.set_opacity(app, seen);
        };
        let to = if out { 1.0 } else { 0.0 };
        let spec = (app.motion()).resolve_settled(None, MotionClass::Standard, kind);
        let MotionSpec::Run(style) = spec else {
            app.stop_animation(owner, "slide");
            self.0.set((to, 0.0));
            place(app, to);
            then(app);
            return;
        };
        let (from, velocity) = self.0.get();
        let motion = Motion {
            from: [from],
            velocity: [velocity],
            style,
        };
        let (seen, mut time) = (Rc::clone(&self.0), 0.0);
        app.animate(owner, "slide", move |app, dt| {
            time += dt.max(0.0);
            let now = motion.sample([to], time, REST);
            seen.set((now.value[0], now.velocity[0]));
            place(app, now.value[0]);
            if now.done {
                then(app);
            }
            !now.done
        });
    }
}
