// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! How windows move (desk spec, section 6). A window whose place changes is
//! laid out at the new place at once; its layer then springs from where it
//! was seen to there, scaled and translated. Nothing is rendered and no
//! layout runs while it moves, and its client is never asked to draw.

use std::collections::HashMap;
use std::f32::consts::TAU;

use livspeil_desk::{Rect, SurfaceId};
use livspeil_ui_core::{App, Layer, spring_step};
use livspeil_ui_layout::{Transform2D, Vec2};
use livspeil_ui_theme::{MotionClass, MotionSpec, PropertyKind};

/// The motion scope `motion.toml` overrides windows with.
pub(crate) const SCOPE: &str = "windows";

/// Close enough to rest: a quarter pixel, moving under two pixels a second.
const REST_POSITION: f32 = 0.25;
const REST_SPEED: f32 = 2.0;

/// A window on its way: its offset from the target (x, y, width, height)
/// and how fast that offset changes.
struct Moving {
    layer: Layer,
    target: Rect,
    offset: [f32; 4],
    velocity: [f32; 4],
}

impl Moving {
    /// The layer transform that shows a window laid out at `target` where
    /// the offset puts it.
    fn transform(&self) -> Transform2D {
        let [dx, dy, dw, dh] = self.offset;
        let t = self.target;
        let sx = if t.width > 0.0 {
            (t.width + dw) / t.width
        } else {
            1.0
        };
        let sy = if t.height > 0.0 {
            (t.height + dh) / t.height
        } else {
            1.0
        };
        Transform2D::scale(sx, sy).then(Transform2D::translate(Vec2::new(dx, dy)))
    }

    fn seen(&self) -> Rect {
        let [dx, dy, dw, dh] = self.offset;
        let t = self.target;
        Rect::new(t.x + dx, t.y + dy, t.width + dw, t.height + dh)
    }
}

/// Where windows were laid out and which are moving.
#[derive(Default)]
pub(crate) struct Motion {
    laid: HashMap<SurfaceId, Rect>,
    seen: HashMap<SurfaceId, Rect>,
    moving: HashMap<SurfaceId, Moving>,
}

/// How windows move now, from the app's motion settings.
pub(crate) fn spec(app: &App) -> MotionSpec {
    app.motion()
        .resolve(Some(SCOPE), MotionClass::Large, PropertyKind::Movement)
}

impl Motion {
    /// Window `id` is laid out at `rect` on `layer`. If it was somewhere
    /// else, it starts moving from there (keeping the speed it had).
    /// Returns whether anything is moving.
    pub(crate) fn lay(&mut self, app: &mut App, id: SurfaceId, rect: Rect, layer: Layer) -> bool {
        let before = self
            .seen
            .remove(&id)
            .or_else(|| self.moving.get(&id).map(Moving::seen))
            .or_else(|| self.laid.get(&id).copied());
        self.laid.insert(id, rect);
        let spring = matches!(spec(app), MotionSpec::Spring(_));
        match before.filter(|b| *b != rect && spring) {
            Some(b) => {
                let velocity = self.moving.get(&id).map_or([0.0; 4], |m| m.velocity);
                let moving = Moving {
                    layer,
                    target: rect,
                    offset: [
                        b.x - rect.x,
                        b.y - rect.y,
                        b.width - rect.width,
                        b.height - rect.height,
                    ],
                    velocity,
                };
                layer.set_transform(app, moving.transform());
                self.moving.insert(id, moving);
            }
            None => {
                if self.moving.remove(&id).is_some() || !spring {
                    layer.set_transform(app, Transform2D::IDENTITY);
                }
            }
        }
        !self.moving.is_empty()
    }

    /// Window `id` was last seen at `rect` (where a drag let it go): its
    /// next layout moves from there.
    pub(crate) fn seen_at(&mut self, id: SurfaceId, rect: Rect) {
        self.moving.remove(&id);
        self.seen.insert(id, rect);
    }

    /// Stop moving window `id`, where it is laid out (a drag takes it).
    pub(crate) fn hold(&mut self, app: &mut App, id: SurfaceId) {
        if let Some(m) = self.moving.remove(&id) {
            m.layer.set_transform(app, Transform2D::IDENTITY);
        }
    }

    /// Forget windows that are gone.
    pub(crate) fn keep(&mut self, alive: impl Fn(SurfaceId) -> bool) {
        self.laid.retain(|&id, _| alive(id));
        self.seen.retain(|&id, _| alive(id));
        self.moving.retain(|&id, _| alive(id));
    }

    /// Advance every moving window by `dt` seconds. Returns whether any is
    /// still moving.
    pub(crate) fn step(&mut self, app: &mut App, dt: f32) -> bool {
        let MotionSpec::Spring(s) = spec(app) else {
            for (_, m) in self.moving.drain() {
                m.layer.set_transform(app, Transform2D::IDENTITY);
            }
            return false;
        };
        let omega = TAU / s.response.max(1e-3);
        let mut done = Vec::new();
        for (&id, m) in &mut self.moving {
            let mut resting = true;
            for k in 0..4 {
                let (x, v) = spring_step(m.offset[k], m.velocity[k], dt, omega, s.damping);
                m.offset[k] = x;
                m.velocity[k] = v;
                resting &= x.abs() < REST_POSITION && v.abs() < REST_SPEED;
            }
            if resting {
                m.layer.set_transform(app, Transform2D::IDENTITY);
                done.push(id);
            } else {
                m.layer.set_transform(app, m.transform());
            }
        }
        for id in done {
            self.moving.remove(&id);
        }
        !self.moving.is_empty()
    }
}
