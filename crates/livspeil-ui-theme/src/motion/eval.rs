// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: MPL-2.0

//! The one motion evaluator. A [`Motion`] is where a value started, how
//! fast it was going and the [`Style`] it moves with; [`Motion::sample`]
//! gives value and velocity at any time. It is a pure function: time is
//! passed in, nothing here reads a clock or keeps state.
//!
//! - A curve from rest is `from + (to - from) * E(t / D)`.
//! - [`Easing::Settle`] continues a motion in its own shape, with the speed
//!   added: it takes as long to settle from any speed as from rest.
//! - Any other curve that continues a motion is the cubic Hermite from
//!   `(from, velocity)` to `(to, 0)`. Moving fast for the distance left, its
//!   duration shrinks to `3 * distance / speed`, never below `D / 4`: toward
//!   the target that is what keeps it from overshooting. A release moving
//!   away keeps the full duration so a visible frame carries its velocity,
//!   then turns; with no distance left it bumps for `D / 4`. `Settle` shrinks
//!   by the same rule, from a much higher speed.
//! - A spring is the analytic step, capped at [`MAX_MOTION_SECONDS`].
//!
//! A value's components share one duration, set by the dominant motion (the
//! most travel), so a retarget along a line stays on it. The others follow
//! that clock: one at rest cannot pass its target; one that is fast for its
//! distance may pass and come back, by at most `4/27 * speed * duration`.
//! A spring moves each component by itself. Every input is untrusted: a
//! number that is not finite ends the motion at its target.

use super::style::{Easing, LEAST, SETTLE, Style, settling_speed};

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
    /// `target`. At or before time 0 (and for a `t` that is not a number) it
    /// is still where it started, at its starting speed.
    #[must_use]
    pub fn sample(&self, target: R, t: f32, rest: Rest) -> Sample<R> {
        let t = t.max(0.0);
        let mut out = Sample {
            value: target,
            velocity: target,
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
        for (from, v, to) in self.components(&target) {
            continuing |= v.abs() >= rest.speed;
            at_rest &= (to - from).abs() < rest.distance && v.abs() < rest.speed;
        }
        if at_rest {
            return out;
        }
        let clock = self.clock(&target, t, continuing);
        for ((from, v, to), (x, dx)) in self.components(&target).zip(
            out.value
                .as_mut()
                .iter_mut()
                .zip(out.velocity.as_mut().iter_mut()),
        ) {
            let (nx, nv, done) = component(clock, from, v, to, rest);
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

    /// `(from, velocity, target)` of each component; a velocity that is not
    /// a number counts as none.
    fn components<'a>(&'a self, target: &'a R) -> impl Iterator<Item = (f32, f32, f32)> + 'a {
        self.from
            .as_ref()
            .iter()
            .zip(self.velocity.as_ref())
            .zip(target.as_ref())
            .map(|((&from, &v), &to)| (from, if v.is_finite() { v } else { 0.0 }, to))
    }

    /// What all components share at `t`: one duration, one easing value.
    fn clock(&self, target: &R, t: f32, continuing: bool) -> Clock {
        if t <= 0.0 {
            return Clock::Start;
        }
        match self.style {
            Style::Spring(s) if t < MAX_MOTION_SECONDS => {
                let (omega, zeta) = s.coefficients();
                Clock::Spring { t, omega, zeta }
            }
            Style::Spring(_) => Clock::Over,
            Style::Curve { duration, easing } => {
                let full = duration.min(MAX_MOTION_SECONDS);
                let settles = easing == Easing::Settle;
                let d = if continuing {
                    // The most time each can take without passing the target.
                    let pace = if settles { SETTLE } else { 3.0 };
                    self.continuing_duration(target, full, pace)
                } else {
                    full
                };
                if t >= d {
                    Clock::Over
                } else if settles {
                    let (value, slope) = easing.value_and_slope(t / d);
                    let (kick, kick_slope) = settling_speed(t / d);
                    Clock::Settling {
                        value,
                        rate: slope / d,
                        kick: kick * d,
                        kick_rate: kick_slope,
                    }
                } else if continuing {
                    Clock::Hermite { s: t / d, d }
                } else {
                    let (value, slope) = easing.value_and_slope(t / d);
                    Clock::Eased {
                        value,
                        rate: slope / d,
                    }
                }
            }
        }
    }

    /// How long a curve continuing a motion takes: `pace * distance / speed`,
    /// between a quarter of `full` and `full`, of the dominant motion. A
    /// component moving away from its target receives a continuous quarter-
    /// duration bonus, preserving a visible release frame before turning.
    /// Otherwise the dominant motion (distance left plus speed times `full`)
    /// is weighted so steeply that a lesser one barely has a say, yet
    /// continuously: no switch between components.
    fn continuing_duration(&self, target: &R, full: f32, pace: f32) -> f32 {
        let away = self
            .components(target)
            .any(|(from, velocity, to)| (to - from) * velocity < 0.0);
        let parts = || {
            self.components(target)
                .map(|(from, v, to)| ((to - from).abs(), v.abs()))
                .filter(|(distance, _)| distance.is_finite())
        };
        let travel = |(distance, speed): (f32, f32)| distance + speed * full;
        let most = parts().map(travel).fold(0.0_f32, f32::max);
        let (mut distance, mut speed) = (0.0_f32, 0.0_f32);
        for part in parts() {
            let weight = (travel(part) / most).powi(4);
            distance += part.0 * weight;
            speed += part.1 * weight;
        }
        // `min` first: a quotient that is not a number becomes `full`.
        let release_bonus = if away { full * LEAST } else { 0.0 };
        (pace * distance / speed + release_bonus)
            .min(full)
            .max(full * LEAST)
    }
}

/// The part of a sample that every component shares.
#[derive(Clone, Copy)]
enum Clock {
    /// Not started.
    Start,
    /// Past the end.
    Over,
    Spring {
        t: f32,
        omega: f32,
        zeta: f32,
    },
    /// A curve from rest: eased progress and its change per second.
    Eased {
        value: f32,
        rate: f32,
    },
    /// A curve that settles: eased progress and its change per second, and
    /// where a speed of 1 at the start has it, with the change of that.
    Settling {
        value: f32,
        rate: f32,
        kick: f32,
        kick_rate: f32,
    },
    /// Another curve continuing a motion: progress `s` of `d` seconds.
    Hermite {
        s: f32,
        d: f32,
    },
}

/// One component: `(value, velocity, done)`.
fn component(clock: Clock, from: f32, v: f32, to: f32, rest: Rest) -> (f32, f32, bool) {
    if !from.is_finite() || !to.is_finite() {
        return (to, 0.0, true);
    }
    let delta = to - from;
    let still = delta.abs() < rest.distance && v.abs() < rest.speed;
    let (x, v, done) = match clock {
        Clock::Start => (from, v, false),
        Clock::Over => (to, 0.0, true),
        Clock::Spring { t, omega, zeta } => {
            let (x, v) = spring_step(from - to, v, t, omega, zeta);
            let done = x.abs() < rest.distance && v.abs() < rest.speed;
            (to + x, v, done)
        }
        Clock::Eased { value, rate } if delta.abs() >= rest.distance => {
            (from + delta * value, delta * rate, false)
        }
        Clock::Settling {
            value,
            rate,
            kick,
            kick_rate,
        } if !still => (
            from + delta * value + v * kick,
            delta * rate + v * kick_rate,
            false,
        ),
        Clock::Hermite { s, d } if !still => {
            let m = v * d;
            let value = from + m * s * (1.0 - s) * (1.0 - s) + delta * s * s * (3.0 - 2.0 * s);
            let velocity = (m * (1.0 - s) * (1.0 - 3.0 * s) + delta * 6.0 * s * (1.0 - s)) / d;
            (value, velocity, false)
        }
        Clock::Eased { .. } | Clock::Settling { .. } | Clock::Hermite { .. } => (to, 0.0, true),
    };
    // Overflow on the way counts as arrived.
    if x.is_finite() && v.is_finite() {
        (x, v, done)
    } else {
        (to, 0.0, true)
    }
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
