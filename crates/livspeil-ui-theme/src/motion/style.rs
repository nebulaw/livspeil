// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: MPL-2.0

//! How a change moves: a [`Style`], given as data, that the evaluator runs.

use std::time::Duration;

use super::eval::MAX_MOTION_SECONDS;

/// Spring parameters: `response` is the period in seconds of the undamped
/// oscillation (how quickly it gets there), `damping` the damping ratio
/// (1 = critically damped, < 1 overshoots).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SpringSpec {
    /// Seconds; 0 means instant.
    pub response: f32,
    /// Damping ratio, > 0.
    pub damping: f32,
}

impl SpringSpec {
    /// A spring spec.
    #[must_use]
    pub const fn new(response: f32, damping: f32) -> Self {
        SpringSpec { response, damping }
    }

    /// The same spring without overshoot (damping at least 1). Shared by the
    /// Calm profile and Reduce Motion.
    #[must_use]
    pub fn without_overshoot(self) -> Self {
        SpringSpec {
            response: self.response,
            damping: self.damping.max(1.0),
        }
    }

    /// `(omega, zeta)` for the spring step, inside the range it is stable in.
    pub(super) fn coefficients(self) -> (f32, f32) {
        let response = self.response.clamp(1e-3, MAX_MOTION_SECONDS);
        let zeta = if self.damping.is_finite() {
            self.damping.clamp(0.01, 100.0)
        } else {
            1.0
        };
        (std::f32::consts::TAU / response, zeta)
    }
}

/// Tween easing curves.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Easing {
    /// Constant speed.
    Linear,
    /// Cubic ease in.
    EaseIn,
    /// Cubic ease out.
    EaseOut,
    /// Cubic ease in-out.
    EaseInOut,
    /// CSS-style cubic Bézier `(x1, y1, x2, y2)`.
    CubicBezier(f32, f32, f32, f32),
    /// Gathers speed at once and eases gently into place, without passing
    /// it: nine tenths of the way in a third of the time. A motion that takes
    /// over another goes on from its speed in the same shape and at the same
    /// pace ([`Motion`](super::eval::Motion)).
    Settle,
}

/// How steep [`Easing::Settle`] is: at 11.5 all but a thousandth of the way is
/// done when its time is up.
pub(super) const SETTLE: f32 = 11.5;

/// [`Easing::Settle`] before it is scaled to end at exactly 1.
fn settling(t: f32) -> f32 {
    1.0 - (1.0 + SETTLE * t) * (-SETTLE * t).exp()
}

/// The least part of its length that a curve takes to continue a motion.
pub(super) const LEAST: f32 = 0.25;

/// What a speed of 1 at the start adds to [`Easing::Settle`] at `t`, and how
/// fast that changes: it goes out, turns and is nothing at the end. With it
/// the curve is what a critically damped spring does from that speed.
pub(super) fn settling_speed(t: f32) -> (f32, f32) {
    let (now, end) = ((-SETTLE * t).exp(), (-SETTLE).exp());
    (t * (now - end), (1.0 - SETTLE * t) * now - end)
}

impl Easing {
    /// Map progress `t` in 0..=1 to eased progress.
    #[must_use]
    pub fn apply(self, t: f32) -> f32 {
        let t = t.clamp(0.0, 1.0);
        match self.sanitized() {
            Easing::Linear => t,
            Easing::EaseIn => t * t * t,
            Easing::EaseOut => 1.0 - (1.0 - t).powi(3),
            Easing::EaseInOut => {
                if t < 0.5 {
                    4.0 * t * t * t
                } else {
                    1.0 - (-2.0 * t + 2.0).powi(3) / 2.0
                }
            }
            Easing::CubicBezier(x1, y1, x2, y2) => bezier(y1, y2, bezier_param(x1, x2, t)),
            Easing::Settle => settling(t) / settling(1.0),
        }
    }

    /// [`Self::apply`] and [`Self::slope`] together, solving the curve once.
    pub(super) fn value_and_slope(self, t: f32) -> (f32, f32) {
        let t = t.clamp(0.0, 1.0);
        if let Easing::CubicBezier(x1, y1, x2, y2) = self.sanitized() {
            let s = bezier_param(x1, x2, t);
            let dx = bezier_slope(x1, x2, s);
            if dx > 1e-3 {
                return (bezier(y1, y2, s), bezier_slope(y1, y2, s) / dx);
            }
        }
        (self.apply(t), self.slope(t))
    }

    /// The slope of [`Self::apply`] at `t`: eased progress per progress.
    #[must_use]
    pub fn slope(self, t: f32) -> f32 {
        let t = t.clamp(0.0, 1.0);
        match self.sanitized() {
            Easing::Linear => 1.0,
            Easing::EaseIn => 3.0 * t * t,
            Easing::EaseOut => 3.0 * (1.0 - t).powi(2),
            Easing::EaseInOut => {
                if t < 0.5 {
                    12.0 * t * t
                } else {
                    3.0 * (-2.0 * t + 2.0).powi(2)
                }
            }
            Easing::Settle => SETTLE * SETTLE * t * (-SETTLE * t).exp() / settling(1.0),
            Easing::CubicBezier(x1, y1, x2, y2) => {
                let s = bezier_param(x1, x2, t);
                let dx = bezier_slope(x1, x2, s);
                if dx > 1e-3 {
                    bezier_slope(y1, y2, s) / dx
                } else {
                    // A vertical tangent: take the slope over a short span.
                    let (a, b) = ((t - 1e-3).max(0.0), (t + 1e-3).min(1.0));
                    (self.apply(b) - self.apply(a)) / (b - a)
                }
            }
        }
    }

    /// The same curve held inside its end points: it never passes them.
    #[must_use]
    pub fn without_overshoot(self) -> Self {
        match self {
            Easing::CubicBezier(x1, y1, x2, y2) => {
                Easing::CubicBezier(x1, y1.clamp(0.0, 1.0), x2, y2.clamp(0.0, 1.0))
            }
            other => other,
        }
    }

    /// Control points the math is safe for: `x` in 0..=1 (as CSS requires),
    /// `y` bounded; a number that is not finite makes the curve linear.
    fn sanitized(self) -> Self {
        match self {
            Easing::CubicBezier(x1, y1, x2, y2) => {
                if [x1, y1, x2, y2].iter().all(|v| v.is_finite()) {
                    Easing::CubicBezier(
                        x1.clamp(0.0, 1.0),
                        y1.clamp(-10.0, 10.0),
                        x2.clamp(0.0, 1.0),
                        y2.clamp(-10.0, 10.0),
                    )
                } else {
                    Easing::Linear
                }
            }
            other => other,
        }
    }
}

fn bezier(a: f32, b: f32, s: f32) -> f32 {
    // B(s) with P0 = 0, P3 = 1.
    let u = 1.0 - s;
    3.0 * u * u * s * a + 3.0 * u * s * s * b + s * s * s
}

fn bezier_slope(a: f32, b: f32, s: f32) -> f32 {
    let u = 1.0 - s;
    3.0 * u * u * a + 6.0 * u * s * (b - a) + 3.0 * s * s * (1.0 - b)
}

/// The curve parameter at which the bezier's x is `x`.
fn bezier_param(x1: f32, x2: f32, x: f32) -> f32 {
    // Newton iterations, falling back to bisection.
    let mut s = x;
    for _ in 0..8 {
        let err = bezier(x1, x2, s) - x;
        if err.abs() < 1e-5 {
            return s;
        }
        let d = bezier_slope(x1, x2, s);
        if d.abs() < 1e-6 {
            break;
        }
        s = (s - err / d).clamp(0.0, 1.0);
    }
    let (mut lo, mut hi) = (0.0_f32, 1.0_f32);
    s = x;
    for _ in 0..30 {
        let v = bezier(x1, x2, s);
        if (v - x).abs() < 1e-5 {
            break;
        }
        if v < x {
            lo = s;
        } else {
            hi = s;
        }
        s = 0.5 * (lo + hi);
    }
    s
}

/// How a value goes from where it is to its target.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Style {
    /// A timed curve. A motion that is already moving when it starts follows
    /// a curve from its own speed instead (see the evaluator).
    Curve {
        /// Seconds; 0 means instant.
        duration: f32,
        /// The shape, from rest.
        easing: Easing,
    },
    /// A spring.
    Spring(SpringSpec),
}

impl Style {
    /// A timed curve.
    #[must_use]
    pub fn curve(duration: Duration, easing: Easing) -> Self {
        Style::Curve {
            duration: duration.as_secs_f32(),
            easing,
        }
    }

    /// Whether it jumps: its duration or response is zero, negative or not
    /// a finite number.
    #[must_use]
    pub fn is_instant(self) -> bool {
        let seconds = match self {
            Style::Curve { duration, .. } => duration,
            Style::Spring(s) => s.response,
        };
        !(seconds.is_finite() && seconds > 0.0)
    }

    /// The same style without overshoot: for motion nothing threw.
    #[must_use]
    pub fn without_overshoot(self) -> Self {
        match self {
            Style::Curve { duration, easing } => Style::Curve {
                duration,
                easing: easing.without_overshoot(),
            },
            Style::Spring(s) => Style::Spring(s.without_overshoot()),
        }
    }

    /// The style for a motion that starts where it ends, at a speed, and so
    /// only goes out and back. Without a distance to go a curve takes the
    /// least part of its length ([`LEAST`]); in this one that part is the
    /// whole. A spring takes its time either way.
    pub(super) fn out_and_back(self) -> Self {
        match self {
            Style::Curve { duration, easing } => Style::Curve {
                duration: duration / LEAST,
                easing,
            },
            spring @ Style::Spring(_) => spring,
        }
    }

    /// The same style `speed` times as fast.
    #[must_use]
    pub fn at_speed(self, speed: f32) -> Self {
        match self {
            Style::Curve { duration, easing } => Style::Curve {
                duration: duration / speed,
                easing,
            },
            Style::Spring(s) => Style::Spring(SpringSpec {
                response: s.response / speed,
                damping: s.damping,
            }),
        }
    }
}

/// How a property should move, after profile, speed and Reduce Motion are applied.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum MotionSpec {
    /// Jump to the target.
    Instant,
    /// Animate with this style (the speed already applied).
    Run(Style),
}

impl MotionSpec {
    /// The same motion without overshoot.
    #[must_use]
    pub fn without_overshoot(self) -> Self {
        match self {
            MotionSpec::Instant => MotionSpec::Instant,
            MotionSpec::Run(style) => MotionSpec::Run(style.without_overshoot()),
        }
    }
}
