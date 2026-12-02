// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! How windows move (desk spec, section 6). A window whose place or size
//! changes springs there through its layer's frame: at each step it is laid
//! out at the size it has then, so its title bar and buttons keep their
//! size and only the window's own subtree is laid out. A window that opens
//! zooms in and fades in; one that closes zooms out and fades out, scaled
//! evenly. No view renders and no client is asked to draw while they move.

use std::collections::{HashMap, HashSet};
use std::f32::consts::TAU;

use livspeil_desk::{Rect, SurfaceId};
use livspeil_ui_core::{App, Layer, spring_step};
use livspeil_ui_layout::{Transform2D, Vec2};
use livspeil_ui_theme::{MotionClass, MotionSpec, PropertyKind};

/// The motion scope `motion.toml` overrides windows with.
pub(crate) const SCOPE: &str = "windows";

/// How small a window is when it starts to open or ends closing.
const SHRUNK: f32 = 0.92;
/// Close enough to rest: a quarter pixel (or opacity step), moving slowly.
const REST_POSITION: f32 = 0.25;
const REST_SPEED: f32 = 2.0;

/// The components that spring: x, y, width, height and opacity.
const PARTS: usize = 5;

/// A window on its way: its offset from where it is laid out and how fast
/// that offset changes. Opacity is `base + offset[4]`.
struct Moving {
    layer: Layer,
    target: Rect,
    offset: [f32; PARTS],
    velocity: [f32; PARTS],
    base_opacity: f32,
    /// Shown by scaling the window evenly (opening and closing), rather
    /// than by laying it out at each step.
    zoom: bool,
}

impl Moving {
    /// The layer transform that shows a window laid out at `target` where
    /// the offset puts it.
    fn transform(&self) -> Transform2D {
        let [dx, dy, dw, dh, _] = self.offset;
        let t = self.target;
        let ratio = |size: f32, d: f32| if size > 0.0 { (size + d) / size } else { 1.0 };
        Transform2D::scale(ratio(t.width, dw), ratio(t.height, dh))
            .then(Transform2D::translate(Vec2::new(dx, dy)))
    }

    fn opacity(&self) -> f32 {
        (self.base_opacity + self.offset[4]).clamp(0.0, 1.0)
    }

    fn seen(&self) -> Rect {
        let [dx, dy, dw, dh, _] = self.offset;
        let t = self.target;
        Rect::new(t.x + dx, t.y + dy, t.width + dw, t.height + dh)
    }

    fn show(&self, app: &mut App) {
        if self.zoom {
            self.layer.set_transform(app, self.transform());
        } else {
            self.layer.set_frame(app, Some(as_view(self.seen())));
        }
        self.layer.set_opacity(app, self.opacity());
    }

    fn rest(&self, app: &mut App) {
        self.layer.set_transform(app, Transform2D::IDENTITY);
        self.layer.set_frame(app, None);
        self.layer.set_opacity(app, self.base_opacity);
    }
}

fn as_view(r: Rect) -> livspeil_ui_layout::Rect {
    livspeil_ui_layout::Rect::new(r.x, r.y, r.width, r.height)
}

/// `rect` scaled by [`SHRUNK`] about its centre.
pub(crate) fn shrunk(rect: Rect) -> Rect {
    let (w, h) = (rect.width * SHRUNK, rect.height * SHRUNK);
    Rect::new(
        rect.x + (rect.width - w) / 2.0,
        rect.y + (rect.height - h) / 2.0,
        w,
        h,
    )
}

/// Where windows were laid out and which are moving.
#[derive(Default)]
pub(crate) struct Motion {
    laid: HashMap<SurfaceId, Rect>,
    seen: HashMap<SurfaceId, Rect>,
    moving: HashMap<SurfaceId, Moving>,
    /// Windows that closed and are still shown on their way out.
    vanishing: HashSet<SurfaceId>,
}

/// How windows move now, from the app's motion settings.
pub(crate) fn spec(app: &App) -> MotionSpec {
    app.motion()
        .resolve(Some(SCOPE), MotionClass::Large, PropertyKind::Movement)
}

/// The spring's angular frequency and damping, or `None` for no motion.
fn spring(app: &App) -> Option<(f32, f32)> {
    match spec(app) {
        MotionSpec::Spring(s) => Some((TAU / s.response.max(1e-3), s.damping)),
        MotionSpec::Instant => None,
    }
}

/// Advance one spring component by `dt`; returns whether it rests.
pub(crate) fn advance(x: &mut f32, v: &mut f32, dt: f32, (omega, zeta): (f32, f32)) -> bool {
    let (nx, nv) = spring_step(*x, *v, dt, omega, zeta);
    *x = nx;
    *v = nv;
    nx.abs() < REST_POSITION && nv.abs() < REST_SPEED
}

impl Motion {
    /// Window `id` is laid out at `rect` on `layer`. If it was somewhere
    /// else, it starts moving from there (keeping the speed it had); a
    /// window seen for the first time with `opening` grows and fades in.
    /// Returns whether anything is moving.
    pub(crate) fn lay(
        &mut self,
        app: &mut App,
        id: SurfaceId,
        rect: Rect,
        layer: Layer,
        opening: bool,
    ) -> bool {
        // A window that comes back while it fades out stops fading.
        self.vanishing.remove(&id);
        let first = !self.laid.contains_key(&id);
        let before = self
            .seen
            .remove(&id)
            .or_else(|| self.moving.get(&id).map(Moving::seen))
            .or_else(|| self.laid.get(&id).copied());
        self.laid.insert(id, rect);
        let moves = spring(app).is_some();
        let (from, fade, zoom) = match before {
            Some(b) if b != rect => (Some(b), 0.0, false),
            None if first && opening => (Some(shrunk(rect)), -1.0, true),
            _ => (None, 0.0, false),
        };
        match from.filter(|_| moves) {
            Some(b) => {
                let mut velocity = self.moving.get(&id).map_or([0.0; PARTS], |m| m.velocity);
                velocity[4] = 0.0;
                let moving = Moving {
                    layer,
                    target: rect,
                    offset: [
                        b.x - rect.x,
                        b.y - rect.y,
                        b.width - rect.width,
                        b.height - rect.height,
                        fade,
                    ],
                    velocity,
                    base_opacity: 1.0,
                    zoom,
                };
                if let Some(old) = self.moving.get(&id)
                    && old.zoom != zoom
                {
                    old.rest(app);
                }
                moving.show(app);
                self.moving.insert(id, moving);
            }
            None => {
                if let Some(m) = self.moving.remove(&id) {
                    m.rest(app);
                } else if !moves || first {
                    layer.set_transform(app, Transform2D::IDENTITY);
                    layer.set_frame(app, None);
                    layer.set_opacity(app, 1.0);
                }
            }
        }
        !self.moving.is_empty()
    }

    /// Window `id`, last laid out at `rect`, closed or left the workspace:
    /// it is drawn on `layer` laid out at [`shrunk`]`(rect)` and shrinks
    /// there as it fades. Returns `false` when windows do not move, and
    /// then it should not be drawn at all.
    pub(crate) fn vanish(
        &mut self,
        app: &mut App,
        id: SurfaceId,
        rect: Rect,
        layer: Layer,
    ) -> bool {
        self.laid.remove(&id);
        self.seen.remove(&id);
        if spring(app).is_none() {
            self.moving.remove(&id);
            return false;
        }
        let small = shrunk(rect);
        let moving = Moving {
            layer,
            target: small,
            offset: [
                rect.x - small.x,
                rect.y - small.y,
                rect.width - small.width,
                rect.height - small.height,
                1.0,
            ],
            velocity: [0.0; PARTS],
            base_opacity: 0.0,
            zoom: true,
        };
        moving.show(app);
        self.moving.insert(id, moving);
        self.vanishing.insert(id);
        true
    }

    /// Whether window `id` is on its way out.
    pub(crate) fn is_vanishing(&self, id: SurfaceId) -> bool {
        self.vanishing.contains(&id)
    }

    /// Window `id` was last seen at `rect` (where a drag let it go, or a
    /// resize drew it): its next layout moves from there.
    pub(crate) fn seen_at(&mut self, id: SurfaceId, rect: Rect) {
        self.moving.remove(&id);
        self.seen.insert(id, rect);
    }

    /// Stop moving window `id`, where it is laid out (a drag takes it).
    pub(crate) fn hold(&mut self, app: &mut App, id: SurfaceId) {
        if let Some(m) = self.moving.remove(&id) {
            m.rest(app);
        }
    }

    /// Forget windows that are gone and are not on their way out.
    pub(crate) fn keep(&mut self, alive: impl Fn(SurfaceId) -> bool) {
        let vanishing = &self.vanishing;
        self.laid.retain(|&id, _| alive(id));
        self.seen.retain(|&id, _| alive(id));
        self.moving
            .retain(|&id, _| alive(id) || vanishing.contains(&id));
    }

    /// Advance every moving window by `dt` seconds. Returns whether any is
    /// still moving, and whether a window finished leaving (so the view
    /// draws again without it).
    pub(crate) fn step(&mut self, app: &mut App, dt: f32) -> (bool, bool) {
        let Some(spring) = spring(app) else {
            for (_, m) in self.moving.drain() {
                m.rest(app);
            }
            let left = !self.vanishing.is_empty();
            self.vanishing.clear();
            return (false, left);
        };
        let mut done = Vec::new();
        for (&id, m) in &mut self.moving {
            let mut resting = true;
            for k in 0..PARTS {
                resting &= advance(&mut m.offset[k], &mut m.velocity[k], dt, spring);
            }
            if resting {
                m.rest(app);
                done.push(id);
            } else {
                m.show(app);
            }
        }
        let mut left = false;
        for id in done {
            self.moving.remove(&id);
            left |= self.vanishing.remove(&id);
        }
        (!self.moving.is_empty(), left)
    }
}

/// The workspace slide: the stage holding the leaving and the shown
/// windows, offset by `x` and springing to 0.
#[derive(Debug)]
pub(crate) struct Slide {
    /// The workspace sliding out.
    pub(crate) from: livspeil_desk::WorkspaceId,
    /// Where the leaving windows sit on the stage: one width before or
    /// after the shown ones.
    pub(crate) side: f32,
    x: f32,
    v: f32,
}

impl Slide {
    /// A slide out of `from`, whose windows sit at `side` on the stage. The
    /// stage starts at `-side`, where the leaving windows are still in
    /// place.
    pub(crate) fn new(from: livspeil_desk::WorkspaceId, side: f32) -> Self {
        Slide {
            from,
            side,
            x: -side,
            v: 0.0,
        }
    }

    /// The stage's transform now.
    pub(crate) fn transform(&self) -> Transform2D {
        Transform2D::translate(Vec2::new(self.x, 0.0))
    }

    /// Advance by `dt`; returns whether it still moves.
    pub(crate) fn step(&mut self, app: &App, dt: f32) -> bool {
        match spring(app) {
            Some(s) => !advance(&mut self.x, &mut self.v, dt, s),
            None => false,
        }
    }
}
