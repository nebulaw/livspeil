// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: MPL-2.0

//! How a change moves: spring and easing descriptions.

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
}

impl Easing {
    /// Map progress `t` in 0..=1 to eased progress.
    #[must_use]
    pub fn apply(self, t: f32) -> f32 {
        let t = t.clamp(0.0, 1.0);
        match self {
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
            Easing::CubicBezier(x1, y1, x2, y2) => cubic_bezier(x1, y1, x2, y2, t),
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

fn cubic_bezier(x1: f32, y1: f32, x2: f32, y2: f32, x: f32) -> f32 {
    // Newton iterations, falling back to bisection.
    let mut s = x;
    for _ in 0..8 {
        let err = bezier(x1, x2, s) - x;
        if err.abs() < 1e-5 {
            return bezier(y1, y2, s);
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
    bezier(y1, y2, s)
}

/// How a property should move, after profile, speed and Reduce Motion are applied.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum MotionSpec {
    /// Jump to the target.
    Instant,
    /// Animate with this spring (`response` already divided by speed).
    Spring(SpringSpec),
}
