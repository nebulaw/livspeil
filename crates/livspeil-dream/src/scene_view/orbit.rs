// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! An eye that goes round a point: turned and moved by dragging, brought
//! nearer by scrolling.

use livspeil_node_api::scene::Shape;
use livspeil_node_api::{Scene, SceneItem};
use livspeil_world::Viewpoint;

/// Radians turned per pixel dragged.
const TURN: f64 = 0.008;
/// How much nearer one line of the wheel brings the eye.
const WHEEL: f64 = 1.15;
/// The eye stops short of straight up and down.
const STEEPEST: f64 = 1.55;
/// The distances an eye may be at, in metres.
const DISTANCES: (f64, f64) = (0.05, 10_000.0);
/// Room left around what [`Orbit::framing`] fits.
const MARGIN: f64 = 1.1;

/// An eye at `distance` from `target`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Orbit {
    /// What it looks at and goes round.
    pub target: [f64; 3],
    /// Radians about +y; 0 looks north.
    pub yaw: f64,
    /// Radians above the target.
    pub pitch: f64,
    /// Metres from the target.
    pub distance: f64,
    /// Vertical field of view in degrees.
    pub fov: f64,
}

fn add(a: [f64; 3], b: [f64; 3], scale: f64) -> [f64; 3] {
    std::array::from_fn(|i| a[i] + b[i] * scale)
}

/// How far an object may reach from its position.
fn reach(shape: Shape, scale: [f64; 3]) -> f64 {
    let radius = match shape {
        Shape::Box { size } => size.iter().map(|s| s * s).sum::<f64>().sqrt() / 2.0,
        Shape::Sphere { radius } => radius,
        Shape::Plane { size: [x, z] } => x.hypot(z) / 2.0,
        Shape::Cylinder { radius, height } => radius.hypot(height / 2.0),
        _ => 0.0,
    };
    radius * scale.iter().fold(0.0_f64, |m, s| m.max(s.abs()))
}

impl Orbit {
    /// The eye of `viewpoint`.
    #[must_use]
    pub fn from_viewpoint(v: Viewpoint) -> Self {
        let [x, y, z]: [f64; 3] = std::array::from_fn(|i| v.eye[i] - v.target[i]);
        let distance = (x * x + y * y + z * z).sqrt().max(DISTANCES.0);
        Orbit {
            target: v.target,
            yaw: x.atan2(z),
            pitch: (y / distance).clamp(-1.0, 1.0).asin(),
            distance,
            fov: v.fov,
        }
    }

    /// Where the eye is.
    #[must_use]
    pub fn viewpoint(&self) -> Viewpoint {
        let (sy, cy) = self.yaw.sin_cos();
        let (sp, cp) = self.pitch.sin_cos();
        Viewpoint {
            eye: add(self.target, [cp * sy, sp, cp * cy], self.distance),
            target: self.target,
            fov: self.fov,
        }
    }

    /// Go round the target as the pointer moves `dx`, `dy` pixels: what is
    /// seen follows the pointer.
    pub fn turn(&mut self, dx: f64, dy: f64) {
        self.yaw -= dx * TURN;
        self.pitch = (self.pitch + dy * TURN).clamp(-STEEPEST, STEEPEST);
    }

    /// Move eye and target so what is at the target follows a pointer that
    /// moved `dx`, `dy` pixels in a view `height` pixels high.
    pub fn pan(&mut self, dx: f64, dy: f64, height: f64) {
        let metres = 2.0 * self.distance * (self.fov.to_radians() / 2.0).tan() / height.max(1.0);
        let (sy, cy) = self.yaw.sin_cos();
        let (sp, cp) = self.pitch.sin_cos();
        let right = [cy, 0.0, -sy];
        let up = [-sp * sy, cp, -sp * cy];
        self.target = add(self.target, right, -dx * metres);
        self.target = add(self.target, up, dy * metres);
    }

    /// Come nearer by `lines` of the wheel (away when negative).
    pub fn zoom(&mut self, lines: f64) {
        self.distance = (self.distance / WHEEL.powf(lines)).clamp(DISTANCES.0, DISTANCES.1);
    }

    /// The same direction of view, with every object of `scene` in sight.
    /// Unchanged if there is none.
    #[must_use]
    pub fn framing(mut self, scene: &Scene) -> Self {
        let mut bounds: Option<([f64; 3], [f64; 3])> = None;
        for item in scene.items() {
            let SceneItem::Object(o) = item else {
                continue;
            };
            let (at, r) = (o.transform.position, reach(o.shape, o.transform.scale));
            let (low, high) = bounds.get_or_insert((at, at));
            for i in 0..3 {
                low[i] = low[i].min(at[i] - r);
                high[i] = high[i].max(at[i] + r);
            }
        }
        let Some((low, high)) = bounds else {
            return self;
        };
        self.target = std::array::from_fn(|i| f64::midpoint(low[i], high[i]));
        let radius = (0..3)
            .map(|i| (high[i] - low[i]).powi(2))
            .sum::<f64>()
            .sqrt()
            / 2.0;
        let half = (self.fov.to_radians() / 2.0).sin();
        self.distance = (radius * MARGIN / half).clamp(DISTANCES.0, DISTANCES.1);
        self
    }
}

#[cfg(test)]
mod tests {
    use livspeil_node_api::scene::{Material, SceneObject, Transform};

    use super::*;

    fn close(a: [f64; 3], b: [f64; 3]) {
        assert!((0..3).all(|i| (a[i] - b[i]).abs() < 1e-9), "{a:?} {b:?}");
    }

    fn south() -> Orbit {
        Orbit::from_viewpoint(Viewpoint {
            eye: [0.0, 0.0, 10.0],
            target: [0.0; 3],
            fov: 90.0,
        })
    }

    #[test]
    fn a_viewpoint_comes_back_from_its_orbit() {
        let v = Viewpoint {
            eye: [4.0, 3.0, -5.0],
            target: [1.0, 0.5, 2.0],
            fov: 40.0,
        };
        let back = Orbit::from_viewpoint(v).viewpoint();
        close(back.eye, v.eye);
        close(back.target, v.target);
    }

    #[test]
    fn what_is_seen_follows_the_pointer() {
        // Dragging right turns the eye west, so the scene turns right.
        let mut o = south();
        o.turn(10.0, 0.0);
        assert!(o.viewpoint().eye[0] < 0.0);
        // Dragging down looks from higher up.
        let mut o = south();
        o.turn(0.0, 10.0);
        assert!(o.viewpoint().eye[1] > 0.0);
        o.turn(0.0, 1e6);
        assert!(o.pitch <= STEEPEST);

        // 100 px high at 90 degrees, 10 m away: 20 m of view, 0.2 m a pixel.
        let mut o = south();
        o.pan(10.0, 5.0, 100.0);
        close(o.target, [-2.0, 1.0, 0.0]);
        close(o.viewpoint().eye, [-2.0, 1.0, 10.0]);
    }

    #[test]
    fn the_wheel_comes_nearer_and_goes_back() {
        let mut o = south();
        o.zoom(1.0);
        assert!(o.distance < 10.0);
        o.zoom(-1.0);
        assert!((o.distance - 10.0).abs() < 1e-9);
        o.zoom(1e9);
        assert_eq!(o.distance, DISTANCES.0);
    }

    #[test]
    fn framing_looks_at_the_middle_of_the_objects() {
        let ball = |x| {
            SceneItem::Object(SceneObject {
                shape: Shape::Sphere { radius: 1.0 },
                transform: Transform {
                    position: [x, 0.0, 0.0],
                    ..Transform::default()
                },
                material: Material {
                    color: [0.5, 0.0, 0.0, 1.0],
                    roughness: 0.5,
                    metallic: 0.0,
                    emissive: [0.0; 4],
                    emissive_strength: 0.0,
                },
            })
        };
        let scene = Scene::new(vec![ball(2.0), ball(6.0)]).unwrap();
        let o = south().framing(&scene);
        close(o.target, [4.0, 0.0, 0.0]);
        // Half of (6, 2, 2) is the radius.
        let radius = 44.0_f64.sqrt() / 2.0;
        assert!((o.distance - radius * MARGIN / 45.0_f64.to_radians().sin()).abs() < 1e-9);
        assert_eq!((o.yaw, o.pitch), (south().yaw, south().pitch));
        assert_eq!(south().framing(&Scene::default()), south());
    }
}
