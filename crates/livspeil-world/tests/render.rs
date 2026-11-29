// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The engine on a real GPU: coarse properties of the picture. Skipped
//! (with a message) on CI, whose machines have none, and where there is
//! no hardware adapter.

use std::sync::{Mutex, PoisonError};

use livspeil_node_api::scene::{
    Environment, Material, PointLight, SceneItem, SceneObject, Shape, Transform,
};
use livspeil_node_api::{CookContext, Scene};
use livspeil_ui_render::{GpuContext, RgbaImage};
use livspeil_world::{Gpu, Stage, StageError, Viewpoint};

/// One device at a time.
static GPU: Mutex<()> = Mutex::new(());

struct Device {
    instance: wgpu::Instance,
    adapter: wgpu::Adapter,
    context: GpuContext,
}

/// A device with `limits`, if there is real hardware to make one on.
fn device_with(limits: wgpu::Limits) -> Option<Device> {
    if std::env::var_os("CI").is_some() {
        eprintln!("SKIPPING GPU test on CI");
        return None;
    }
    let instance =
        wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle_from_env());
    let adapter = pollster::block_on(instance.request_adapter(&Default::default())).ok()?;
    let info = adapter.get_info();
    if info.device_type == wgpu::DeviceType::Cpu {
        eprintln!("SKIPPING GPU test: software adapter");
        return None;
    }
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        required_limits: limits,
        ..Default::default()
    }))
    .ok()?;
    Some(Device {
        instance,
        adapter,
        context: GpuContext {
            device,
            queue,
            adapter_info: info,
        },
    })
}

fn device() -> Option<Device> {
    device_with(Stage::limits())
}

impl Device {
    fn gpu(&self) -> Gpu<'_> {
        Gpu {
            instance: &self.instance,
            adapter: &self.adapter,
            device: &self.context.device,
            queue: &self.context.queue,
        }
    }

    fn stage(&self) -> Stage {
        Stage::new(&self.gpu()).expect("the engine starts")
    }

    /// Render until settled; the picture and how many calls it took.
    fn draw(&self, stage: &mut Stage, width: u32, height: u32) -> (RgbaImage, u32) {
        for calls in 1..2000 {
            let picture = stage.picture(width, height);
            if picture.settled {
                let image = self
                    .context
                    .read_texture(picture.view.texture(), width, height)
                    .expect("read back");
                return (image, calls);
            }
        }
        panic!("never settled");
    }
}

fn floor() -> SceneItem {
    SceneItem::Object(SceneObject {
        shape: Shape::Plane { size: [8.0, 8.0] },
        transform: Transform::default(),
        material: Material {
            color: [0.8, 0.0, 0.0, 1.0],
            roughness: 0.9,
            metallic: 0.0,
            emissive: [0.0; 4],
            emissive_strength: 0.0,
        },
    })
}

fn dark() -> SceneItem {
    SceneItem::Environment(Environment {
        background: [0.0, 0.0, 0.0, 1.0],
        ambient: [1.0, 0.0, 0.0, 1.0],
        ambient_strength: 0.0,
    })
}

fn red_lamp(x: f64) -> SceneItem {
    SceneItem::PointLight(PointLight {
        position: [x, 1.0, 0.0],
        color: [0.63, 0.25, 29.0, 1.0],
        power: 4000.0,
        range: 20.0,
    })
}

/// Straight down on the floor, x to the right.
fn above() -> Viewpoint {
    Viewpoint {
        eye: [0.0, 10.0, 0.0],
        target: [0.0, 0.0, 0.0],
        fov: 45.0,
    }
}

fn pixel(image: &RgbaImage, x: u32, y: u32) -> [u8; 4] {
    image.pixel(x, y).expect("inside")
}

#[test]
fn a_lamp_lights_its_side_in_its_color_and_pictures_are_drawn_only_when_needed() {
    let _one = GPU.lock().unwrap_or_else(PoisonError::into_inner);
    let Some(device) = device() else {
        return;
    };
    let mut stage = device.stage();
    stage.set_viewpoint(above());
    stage.set_scene(&Scene::new(vec![floor(), dark(), red_lamp(2.0)]).unwrap());
    let (image, calls) = device.draw(&mut stage, 256, 256);
    eprintln!("settled after {calls} calls");
    let (left, right) = (pixel(&image, 80, 128), pixel(&image, 176, 128));
    assert!(right[0] > left[0].saturating_add(30), "{left:?} {right:?}");
    assert!(right[0] > right[1].saturating_add(30), "red: {right:?}");
    assert_eq!(pixel(&image, 2, 2), [0, 0, 0, 255], "past the floor");

    // Nothing changed: nothing is drawn.
    let drawn = stage.frames();
    assert!(stage.picture(256, 256).settled);
    stage.set_viewpoint(above());
    stage.set_scene(&Scene::new(vec![floor(), dark(), red_lamp(2.0)]).unwrap());
    assert!(stage.picture(256, 256).settled);
    assert_eq!(stage.frames(), drawn);

    // The lamp moves to the other side.
    stage.set_scene(&Scene::new(vec![floor(), dark(), red_lamp(-2.0)]).unwrap());
    let (image, _) = device.draw(&mut stage, 256, 256);
    let (left, right) = (pixel(&image, 80, 128), pixel(&image, 176, 128));
    assert!(left[0] > right[0].saturating_add(30), "{left:?} {right:?}");

    // Another size is another picture, of the same scene.
    let (image, _) = device.draw(&mut stage, 320, 200);
    assert!(pixel(&image, 100, 100)[0] > pixel(&image, 220, 100)[0]);
    assert_eq!(stage.take_error(), None);
}

#[test]
fn a_device_with_too_little_is_refused_by_name() {
    let _one = GPU.lock().unwrap_or_else(PoisonError::into_inner);
    let Some(device) = device_with(wgpu::Limits::downlevel_defaults()) else {
        return;
    };
    let refused = Stage::new(&device.gpu()).map(|_| ());
    let Err(StageError::Limits(what)) = refused else {
        panic!("{refused:?}");
    };
    assert!(what.contains("max_"), "{what}");
}

/// The example room by day and by night, saved to look at:
/// `target/shots/lit-room-*.png`. Run on its own with
/// `cargo test -p livspeil-world --test render -- --ignored`.
#[test]
#[ignore = "writes pictures to look at"]
fn pictures_of_the_example_room() {
    use livspeil_doc::parse;
    use livspeil_graph::Cooker;

    let _one = GPU.lock().unwrap_or_else(PoisonError::into_inner);
    let device = device().expect("a GPU");
    let text = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../examples/lit-room.room/room.kdl"
    ))
    .unwrap();
    let mut registry = livspeil_node_api::NodeRegistry::new();
    livspeil_nodes_core::register_all(&mut registry).unwrap();
    let graph = parse(&text)
        .unwrap()
        .to_graph(std::sync::Arc::new(registry))
        .unwrap();
    let out = graph.find("scene").unwrap();
    let mut cooker = Cooker::new();
    let mut stage = device.stage();
    for (name, frame) in [
        ("morning", 0),
        ("noon", 150),
        ("evening", 330),
        ("night", 450),
    ] {
        cooker.set_clock(CookContext {
            frame,
            time: frame as f64 / 60.0,
            dt: 1.0 / 60.0,
        });
        let value = cooker.cook(&graph, out).unwrap()[0].clone();
        let scene = value.as_scene().unwrap();
        stage.set_scene(scene);
        stage.set_viewpoint(Viewpoint {
            eye: [4.0, 3.0, 5.0],
            target: [0.0, 0.5, 0.0],
            fov: 45.0,
        });
        let (image, _) = device.draw(&mut stage, 960, 640);
        let path = livspeil_ui_shot::shots_dir().join(format!("lit-room-{name}.png"));
        livspeil_ui_shot::write_png(&path, &image).unwrap();
        eprintln!("{}", path.display());
    }
}
