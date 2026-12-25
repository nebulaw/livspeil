// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! How workspaces move until they are on the stage too (board A58, S6), and
//! the fades of a window's marks. Windows move on [`crate::stage`].
//!
//! Workspaces are groups on the stage, one layer each: a switch slides the
//! two groups side by side (a crossfade under Reduce Motion) on the
//! `workspaces` motion scope, and a key that cannot do anything bumps the
//! shown one. Neither overshoots.

use std::f32::consts::TAU;

use livspeil_ui_core::{App, EntityId, Layer};
use livspeil_ui_layout::{Transform2D, Vec2};
use livspeil_ui_theme::{MotionClass, MotionSpec, PropertyKind, SpringSpec, Style, spring_step};

/// The motion scope of the workspace slide.
pub(crate) const WORKSPACES: &str = "workspaces";

/// Close enough to rest: a quarter pixel, moving slowly.
const REST_POSITION: f32 = 0.25;
const REST_SPEED: f32 = 2.0;
/// How far the shown workspace bumps toward a direction a key could not
/// take the focused window.
const BUMP: f32 = 8.0;
/// The bump's spring response, as a part of the workspace spring's: quick.
const BUMPING: f32 = 0.5;
/// Close enough to rest for an opacity.
const REST_OPACITY: f32 = 0.004;
const REST_OPACITY_SPEED: f32 = 0.05;
/// Damping for the legacy adapter below. Command paths remove overshoot;
/// pointer release keeps it until the retained-scene driver owns the curve.
const LEGACY_CURVE_DAMPING: f32 = 0.82;

/// A spring's angular frequency and damping ratio.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Spring {
    omega: f32,
    zeta: f32,
}

impl Spring {
    fn new(spec: SpringSpec, scale: f32) -> Self {
        Spring {
            omega: TAU / (spec.response * scale).max(1e-3),
            zeta: spec.damping.max(0.01),
        }
    }

    /// Advance one component by `dt`; returns whether it rests within
    /// `rest` (position) and `speed`.
    fn advance(self, x: &mut f32, v: &mut f32, dt: f32, rest: f32, speed: f32) -> bool {
        let (nx, nv) = spring_step(*x, *v, dt, self.omega, self.zeta);
        *x = nx;
        *v = nv;
        nx.abs() < rest && nv.abs() < speed
    }
}

/// The springs of a scope now: movement (place and size) and appearance
/// (opacity), each `None` when it changes at once.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Springs {
    movement: Option<SpringSpec>,
    appearance: Option<SpringSpec>,
}

impl Springs {
    /// The `large` springs of `scope`, from the app's motion settings.
    pub(crate) fn of(app: &App, scope: &str) -> Self {
        let get = |kind| legacy_spring(app.motion().resolve(Some(scope), MotionClass::Large, kind));
        Springs {
            movement: get(PropertyKind::Movement),
            appearance: get(PropertyKind::Appearance),
        }
    }

    fn movement(self, scale: f32) -> Option<Spring> {
        self.movement
            .map(|s| Spring::new(s.without_overshoot(), scale))
    }
}

/// Adapt the new bounded curve profiles to the pre-retained-scene Live
/// driver. The driver still stores one spring per legacy view and cannot
/// sample a curve with the compositor's shared clock; mapping a finite curve
/// duration to a bounded legacy spring keeps the existing desktop animated
/// while Stage 1 is introduced. This bridge is deleted with
/// `livspeil-live::motion` in the compositor migration (S6).
fn legacy_spring(spec: MotionSpec) -> Option<SpringSpec> {
    match spec {
        MotionSpec::Run(Style::Spring(s)) if s.response > 0.0 => Some(s),
        MotionSpec::Run(Style::Curve { duration, .. })
            if duration.is_finite() && duration > 0.0 =>
        {
            Some(SpringSpec::new(duration, LEGACY_CURVE_DAMPING))
        }
        _ => None,
    }
}

/// A workspace switch: the group of the workspace shown before and the
/// group of the one shown now.
#[derive(Debug)]
pub(crate) struct Switch {
    /// The group leaving.
    pub(crate) from: Layer,
    /// The group arriving.
    pub(crate) to: Layer,
    /// Where the leaving group sits beside the arriving one: one width
    /// before or after.
    side: f32,
    /// The stage offset (sliding) or the arriving group's opacity minus 1
    /// (crossfading), springing to 0.
    x: f32,
    v: f32,
    spring: Spring,
    crossfade: bool,
}

impl Switch {
    /// A switch from the group `from` to `to`, the leaving one at `side`.
    /// It slides, crossfades under Reduce Motion, or is done at once
    /// (`None`), as the `workspaces` scope says.
    pub(crate) fn new(app: &App, from: Layer, to: Layer, side: f32) -> Option<Self> {
        let springs = Springs::of(app, WORKSPACES);
        let (spring, crossfade, x) = match (springs.movement, springs.appearance) {
            (Some(s), _) => (Spring::new(s.without_overshoot(), 1.0), false, -side),
            (None, Some(s)) => (Spring::new(s.without_overshoot(), 1.0), true, -1.0),
            (None, None) => return None,
        };
        Some(Switch {
            from,
            to,
            side,
            x,
            v: 0.0,
            spring,
            crossfade,
        })
    }

    /// How far right of its place the arriving group is.
    pub(crate) fn offset(&self) -> f32 {
        if self.crossfade { 0.0 } else { self.x }
    }

    /// Set both groups as they are now.
    pub(crate) fn show(&self, app: &mut App) {
        if self.crossfade {
            self.from.set_transform(app, Transform2D::IDENTITY);
            self.to.set_transform(app, Transform2D::IDENTITY);
            self.from.set_opacity(app, (-self.x).clamp(0.0, 1.0));
            self.to.set_opacity(app, (1.0 + self.x).clamp(0.0, 1.0));
        } else {
            let at = |x: f32| Transform2D::translate(Vec2::new(x, 0.0));
            self.from.set_transform(app, at(self.x + self.side));
            self.to.set_transform(app, at(self.x));
            self.from.set_opacity(app, 1.0);
            self.to.set_opacity(app, 1.0);
        }
    }

    /// Both groups at rest: the leaving one hidden, the arriving one shown.
    pub(crate) fn finish(&self, app: &mut App) {
        self.from.set_transform(app, Transform2D::IDENTITY);
        self.from.set_opacity(app, 0.0);
        self.to.set_transform(app, Transform2D::IDENTITY);
        self.to.set_opacity(app, 1.0);
    }

    /// Advance by `dt`; returns whether it still moves.
    pub(crate) fn step(&mut self, dt: f32) -> bool {
        let (rest, speed) = if self.crossfade {
            (REST_OPACITY, REST_OPACITY_SPEED)
        } else {
            (REST_POSITION, REST_SPEED)
        };
        !self
            .spring
            .advance(&mut self.x, &mut self.v, dt, rest, speed)
    }
}

/// The shown workspace's group bumping about [`BUMP`] px toward where a
/// key could not go, and springing back without overshoot.
#[derive(Debug)]
pub(crate) struct Bump {
    /// The group that bumps.
    pub(crate) layer: Layer,
    x: [f32; 2],
    v: [f32; 2],
    spring: Spring,
}

impl Bump {
    /// Push the group on `layer` `toward` (a unit vector), from where a
    /// bump still running (`running`) has it. `None` when the workspaces
    /// scope moves nothing (Reduce Motion, or motion off).
    pub(crate) fn new(
        app: &App,
        layer: Layer,
        toward: Vec2,
        running: Option<Bump>,
    ) -> Option<Self> {
        let spring = Springs::of(app, WORKSPACES).movement(BUMPING)?;
        // From rest, a critically damped spring pushed at speed v goes
        // v / (omega e) before it turns.
        let push = BUMP * spring.omega * std::f32::consts::E;
        let (x, v) = match running.filter(|b| b.layer == layer) {
            Some(b) => (b.x, b.v),
            None => ([0.0; 2], [0.0; 2]),
        };
        Some(Bump {
            layer,
            x,
            v: [v[0] + toward.x * push, v[1] + toward.y * push],
            spring,
        })
    }

    /// Set the group where the bump has it now.
    pub(crate) fn show(&self, app: &mut App) {
        self.layer
            .set_transform(app, Transform2D::translate(Vec2::new(self.x[0], self.x[1])));
    }

    /// The group back in place.
    pub(crate) fn finish(&self, app: &mut App) {
        self.layer.set_transform(app, Transform2D::IDENTITY);
    }

    /// Advance by `dt`; returns whether it still moves.
    pub(crate) fn step(&mut self, dt: f32) -> bool {
        let mut rest = true;
        for k in 0..2 {
            rest &= self.spring.advance(
                &mut self.x[k],
                &mut self.v[k],
                dt,
                REST_POSITION,
                REST_SPEED,
            );
        }
        !rest
    }
}

/// Fade `layer` (of the view `owner`) to `opacity` on the appearance
/// spring of `class`, without overshoot, from the opacity it has; at once
/// when motion is off. `key` names the task, so a later fade of the same
/// layer replaces this one.
pub(crate) fn fade(
    app: &mut App,
    owner: EntityId,
    key: &'static str,
    layer: Layer,
    opacity: f32,
    class: MotionClass,
) {
    let spring = match legacy_spring(app.motion().resolve(None, class, PropertyKind::Appearance)) {
        Some(s) => Spring::new(s.without_overshoot(), 1.0),
        None => {
            app.stop_animation(owner, key);
            layer.set_opacity(app, opacity);
            return;
        }
    };
    let mut x = layer.opacity(app).unwrap_or(opacity) - opacity;
    let mut v = 0.0;
    if x.abs() < REST_OPACITY {
        app.stop_animation(owner, key);
        layer.set_opacity(app, opacity);
        return;
    }
    app.animate(owner, key, move |app, dt| {
        let rest = spring.advance(&mut x, &mut v, dt, REST_OPACITY, REST_OPACITY_SPEED);
        layer.set_opacity(app, if rest { opacity } else { opacity + x });
        !rest
    });
}
