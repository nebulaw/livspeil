// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Fades of a window's marks: the drop target and the attention marker. They
//! are parts of a window's own view, not things on the stage.

use livspeil_ui_core::{App, EntityId, Layer};
use livspeil_ui_theme::{Motion, MotionClass, MotionSpec, PropertyKind, Rest};

/// Close enough to rest for an opacity.
const REST: Rest = Rest::of(0.004);

/// Fade `layer` (of the view `owner`) to `opacity` from the opacity it has,
/// in the style of `class` and without overshoot; at once when motion is off.
/// `key` names the task, so a later fade of the same layer replaces this one.
pub(crate) fn fade(
    app: &mut App,
    owner: EntityId,
    key: &'static str,
    layer: Layer,
    opacity: f32,
    class: MotionClass,
) {
    let spec = app
        .motion()
        .resolve_settled(None, class, PropertyKind::Appearance);
    let from = layer.opacity(app).unwrap_or(opacity);
    let MotionSpec::Run(style) = spec else {
        app.stop_animation(owner, key);
        layer.set_opacity(app, opacity);
        return;
    };
    let motion = Motion {
        from: [from],
        velocity: [0.0],
        style,
    };
    let mut time = 0.0;
    app.animate(owner, key, move |app, dt| {
        time += dt.max(0.0);
        let now = motion.sample([opacity], time, REST);
        layer.set_opacity(app, now.value[0]);
        !now.done
    });
}
