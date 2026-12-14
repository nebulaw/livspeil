// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: MPL-2.0

//! The motion math. Time is passed in; nothing here reads a clock.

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
