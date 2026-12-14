// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: MPL-2.0

//! Animation: [`Animatable`] values and [`Animated`], which runs a value
//! through the theme crate's evaluator ([`Motion`]). Retargeting keeps the
//! current value and velocity, for springs and curves alike.
//!
//! Everything here is `Copy` and stored inline: stepping, retargeting and
//! velocity hand-off never allocate.

use std::time::Duration;

use livspeil_ui_layout::{Transform2D, Vec2};
use livspeil_ui_theme::{Color, Easing, Motion, MotionSpec, Rest, SpringSpec, Style};

/// A value that can be animated: it maps to a small vector of floats in a
/// space where linear interpolation looks right (OKLab for colors).
pub trait Animatable: Copy + PartialEq + std::fmt::Debug + 'static {
    /// The float vector.
    type Repr: Copy + Default + std::fmt::Debug + PartialEq + AsRef<[f32]> + AsMut<[f32]>;
    /// Settle threshold for displacement, in `Repr` units.
    const EPSILON: f32;
    /// To floats.
    fn to_repr(self) -> Self::Repr;
    /// From floats.
    fn from_repr(r: Self::Repr) -> Self;
}

impl Animatable for f32 {
    type Repr = [f32; 1];
    const EPSILON: f32 = 1e-3;
    fn to_repr(self) -> [f32; 1] {
        [self]
    }
    fn from_repr(r: [f32; 1]) -> Self {
        r[0]
    }
}

impl Animatable for Vec2 {
    type Repr = [f32; 2];
    const EPSILON: f32 = 0.01;
    fn to_repr(self) -> [f32; 2] {
        [self.x, self.y]
    }
    fn from_repr(r: [f32; 2]) -> Self {
        Vec2::new(r[0], r[1])
    }
}

/// Colors animate in OKLab with straight alpha.
impl Animatable for Color {
    type Repr = [f32; 4];
    const EPSILON: f32 = 5e-4;
    fn to_repr(self) -> [f32; 4] {
        [self.l, self.a, self.b, self.alpha]
    }
    fn from_repr(r: [f32; 4]) -> Self {
        Color::oklab(r[0], r[1], r[2], r[3])
    }
}

/// A decomposed 2D transform (translate, scale, rotation) that animates
/// component-wise, so rotations turn instead of shearing.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TransformParts {
    /// Translation.
    pub translate: Vec2,
    /// Scale.
    pub scale: Vec2,
    /// Rotation in radians.
    pub rotation: f32,
}

impl Default for TransformParts {
    fn default() -> Self {
        TransformParts {
            translate: Vec2::ZERO,
            scale: Vec2::new(1.0, 1.0),
            rotation: 0.0,
        }
    }
}

impl TransformParts {
    /// The matrix: scale, then rotate, then translate (about the origin).
    #[must_use]
    pub fn to_transform(&self) -> Transform2D {
        Transform2D::scale(self.scale.x, self.scale.y)
            .then(Transform2D::rotate(self.rotation))
            .then(Transform2D::translate(self.translate))
    }
}

impl Animatable for TransformParts {
    type Repr = [f32; 5];
    const EPSILON: f32 = 1e-3;
    fn to_repr(self) -> [f32; 5] {
        [
            self.translate.x,
            self.translate.y,
            self.scale.x,
            self.scale.y,
            self.rotation,
        ]
    }
    fn from_repr(r: [f32; 5]) -> Self {
        TransformParts {
            translate: Vec2::new(r[0], r[1]),
            scale: Vec2::new(r[2], r[3]),
            rotation: r[4],
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Driver<R> {
    Idle,
    Run { motion: Motion<R>, elapsed: f32 },
}

/// An animated value: current value, velocity, target and motion, inline.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Animated<T: Animatable> {
    value: T,
    velocity: T::Repr,
    target: T,
    driver: Driver<T::Repr>,
}

impl<T: Animatable> Animated<T> {
    /// At rest at `value`.
    pub fn new(value: T) -> Self {
        Animated {
            value,
            velocity: T::Repr::default(),
            target: value,
            driver: Driver::Idle,
        }
    }

    /// Current value.
    pub fn value(&self) -> T {
        self.value
    }

    /// Target value.
    pub fn target(&self) -> T {
        self.target
    }

    /// Current velocity (units per second).
    pub fn velocity(&self) -> T {
        T::from_repr(self.velocity)
    }

    /// Whether a velocity is set (for example handed off by a gesture).
    pub fn has_velocity(&self) -> bool {
        self.velocity.as_ref().iter().any(|v| *v != 0.0)
    }

    /// Whether it is moving.
    pub fn is_animating(&self) -> bool {
        !matches!(self.driver, Driver::Idle)
    }

    /// Jump to `value` and stop.
    pub fn set(&mut self, value: T) {
        *self = Animated::new(value);
    }

    /// Jump to the target and stop.
    pub fn finish(&mut self) {
        let target = self.target;
        self.set(target);
    }

    /// Animate to `target` as `spec` says, from the current value and
    /// velocity, so a retarget is seamless; `Instant` jumps. The same
    /// target in the same style keeps the run it has. A target that is not
    /// finite is ignored. Returns whether it is now animating.
    pub fn animate_to(&mut self, target: T, spec: MotionSpec) -> bool {
        if !target.to_repr().as_ref().iter().all(|v| v.is_finite()) {
            return self.is_animating();
        }
        let style = match spec {
            MotionSpec::Run(style) if !style.is_instant() => style,
            _ => {
                self.set(target);
                return false;
            }
        };
        if let Driver::Run { motion, .. } = self.driver
            && motion.style == style
            && self.target == target
        {
            return true;
        }
        self.target = target;
        self.start(style)
    }

    /// Spring to `target`, preserving velocity.
    pub fn spring_to(&mut self, target: T, spring: SpringSpec) -> bool {
        self.animate_to(target, MotionSpec::Run(Style::Spring(spring)))
    }

    /// Move to `target` along a timed curve. From rest it follows `easing`;
    /// while moving it keeps its speed and eases into the target.
    pub fn tween_to(&mut self, target: T, duration: Duration, easing: Easing) -> bool {
        let style = Style::curve(duration, easing);
        self.animate_to(target, MotionSpec::Run(style))
    }

    /// Hand a velocity to the animation (for example a gesture's release
    /// velocity). A moving value goes on from here with it; a resting one
    /// needs a retarget to move.
    pub fn set_velocity(&mut self, velocity: T) {
        self.velocity = velocity.to_repr();
        if let Driver::Run { motion, .. } = self.driver {
            self.start(motion.style);
        }
    }

    /// Begin a run from the current value and velocity.
    fn start(&mut self, style: Style) -> bool {
        let motion = Motion {
            from: self.value.to_repr(),
            velocity: self.velocity,
            style,
        };
        self.driver = Driver::Run {
            motion,
            elapsed: 0.0,
        };
        // Already there: nothing to run.
        self.advance(0.0)
    }

    /// Advance by `dt` seconds. Returns whether it is still moving. A `dt`
    /// that is negative or not a number does not move time.
    pub fn step(&mut self, dt: f32) -> bool {
        self.advance(dt.max(0.0))
    }

    fn advance(&mut self, dt: f32) -> bool {
        let Driver::Run { motion, elapsed } = self.driver else {
            return false;
        };
        let elapsed = elapsed + dt;
        let sample = motion.sample(self.target.to_repr(), elapsed, Rest::of(T::EPSILON));
        if sample.done {
            self.finish();
            return false;
        }
        if elapsed > 0.0 {
            self.value = T::from_repr(sample.value);
            self.velocity = sample.velocity;
        }
        self.driver = Driver::Run { motion, elapsed };
        true
    }
}

impl<T: Animatable + Default> Default for Animated<T> {
    fn default() -> Self {
        Animated::new(T::default())
    }
}
