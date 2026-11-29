// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: MPL-2.0

//! What a room shows ([`Value::Scene`](crate::Value::Scene)).
//!
//! A [`Scene`] is a list of [`SceneItem`]s in plain data: no renderer's
//! types, so scenes can be computed, compared and printed headlessly, and
//! any renderer can draw them. Scenes are immutable and cheap to clone, and
//! validated when made: whoever holds one can rely on its numbers.
//!
//! The frame is right-handed with **+y up, +x east and +z south**. Lengths
//! are metres and angles degrees. Colors are OKLCH plus alpha, as
//! [`Value::Color`](crate::Value::Color).
//!
//! With the `serde` feature a scene serializes as its list of items and
//! deserializing validates like [`Scene::new`].

use std::fmt;
use std::sync::Arc;

use crate::Value;

/// The most items a scene may hold.
pub const MAX_SCENE_ITEMS: usize = 1024;

/// The shape of an object, centred on its origin.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[non_exhaustive]
pub enum Shape {
    /// A box with these edge lengths along x, y and z.
    Box {
        /// Edge lengths, above 0.
        size: [f64; 3],
    },
    /// A sphere.
    Sphere {
        /// Above 0.
        radius: f64,
    },
    /// A flat rectangle facing +y.
    Plane {
        /// Width along x and depth along z, above 0.
        size: [f64; 2],
    },
    /// A cylinder standing along y.
    Cylinder {
        /// Above 0.
        radius: f64,
        /// Above 0.
        height: f64,
    },
}

impl Shape {
    /// `box`, `sphere`, `plane` or `cylinder`.
    #[must_use]
    pub fn name(&self) -> &'static str {
        match self {
            Shape::Box { .. } => "box",
            Shape::Sphere { .. } => "sphere",
            Shape::Plane { .. } => "plane",
            Shape::Cylinder { .. } => "cylinder",
        }
    }
}

/// Where an object is: scaled, then rotated about x, y and z in that order
/// (fixed axes), then moved.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Transform {
    /// Position of the origin.
    pub position: [f64; 3],
    /// Degrees about x, y and z.
    pub rotation: [f64; 3],
    /// Factors along x, y and z.
    pub scale: [f64; 3],
}

impl Default for Transform {
    fn default() -> Self {
        Transform {
            position: [0.0; 3],
            rotation: [0.0; 3],
            scale: [1.0; 3],
        }
    }
}

/// How a surface looks.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Material {
    /// The surface's color.
    pub color: [f64; 4],
    /// 0 (mirror) to 1 (matte).
    pub roughness: f64,
    /// 0 (not a metal) to 1 (a metal).
    pub metallic: f64,
    /// The color of the light it gives off.
    pub emissive: [f64; 4],
    /// How strongly it glows, 0 or more; 0 is not at all.
    pub emissive_strength: f64,
}

/// A visible thing.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct SceneObject {
    /// Its form.
    pub shape: Shape,
    /// Its place.
    pub transform: Transform,
    /// Its surface.
    pub material: Material,
}

/// A light from far away, the same everywhere.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Sun {
    /// The unit vector **towards** the sun.
    pub direction: [f64; 3],
    /// The light's color.
    pub color: [f64; 4],
    /// Lux, 0 or more.
    pub illuminance: f64,
}

/// A lamp shining in every direction.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct PointLight {
    /// Where it is.
    pub position: [f64; 3],
    /// The light's color.
    pub color: [f64; 4],
    /// Lumens, 0 or more.
    pub power: f64,
    /// How far it reaches, above 0.
    pub range: f64,
}

/// Where the room is meant to be seen from.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct SceneCamera {
    /// Where the eye is.
    pub position: [f64; 3],
    /// What it looks at; not the eye's own place.
    pub target: [f64; 3],
    /// Vertical field of view in degrees, above 0 and below 180.
    pub fov: f64,
}

/// What is around everything.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Environment {
    /// The color behind the scene.
    pub background: [f64; 4],
    /// The color of the light from all sides.
    pub ambient: [f64; 4],
    /// Its luminance in candela per square metre, 0 or more.
    pub ambient_strength: f64,
}

/// One entry of a scene.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[non_exhaustive]
pub enum SceneItem {
    /// A visible thing.
    Object(SceneObject),
    /// A sun.
    Sun(Sun),
    /// A lamp.
    PointLight(PointLight),
    /// A viewpoint.
    Camera(SceneCamera),
    /// The surroundings.
    Environment(Environment),
}

/// Why items do not make a scene.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SceneError {
    /// More than [`MAX_SCENE_ITEMS`].
    TooManyItems {
        /// How many there would have been.
        count: usize,
    },
    /// A number out of its range, or not finite.
    Invalid {
        /// The item's place in the list.
        item: usize,
        /// Which of its fields.
        field: &'static str,
    },
}

impl fmt::Display for SceneError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SceneError::TooManyItems { count } => write!(
                f,
                "a scene holds at most {MAX_SCENE_ITEMS} items, not {count}"
            ),
            SceneError::Invalid { item, field } => {
                write!(f, "scene item {item} has an invalid {field}")
            }
        }
    }
}

impl std::error::Error for SceneError {}

fn finite(xs: &[f64]) -> bool {
    xs.iter().all(|x| x.is_finite())
}

fn positive(xs: &[f64]) -> bool {
    xs.iter().all(|x| x.is_finite() && *x > 0.0)
}

fn not_negative(x: f64) -> bool {
    x.is_finite() && x >= 0.0
}

fn unit_range(x: f64) -> bool {
    (0.0..=1.0).contains(&x)
}

impl SceneItem {
    /// `object`, `sun`, `point_light`, `camera` or `environment`.
    #[must_use]
    pub fn kind(&self) -> &'static str {
        match self {
            SceneItem::Object(_) => "object",
            SceneItem::Sun(_) => "sun",
            SceneItem::PointLight(_) => "point_light",
            SceneItem::Camera(_) => "camera",
            SceneItem::Environment(_) => "environment",
        }
    }

    /// The item's fields by name, in a fixed order, as plain values: for
    /// whatever prints, shows or compares scenes. An object's start with
    /// its `shape` name and the sizes of that shape.
    #[must_use]
    pub fn fields(&self) -> Vec<(&'static str, Value)> {
        let (vec3, color, float) = (Value::Vec3, Value::Color, Value::Float);
        match self {
            SceneItem::Object(o) => {
                let mut out = vec![("shape", Value::String(o.shape.name().to_owned()))];
                match o.shape {
                    Shape::Box { size } => out.push(("size", vec3(size))),
                    Shape::Sphere { radius } => out.push(("radius", float(radius))),
                    Shape::Plane { size } => out.push(("size", Value::Vec2(size))),
                    Shape::Cylinder { radius, height } => {
                        out.push(("radius", float(radius)));
                        out.push(("height", float(height)));
                    }
                }
                let (t, m) = (o.transform, o.material);
                out.extend([
                    ("position", vec3(t.position)),
                    ("rotation", vec3(t.rotation)),
                    ("scale", vec3(t.scale)),
                    ("color", color(m.color)),
                    ("roughness", float(m.roughness)),
                    ("metallic", float(m.metallic)),
                    ("emissive", color(m.emissive)),
                    ("emissive_strength", float(m.emissive_strength)),
                ]);
                out
            }
            SceneItem::Sun(s) => vec![
                ("direction", vec3(s.direction)),
                ("color", color(s.color)),
                ("illuminance", float(s.illuminance)),
            ],
            SceneItem::PointLight(l) => vec![
                ("position", vec3(l.position)),
                ("color", color(l.color)),
                ("power", float(l.power)),
                ("range", float(l.range)),
            ],
            SceneItem::Camera(c) => vec![
                ("position", vec3(c.position)),
                ("target", vec3(c.target)),
                ("fov", float(c.fov)),
            ],
            SceneItem::Environment(e) => vec![
                ("background", color(e.background)),
                ("ambient", color(e.ambient)),
                ("ambient_strength", float(e.ambient_strength)),
            ],
        }
    }

    /// The first field that is out of range, if any.
    fn invalid_field(&self) -> Option<&'static str> {
        let checks: &[(&'static str, bool)] = match self {
            SceneItem::Object(o) => &[
                (
                    "shape",
                    match o.shape {
                        Shape::Box { size } => positive(&size),
                        Shape::Sphere { radius } => positive(&[radius]),
                        Shape::Plane { size } => positive(&size),
                        Shape::Cylinder { radius, height } => positive(&[radius, height]),
                    },
                ),
                ("position", finite(&o.transform.position)),
                ("rotation", finite(&o.transform.rotation)),
                ("scale", finite(&o.transform.scale)),
                ("color", finite(&o.material.color)),
                ("roughness", unit_range(o.material.roughness)),
                ("metallic", unit_range(o.material.metallic)),
                ("emissive", finite(&o.material.emissive)),
                (
                    "emissive_strength",
                    not_negative(o.material.emissive_strength),
                ),
            ],
            SceneItem::Sun(s) => {
                let length = s.direction.iter().map(|x| x * x).sum::<f64>();
                &[
                    ("direction", (length - 1.0).abs() < 1e-6),
                    ("color", finite(&s.color)),
                    ("illuminance", not_negative(s.illuminance)),
                ]
            }
            SceneItem::PointLight(l) => &[
                ("position", finite(&l.position)),
                ("color", finite(&l.color)),
                ("power", not_negative(l.power)),
                ("range", positive(&[l.range])),
            ],
            SceneItem::Camera(c) => &[
                ("position", finite(&c.position)),
                ("target", finite(&c.target) && c.target != c.position),
                ("fov", c.fov > 0.0 && c.fov < 180.0),
            ],
            SceneItem::Environment(e) => &[
                ("background", finite(&e.background)),
                ("ambient", finite(&e.ambient)),
                ("ambient_strength", not_negative(e.ambient_strength)),
            ],
        };
        checks.iter().find(|(_, ok)| !ok).map(|(field, _)| *field)
    }
}

/// What a room shows: items in order. The default is empty.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(try_from = "Vec<SceneItem>", into = "Vec<SceneItem>")
)]
pub struct Scene {
    items: Arc<[SceneItem]>,
}

impl Default for Scene {
    fn default() -> Self {
        Scene {
            items: Arc::new([]),
        }
    }
}

impl Scene {
    /// A scene of `items`.
    ///
    /// # Errors
    /// [`SceneError`] if there are too many or one is out of range.
    pub fn new(items: Vec<SceneItem>) -> Result<Self, SceneError> {
        if items.len() > MAX_SCENE_ITEMS {
            return Err(SceneError::TooManyItems { count: items.len() });
        }
        if let Some((item, field)) = items
            .iter()
            .enumerate()
            .find_map(|(i, x)| Some((i, x.invalid_field()?)))
        {
            return Err(SceneError::Invalid { item, field });
        }
        Ok(Scene {
            items: items.into(),
        })
    }

    /// The items of `scenes`, one after another.
    ///
    /// # Errors
    /// [`SceneError::TooManyItems`] if together they are too many.
    pub fn join<'a>(scenes: impl IntoIterator<Item = &'a Scene>) -> Result<Self, SceneError> {
        let mut parts = scenes.into_iter().filter(|s| !s.is_empty());
        let Some(first) = parts.next() else {
            return Ok(Scene::default());
        };
        let rest: Vec<&Scene> = parts.collect();
        if rest.is_empty() {
            return Ok(first.clone());
        }
        let count = first.len() + rest.iter().map(|s| s.len()).sum::<usize>();
        if count > MAX_SCENE_ITEMS {
            return Err(SceneError::TooManyItems { count });
        }
        let mut items = Vec::with_capacity(count);
        for scene in std::iter::once(first).chain(rest) {
            items.extend_from_slice(&scene.items);
        }
        // Each was valid already.
        Ok(Scene {
            items: items.into(),
        })
    }

    /// The items, in order.
    #[must_use]
    pub fn items(&self) -> &[SceneItem] {
        &self.items
    }

    /// How many items.
    #[must_use]
    pub fn len(&self) -> usize {
        self.items.len()
    }

    /// Whether there are none.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }
}

#[cfg(feature = "serde")]
impl TryFrom<Vec<SceneItem>> for Scene {
    type Error = SceneError;

    fn try_from(items: Vec<SceneItem>) -> Result<Self, SceneError> {
        Scene::new(items)
    }
}

#[cfg(feature = "serde")]
impl From<Scene> for Vec<SceneItem> {
    fn from(scene: Scene) -> Self {
        scene.items.to_vec()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lamp(range: f64) -> SceneItem {
        SceneItem::PointLight(PointLight {
            position: [0.0, 2.0, 0.0],
            color: [0.9, 0.1, 70.0, 1.0],
            power: 800.0,
            range,
        })
    }

    #[test]
    fn items_are_checked_with_their_place_and_field() {
        assert_eq!(
            Scene::new(vec![lamp(1.0), lamp(0.0)]),
            Err(SceneError::Invalid {
                item: 1,
                field: "range"
            })
        );
        assert!(Scene::new(vec![lamp(f64::INFINITY)]).is_err());
        let eye = SceneItem::Camera(SceneCamera {
            position: [1.0; 3],
            target: [1.0; 3],
            fov: 45.0,
        });
        assert_eq!(
            Scene::new(vec![eye]),
            Err(SceneError::Invalid {
                item: 0,
                field: "target"
            })
        );
    }

    #[test]
    fn scenes_join_in_order_up_to_the_limit() {
        let one = Scene::new(vec![lamp(1.0)]).unwrap();
        let two = Scene::new(vec![lamp(2.0)]).unwrap();
        let both = Scene::join([&one, &Scene::default(), &two]).unwrap();
        assert_eq!(both.items(), [lamp(1.0), lamp(2.0)]);
        assert_eq!(Scene::join([]).unwrap(), Scene::default());

        let full = Scene::new(vec![lamp(1.0); MAX_SCENE_ITEMS]).unwrap();
        assert_eq!(
            Scene::join([&full, &one]),
            Err(SceneError::TooManyItems {
                count: MAX_SCENE_ITEMS + 1
            })
        );
        assert!(Scene::new(vec![lamp(1.0); MAX_SCENE_ITEMS + 1]).is_err());
    }

    #[cfg(feature = "serde")]
    #[test]
    fn deserializing_validates() {
        let scene = Scene::new(vec![lamp(3.0)]).unwrap();
        let text = serde_json::to_string(&scene).unwrap();
        assert_eq!(serde_json::from_str::<Scene>(&text).unwrap(), scene);
        let bad = text.replace("\"range\":3.0", "\"range\":-1.0");
        assert!(serde_json::from_str::<Scene>(&bad).is_err());
    }
}
