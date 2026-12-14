// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: MPL-2.0

//! The one motion evaluator. A [`Motion`] is where a value started, how
//! fast it was going and the [`Style`] it moves with; [`Motion::sample`]
//! gives value and velocity at any time. It is a pure function: time is
//! passed in, nothing here reads a clock or keeps state.
//!
//! - A curve from rest is `from + (to - from) * E(t / D)`.
//! - A curve that continues a motion is the cubic Hermite from
//!   `(from, velocity)` to `(to, 0)`. Moving fast toward the target, its
//!   duration shrinks until `duration * velocity <= 3 * distance`, so it
//!   does not overshoot; it never shrinks below `D / 4`. Moving away, it
//!   goes on briefly and turns.
//! - A spring is the analytic step, capped at [`MAX_MOTION_SECONDS`].
//!
//! Each component of a value moves by itself. Every input is untrusted: a
//! number that is not finite ends the motion at its target.

use super::style::{Easing, SpringSpec, Style};

/// The longest any motion runs, in seconds: a curve's duration is clamped
/// to it and a spring still moving then is at its target.
pub const MAX_MOTION_SECONDS: f32 = 60.0;

/// When a component counts as arrived: within `distance` of the target and
/// slower than `speed` (units per second).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rest {
    /// Position threshold.
    pub distance: f32,
    /// Speed threshold.
    pub speed: f32,
}

impl Rest {
    /// The thresholds for values where `epsilon` is an invisible difference.
    #[must_use]
    pub const fn of(epsilon: f32) -> Self {
        Rest {
            distance: epsilon,
            speed: epsilon * 20.0,
        }
    }
}

/// A value's motion toward a target (which is not stored: it is the model's
/// value, passed to [`Self::sample`]). `R` is the value's float array.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Motion<R> {
    /// The value at time 0.
    pub from: R,
    /// The velocity at time 0, per second.
    pub velocity: R,
    /// How it moves.
    pub style: Style,
}

/// A [`Motion`] at one time.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sample<R> {
    /// The value; exactly the target once `done`.
    pub value: R,
    /// The velocity, per second; zero once `done`.
    pub velocity: R,
    /// Whether it has arrived.
    pub done: bool,
}

impl<R: Copy + AsRef<[f32]> + AsMut<[f32]>> Motion<R> {
    /// The value and velocity `t` seconds after the start, on the way to
    /// `target`. At or before time 0 (and for a `t` that is not a number) it is
    /// still where it started, at its starting speed.
    #[must_use]
    pub fn sample(&self, target: R, t: f32, rest: Rest) -> Sample<R> {
        let to = target;
        let t = t.max(0.0);
        // A velocity that is not a number counts as none.
        let speed = |v: f32| if v.is_finite() { v } else { 0.0 };
        let mut out = Sample {
            value: to,
            velocity: to,
            done: true,
        };
        out.velocity.as_mut().fill(0.0);
        if self.style.is_instant() {
            return out;
        }
        // A motion continues when any component is moving: all of them then
        // take the continuing path, so a vector stays in step.
        let mut continuing = false;
        let mut at_rest = true;
        for ((&from, &v), &to) in self
            .from
            .as_ref()
            .iter()
            .zip(self.velocity.as_ref())
            .zip(to.as_ref())
        {
            let v = speed(v);
            continuing |= v.abs() >= rest.speed;
            at_rest &= (to - from).abs() < rest.distance && v.abs() < rest.speed;
        }
        if at_rest {
            return out;
        }
        for (((&from, &v), &to), (x, dx)) in self
            .from
            .as_ref()
            .iter()
            .zip(self.velocity.as_ref())
            .zip(to.as_ref())
            .zip(
                out.value
                    .as_mut()
                    .iter_mut()
                    .zip(out.velocity.as_mut().iter_mut()),
            )
        {
            let (nx, nv, done) = self.component(from, speed(v), to, t, rest, continuing);
            (*x, *dx) = (nx, nv);
            out.done &= done;
        }
        // Arrived means exactly there and still.
        if out.done {
            out.value = target;
            out.velocity.as_mut().fill(0.0);
        }
        out
    }

    /// One component at `t`: `(value, velocity, done)`.
    fn component(
        &self,
        from: f32,
        v: f32,
        to: f32,
        t: f32,
        rest: Rest,
        continuing: bool,
    ) -> (f32, f32, bool) {
        if !from.is_finite() || !to.is_finite() {
            return (to, 0.0, true);
        }
        if t <= 0.0 {
            return (from, v, false);
        }
        let (x, v, done) = match self.style {
            Style::Spring(s) => spring(s, from, v, to, t, rest),
            Style::Curve { duration, easing } => {
                let d = duration.min(MAX_MOTION_SECONDS);
                if continuing {
                    hermite(d, from, v, to, t, rest)
                } else {
                    eased(d, easing, from, to, t, rest)
                }
            }
        };
        // Overflow on the way counts as arrived.
        if x.is_finite() && v.is_finite() {
            (x, v, done)
        } else {
            (to, 0.0, true)
        }
    }
}

/// One component on a spring: `(value, velocity, done)`.
fn spring(s: SpringSpec, from: f32, v: f32, to: f32, t: f32, rest: Rest) -> (f32, f32, bool) {
    if t >= MAX_MOTION_SECONDS {
        return (to, 0.0, true);
    }
    let (omega, zeta) = s.coefficients();
    let (x, v) = spring_step(from - to, v, t, omega, zeta);
    let done = x.abs() < rest.distance && v.abs() < rest.speed;
    (to + x, v, done)
}

/// One component of a curve starting from rest.
fn eased(d: f32, e: Easing, from: f32, to: f32, t: f32, rest: Rest) -> (f32, f32, bool) {
    let delta = to - from;
    if t >= d || delta.abs() < rest.distance {
        return (to, 0.0, true);
    }
    let s = t / d;
    (from + delta * e.apply(s), delta * e.slope(s) / d, false)
}

/// One component of a curve continuing a motion.
fn hermite(d: f32, from: f32, v: f32, to: f32, t: f32, rest: Rest) -> (f32, f32, bool) {
    let delta = to - from;
    if delta.abs() < rest.distance && v.abs() < rest.speed {
        return (to, 0.0, true);
    }
    let d = if v * delta > 0.0 {
        (3.0 * delta / v).min(d).max(d * 0.25)
    } else {
        d
    };
    if t >= d {
        return (to, 0.0, true);
    }
    let s = t / d;
    let m = v * d;
    let value = from + m * s * (1.0 - s) * (1.0 - s) + delta * s * s * (3.0 - 2.0 * s);
    let velocity = (m * (1.0 - s) * (1.0 - 3.0 * s) + delta * 6.0 * s * (1.0 - s)) / d;
    (value, velocity, false)
}

/// Advance one spring component analytically by `dt` seconds.
///
/// `x` is the displacement from the target, `v` the velocity; `omega` is
/// the undamped angular frequency (`2π / response`) and `zeta` the damping
/// ratio. The closed form is exact for any `dt`, so results do not depend
/// on frame rate.
#[must_use]
pub fn spring_step(x: f32, v: f32, dt: f32, omega: f32, zeta: f32) -> (f32, f32) {
    if dt <= 0.0 {
        return (x, v);
    }
    if (zeta - 1.0).abs() < 1e-4 {
        let e = (-omega * dt).exp();
        let c = v + omega * x;
        ((x + c * dt) * e, (v - omega * c * dt) * e)
    } else if zeta < 1.0 {
        let wd = omega * (1.0 - zeta * zeta).sqrt();
        let a = zeta * omega;
        let e = (-a * dt).exp();
        let (s, c) = (wd * dt).sin_cos();
        let x1 = e * (x * c + (v + a * x) / wd * s);
        let v1 = e * (v * c - (a * v + omega * omega * x) / wd * s);
        (x1, v1)
    } else {
        let root = (zeta * zeta - 1.0).sqrt();
        let r1 = -omega * (zeta - root);
        let r2 = -omega * (zeta + root);
        let c1 = (v - r2 * x) / (r1 - r2);
        let c2 = x - c1;
        let (e1, e2) = ((r1 * dt).exp(), (r2 * dt).exp());
        (c1 * e1 + c2 * e2, c1 * r1 * e1 + c2 * r2 * e2)
    }
}
