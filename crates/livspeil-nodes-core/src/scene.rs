// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Scene nodes: what a room shows.
//!
//! Each makes a [`Scene`] of one item, and `core.scene.merge` puts scenes
//! together; see [`livspeil_node_api::scene`] for the frame and units.
//!
//! Inputs that are often animated are forgiving where a nearest value
//! exists (roughness and metallic are clamped to `[0, 1]`, strengths and
//! powers to 0 and up). What has no sensible nearest value (a size of 0, a
//! direction of no length) is [`NodeError::InvalidInput`], as is anything
//! not finite.

use livspeil_node_api::scene::{
    Environment, Material, PointLight, Scene, SceneCamera, SceneItem, SceneObject, Shape, Sun,
    Transform,
};
use livspeil_node_api::{CookContext, NodeError, NodeImpl, NodeSpec, PortType, Value};

use crate::{float, string};

const WHITE: [f64; 4] = [0.8, 0.0, 0.0, 1.0];

fn invalid(port: &'static str, reason: impl Into<String>) -> NodeError {
    NodeError::InvalidInput {
        port,
        reason: reason.into(),
    }
}

fn number(inputs: &[Value], index: usize, port: &'static str) -> Result<f64, NodeError> {
    let x = float(inputs, index, port)?;
    if x.is_finite() {
        Ok(x)
    } else {
        Err(invalid(port, format!("must be finite, got {x}")))
    }
}

/// A number clamped to 0 and up.
fn amount(inputs: &[Value], index: usize, port: &'static str) -> Result<f64, NodeError> {
    Ok(number(inputs, index, port)?.max(0.0))
}

fn vector(inputs: &[Value], index: usize, port: &'static str) -> Result<[f64; 3], NodeError> {
    match inputs.get(index) {
        Some(Value::Vec3(v)) if v.iter().all(|x| x.is_finite()) => Ok(*v),
        Some(Value::Vec3(v)) => Err(invalid(port, format!("must be finite, got {v:?}"))),
        _ => Err(invalid(port, "expected a Vec3")),
    }
}

fn color(inputs: &[Value], index: usize, port: &'static str) -> Result<[f64; 4], NodeError> {
    match inputs.get(index) {
        Some(Value::Color(c)) if c.iter().all(|x| x.is_finite()) => Ok(*c),
        Some(Value::Color(c)) => Err(invalid(port, format!("must be finite, got {c:?}"))),
        _ => Err(invalid(port, "expected a Color")),
    }
}

/// The output of a node that makes `item`.
fn one(item: SceneItem) -> Result<Vec<Value>, NodeError> {
    let scene = Scene::new(vec![item]).map_err(|e| NodeError::Failed(e.to_string()))?;
    Ok(vec![Value::Scene(scene)])
}

/// A node type whose spec is what `$spec` returns.
macro_rules! node {
    ($(#[$doc:meta])* $name:ident, $spec:ident) => {
        $(#[$doc])*
        #[derive(Debug)]
        pub struct $name {
            spec: NodeSpec,
        }

        impl $name {
            #[must_use]
            pub fn new() -> Self {
                $name { spec: $spec() }
            }
        }

        impl Default for $name {
            fn default() -> Self {
                Self::new()
            }
        }
    };
}

fn shape_spec() -> NodeSpec {
    NodeSpec::new(
        "core.scene.shape",
        1,
        "An object: a shape, where it is and its material",
    )
    .input(
        "kind",
        PortType::String,
        Some(Value::String("box".to_owned())),
    )
    .input("size", PortType::Vec3, Some(Value::Vec3([1.0; 3])))
    .input("position", PortType::Vec3, Some(Value::Vec3([0.0; 3])))
    .input("rotation", PortType::Vec3, Some(Value::Vec3([0.0; 3])))
    .input("scale", PortType::Vec3, Some(Value::Vec3([1.0; 3])))
    .input("color", PortType::Color, Some(Value::Color(WHITE)))
    .input("roughness", PortType::Float, Some(Value::Float(0.5)))
    .input("metallic", PortType::Float, Some(Value::Float(0.0)))
    .input("emissive", PortType::Color, Some(Value::Color(WHITE)))
    .input(
        "emissive_strength",
        PortType::Float,
        Some(Value::Float(0.0)),
    )
    .output("scene", PortType::Scene)
}

node!(
    /// `core.scene.shape@1`: one object.
    ///
    /// `kind` is `box`, `sphere`, `plane` or `cylinder`. `size` is read by
    /// kind: a box's edges `(x, y, z)`; a sphere's diameter `x`; a plane's
    /// width `x` and depth `z`; a cylinder's diameter `x` and height `y`.
    /// What a kind reads must be above 0.
    SceneShape,
    shape_spec
);

fn shape(kind: &str, size: [f64; 3]) -> Result<Shape, NodeError> {
    let [x, y, z] = size;
    let (shape, read): (Shape, &[f64]) = match kind {
        "box" => (Shape::Box { size }, &size),
        "sphere" => (Shape::Sphere { radius: x / 2.0 }, &[x]),
        "plane" => (Shape::Plane { size: [x, z] }, &[x, z]),
        "cylinder" => (
            Shape::Cylinder {
                radius: x / 2.0,
                height: y,
            },
            &[x, y],
        ),
        other => {
            return Err(invalid(
                "kind",
                format!("'{other}' is not box, sphere, plane or cylinder"),
            ));
        }
    };
    if read.iter().all(|v| *v > 0.0) {
        Ok(shape)
    } else {
        Err(invalid("size", format!("a {kind} needs sizes above 0")))
    }
}

impl NodeImpl for SceneShape {
    fn spec(&self) -> &NodeSpec {
        &self.spec
    }

    fn cook(&self, _ctx: &CookContext, inputs: &[Value]) -> Result<Vec<Value>, NodeError> {
        let shape = shape(string(inputs, 0, "kind")?, vector(inputs, 1, "size")?)?;
        one(SceneItem::Object(SceneObject {
            shape,
            transform: Transform {
                position: vector(inputs, 2, "position")?,
                rotation: vector(inputs, 3, "rotation")?,
                scale: vector(inputs, 4, "scale")?,
            },
            material: Material {
                color: color(inputs, 5, "color")?,
                roughness: number(inputs, 6, "roughness")?.clamp(0.0, 1.0),
                metallic: number(inputs, 7, "metallic")?.clamp(0.0, 1.0),
                emissive: color(inputs, 8, "emissive")?,
                emissive_strength: amount(inputs, 9, "emissive_strength")?,
            },
        }))
    }
}

fn sun_spec() -> NodeSpec {
    NodeSpec::new(
        "core.scene.sun",
        1,
        "A sun: the direction towards it, color and lux",
    )
    .input(
        "direction",
        PortType::Vec3,
        Some(Value::Vec3([0.0, 1.0, 0.0])),
    )
    .input(
        "color",
        PortType::Color,
        Some(Value::Color([0.98, 0.02, 90.0, 1.0])),
    )
    .input("illuminance", PortType::Float, Some(Value::Float(10_000.0)))
    .output("scene", PortType::Scene)
}

node!(
    /// `core.scene.sun@1`: a sun. `direction` points **towards** it and is
    /// normalized, so `core.sky.sun_direction` can feed it. A sun below
    /// the horizon is still a sun: what it lights is the renderer's matter.
    SceneSun,
    sun_spec
);

impl NodeImpl for SceneSun {
    fn spec(&self) -> &NodeSpec {
        &self.spec
    }

    fn cook(&self, _ctx: &CookContext, inputs: &[Value]) -> Result<Vec<Value>, NodeError> {
        let [x, y, z] = vector(inputs, 0, "direction")?;
        let length = x.hypot(y).hypot(z);
        if !(length > 0.0 && length.is_finite()) {
            return Err(invalid("direction", "must have a length"));
        }
        one(SceneItem::Sun(Sun {
            direction: [x / length, y / length, z / length],
            color: color(inputs, 1, "color")?,
            illuminance: amount(inputs, 2, "illuminance")?,
        }))
    }
}

fn point_light_spec() -> NodeSpec {
    NodeSpec::new(
        "core.scene.point_light",
        1,
        "A lamp: position, color, lumens and range",
    )
    .input(
        "position",
        PortType::Vec3,
        Some(Value::Vec3([0.0, 2.0, 0.0])),
    )
    .input(
        "color",
        PortType::Color,
        Some(Value::Color([0.85, 0.12, 70.0, 1.0])),
    )
    .input("power", PortType::Float, Some(Value::Float(800.0)))
    .input("range", PortType::Float, Some(Value::Float(20.0)))
    .output("scene", PortType::Scene)
}

node!(
    /// `core.scene.point_light@1`: a lamp. `power` is in lumens, `range`
    /// (above 0) in metres.
    ScenePointLight,
    point_light_spec
);

impl NodeImpl for ScenePointLight {
    fn spec(&self) -> &NodeSpec {
        &self.spec
    }

    fn cook(&self, _ctx: &CookContext, inputs: &[Value]) -> Result<Vec<Value>, NodeError> {
        let range = number(inputs, 3, "range")?;
        if range <= 0.0 {
            return Err(invalid("range", format!("must be above 0, got {range}")));
        }
        one(SceneItem::PointLight(PointLight {
            position: vector(inputs, 0, "position")?,
            color: color(inputs, 1, "color")?,
            power: amount(inputs, 2, "power")?,
            range,
        }))
    }
}

fn camera_spec() -> NodeSpec {
    NodeSpec::new(
        "core.scene.camera",
        1,
        "A camera: position, target and field of view",
    )
    .input(
        "position",
        PortType::Vec3,
        Some(Value::Vec3([4.0, 3.0, 6.0])),
    )
    .input("target", PortType::Vec3, Some(Value::Vec3([0.0, 0.5, 0.0])))
    .input("fov", PortType::Float, Some(Value::Float(45.0)))
    .output("scene", PortType::Scene)
}

node!(
    /// `core.scene.camera@1`: where the room is meant to be seen from.
    /// `fov` is the vertical field of view in degrees, above 0 and below
    /// 180; `target` must not be the camera's own place.
    SceneCameraNode,
    camera_spec
);

impl NodeImpl for SceneCameraNode {
    fn spec(&self) -> &NodeSpec {
        &self.spec
    }

    fn cook(&self, _ctx: &CookContext, inputs: &[Value]) -> Result<Vec<Value>, NodeError> {
        let position = vector(inputs, 0, "position")?;
        let target = vector(inputs, 1, "target")?;
        if position == target {
            return Err(invalid("target", "must not be the camera's position"));
        }
        let fov = number(inputs, 2, "fov")?;
        if !(fov > 0.0 && fov < 180.0) {
            return Err(invalid(
                "fov",
                format!("must be above 0 and below 180, got {fov}"),
            ));
        }
        one(SceneItem::Camera(SceneCamera {
            position,
            target,
            fov,
        }))
    }
}

fn environment_spec() -> NodeSpec {
    NodeSpec::new(
        "core.scene.environment",
        1,
        "The surroundings: background and ambient light",
    )
    .input(
        "background",
        PortType::Color,
        Some(Value::Color([0.25, 0.03, 250.0, 1.0])),
    )
    .input(
        "ambient",
        PortType::Color,
        Some(Value::Color([0.9, 0.02, 250.0, 1.0])),
    )
    .input(
        "ambient_strength",
        PortType::Float,
        Some(Value::Float(80.0)),
    )
    .output("scene", PortType::Scene)
}

node!(
    /// `core.scene.environment@1`: the color behind the scene and the light
    /// from all sides (`ambient_strength` in cd/m²).
    SceneEnvironment,
    environment_spec
);

impl NodeImpl for SceneEnvironment {
    fn spec(&self) -> &NodeSpec {
        &self.spec
    }

    fn cook(&self, _ctx: &CookContext, inputs: &[Value]) -> Result<Vec<Value>, NodeError> {
        one(SceneItem::Environment(Environment {
            background: color(inputs, 0, "background")?,
            ambient: color(inputs, 1, "ambient")?,
            ambient_strength: amount(inputs, 2, "ambient_strength")?,
        }))
    }
}

fn merge_spec() -> NodeSpec {
    ["a", "b", "c", "d"]
        .into_iter()
        .fold(
            NodeSpec::new("core.scene.merge", 1, "Put up to four scenes together"),
            |spec, name| spec.input(name, PortType::Scene, Some(Value::Scene(Scene::default()))),
        )
        .output("scene", PortType::Scene)
}

node!(
    /// `core.scene.merge@1`: the items of `a`, `b`, `c` and `d`, in that
    /// order. Unconnected inputs are empty; chain merges for more. More
    /// than [`livspeil_node_api::scene::MAX_SCENE_ITEMS`] items is an
    /// error.
    SceneMerge,
    merge_spec
);

impl NodeImpl for SceneMerge {
    fn spec(&self) -> &NodeSpec {
        &self.spec
    }

    fn cook(&self, _ctx: &CookContext, inputs: &[Value]) -> Result<Vec<Value>, NodeError> {
        let scenes = inputs
            .iter()
            .zip(["a", "b", "c", "d"])
            .map(|(value, port)| {
                value
                    .as_scene()
                    .ok_or_else(|| invalid(port, "expected a Scene"))
            })
            .collect::<Result<Vec<_>, _>>()?;
        let merged = Scene::join(scenes).map_err(|e| NodeError::Failed(e.to_string()))?;
        Ok(vec![Value::Scene(merged)])
    }
}
