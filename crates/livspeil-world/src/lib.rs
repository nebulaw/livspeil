// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The picture of a room: a cooked [`Scene`] drawn by Bevy into a texture,
//! on a device the app already has (viewport spec; D71).
//!
//! This is the only crate that knows the engine, and none of its types leave:
//! give a [`Stage`] the scene, where to look from and a size, and take the
//! picture.
//!
//! Two things a host should know:
//!
//! - The device must have at least [`Stage::limits`].
//! - The engine takes over the device's uncaptured-error and device-lost
//!   callbacks. It then reports every error of the device here, the host's
//!   own included; nothing quits, and [`Stage::take_error`] says what
//!   happened.

use std::fmt;
use std::panic::{AssertUnwindSafe, catch_unwind};

use bevy::app::{App, PluginsState};
use bevy::camera::{
    Camera, Camera3d, ClearColorConfig, Exposure, ManualTextureViewHandle, PerspectiveProjection,
    Projection, RenderTarget,
};
use bevy::ecs::entity::Entity;
use bevy::ecs::resource::Resource;
use bevy::math::{UVec2, Vec3};
use bevy::prelude::{DefaultPlugins, PluginGroup, default};
use bevy::render::error_handler::{RenderErrorHandler, RenderErrorPolicy};
use bevy::render::pipelined_rendering::PipelinedRenderingPlugin;
use bevy::render::render_resource::PipelineCache;
use bevy::render::renderer::{
    RenderAdapter, RenderAdapterInfo, RenderDevice, RenderInstance, RenderQueue,
};
use bevy::render::settings::RenderCreation;
use bevy::render::texture::{ManualTextureView, ManualTextureViews};
use bevy::render::{RenderApp, RenderPlugin};
use bevy::transform::components::Transform;
use bevy::window::{ExitCondition, WindowPlugin};
use livspeil_node_api::Scene;

mod sync;

use sync::Synced;

const TARGET: ManualTextureViewHandle = ManualTextureViewHandle(1);
const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;
/// The exposure (EV100) rooms are looked at with.
const EXPOSURE: f32 = 8.0;
/// Frames drawn after a change, for what the engine takes a frame to pick
/// up.
const FOLLOWING: u32 = 2;
/// A picture still not settled after this many frames is left as it is.
const PATIENCE: u32 = 600;

/// The GPU to draw on. The handles are cheap to clone.
#[derive(Debug, Clone, Copy)]
pub struct Gpu<'a> {
    /// The instance.
    pub instance: &'a wgpu::Instance,
    /// The adapter of the device.
    pub adapter: &'a wgpu::Adapter,
    /// The device.
    pub device: &'a wgpu::Device,
    /// Its queue.
    pub queue: &'a wgpu::Queue,
}

/// Where the room is seen from.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Viewpoint {
    /// The eye.
    pub eye: [f64; 3],
    /// What it looks at.
    pub target: [f64; 3],
    /// Vertical field of view in degrees.
    pub fov: f64,
}

impl Default for Viewpoint {
    fn default() -> Self {
        Viewpoint {
            eye: [4.0, 3.0, 6.0],
            target: [0.0, 0.5, 0.0],
            fov: 45.0,
        }
    }
}

/// Why there can be no picture.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StageError {
    /// The device lacks something the engine needs.
    Limits(String),
    /// The engine did not start.
    Start(String),
}

impl fmt::Display for StageError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            StageError::Limits(what) => {
                write!(f, "this graphics device cannot draw 3D: {what}")
            }
            StageError::Start(why) => write!(f, "the 3D engine did not start: {why}"),
        }
    }
}

impl std::error::Error for StageError {}

/// A picture of the room.
#[derive(Debug)]
pub struct Picture {
    /// `Rgba8Unorm` over gamma-encoded sRGB, opaque; the same view until the
    /// size changes.
    pub view: wgpu::TextureView,
    /// Whether this is the whole picture. While shaders are still being
    /// made it is not: render again.
    pub settled: bool,
}

#[derive(Resource, Default)]
struct LastError(Option<String>);

struct Target {
    size: (u32, u32),
    view: wgpu::TextureView,
}

/// The engine, a scene in it and the texture it draws into.
pub struct Stage {
    app: App,
    device: wgpu::Device,
    camera: Entity,
    synced: Synced,
    scene: Scene,
    viewpoint: Viewpoint,
    target: Option<Target>,
    /// Frames still owed since the last change.
    following: u32,
    /// Frames drawn since the last change.
    since_change: u32,
    frames: u64,
}

impl fmt::Debug for Stage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Stage")
            .field("items", &self.scene.len())
            .field("viewpoint", &self.viewpoint)
            .field("frames", &self.frames)
            .finish_non_exhaustive()
    }
}

fn engine(gpu: &Gpu<'_>) -> App {
    let creation = RenderCreation::manual(
        RenderDevice::from(gpu.device.clone()),
        RenderQueue::new(gpu.queue.clone()),
        RenderAdapterInfo::new(gpu.adapter.get_info()),
        RenderAdapter::new(gpu.adapter.clone()),
        RenderInstance::new(gpu.instance.clone()),
    );
    let mut app = App::new();
    app.add_plugins(
        DefaultPlugins
            .set(WindowPlugin {
                primary_window: None,
                exit_condition: ExitCondition::DontExit,
                ..default()
            })
            .set(RenderPlugin {
                render_creation: creation,
                synchronous_pipeline_compilation: true,
                ..default()
            })
            // One call draws one frame, on the caller's thread.
            .disable::<PipelinedRenderingPlugin>()
            // Logging is the app's.
            .disable::<bevy::log::LogPlugin>(),
    );
    app.init_resource::<LastError>();
    // The default quits on any error of the device, the host's included.
    app.insert_resource(RenderErrorHandler(|error, main_world, _| {
        main_world.resource_mut::<LastError>().0 = Some(error.description.clone());
        RenderErrorPolicy::Ignore
    }));
    while app.plugins_state() == PluginsState::Adding {
        std::thread::yield_now();
    }
    app.finish();
    app.cleanup();
    app
}

impl Stage {
    /// The least a device must have; ask for these when making it.
    #[must_use]
    pub fn limits() -> wgpu::Limits {
        wgpu::Limits::default()
    }

    /// Start the engine on `gpu`.
    ///
    /// # Errors
    /// [`StageError`] if the device cannot run it.
    pub fn new(gpu: &Gpu<'_>) -> Result<Stage, StageError> {
        let mut lacking = None;
        Stage::limits().check_limits_with_fail_fn(
            &gpu.device.limits(),
            true,
            |name, needed, has| {
                lacking = Some(format!("{name} is {has}, and {needed} is needed"));
            },
        );
        if let Some(lacking) = lacking {
            return Err(StageError::Limits(lacking));
        }
        // The engine panics on what it cannot work with; the app must not.
        let mut app = catch_unwind(AssertUnwindSafe(|| engine(gpu))).map_err(|panic| {
            let why = panic
                .downcast_ref::<String>()
                .map(String::as_str)
                .or_else(|| panic.downcast_ref::<&str>().copied())
                .unwrap_or("it gave no reason");
            StageError::Start(why.to_owned())
        })?;
        let camera = app
            .world_mut()
            .spawn((
                Camera3d::default(),
                Camera::default(),
                RenderTarget::TextureView(TARGET),
                Exposure { ev100: EXPOSURE },
            ))
            .id();
        let mut stage = Stage {
            app,
            device: gpu.device.clone(),
            camera,
            synced: Synced::new(),
            scene: Scene::default(),
            viewpoint: Viewpoint::default(),
            target: None,
            following: FOLLOWING,
            since_change: 0,
            frames: 0,
        };
        stage.synced.apply(stage.app.world_mut(), &Scene::default());
        stage.look();
        stage.clear_color();
        Ok(stage)
    }

    fn changed(&mut self) {
        self.following = FOLLOWING;
        self.since_change = 0;
    }

    /// Show `scene`. Its camera items are not followed: see
    /// [`Stage::set_viewpoint`].
    pub fn set_scene(&mut self, scene: &Scene) {
        if self.scene == *scene {
            return;
        }
        self.scene = scene.clone();
        self.synced.apply(self.app.world_mut(), scene);
        self.clear_color();
        self.changed();
    }

    /// Look from `viewpoint`.
    pub fn set_viewpoint(&mut self, viewpoint: Viewpoint) {
        if self.viewpoint == viewpoint {
            return;
        }
        self.viewpoint = viewpoint;
        self.look();
        self.changed();
    }

    fn clear_color(&mut self) {
        let color = self.synced.background();
        if let Some(mut camera) = self.app.world_mut().get_mut::<Camera>(self.camera) {
            camera.clear_color = ClearColorConfig::Custom(color);
        }
    }

    #[allow(clippy::cast_possible_truncation)]
    fn look(&mut self) {
        let v = self.viewpoint;
        let (eye, target) = (sync::vec3(v.eye), sync::vec3(v.target));
        // Straight up or down, north is up.
        let up = if (target - eye).normalize_or_zero().y.abs() > 0.999 {
            Vec3::NEG_Z
        } else {
            Vec3::Y
        };
        self.app.world_mut().entity_mut(self.camera).insert((
            Transform::from_translation(eye).looking_at(target, up),
            Projection::Perspective(PerspectiveProjection {
                fov: (v.fov as f32).to_radians(),
                ..default()
            }),
        ));
    }

    fn resize(&mut self, width: u32, height: u32) {
        let texture = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("stage"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[wgpu::TextureFormat::Rgba8Unorm],
        });
        let drawn = texture.create_view(&wgpu::TextureViewDescriptor::default());
        self.app
            .world_mut()
            .resource_mut::<ManualTextureViews>()
            .insert(
                TARGET,
                ManualTextureView {
                    texture_view: drawn.into(),
                    size: UVec2::new(width, height),
                    view_format: FORMAT,
                },
            );
        // The host composites the encoded values: it reads them raw.
        let view = texture.create_view(&wgpu::TextureViewDescriptor {
            format: Some(wgpu::TextureFormat::Rgba8Unorm),
            ..wgpu::TextureViewDescriptor::default()
        });
        self.target = Some(Target {
            size: (width, height),
            view,
        });
        self.changed();
    }

    /// Shaders not made yet.
    fn waiting(&self) -> bool {
        self.app
            .get_sub_app(RenderApp)
            .and_then(|render| render.world().get_resource::<PipelineCache>())
            .is_some_and(|cache| cache.waiting_pipelines().next().is_some())
    }

    /// The picture `width` by `height` pixels, drawn now if the scene, the
    /// viewpoint or the size changed, or if it was not settled. The work is
    /// submitted before this returns.
    pub fn picture(&mut self, width: u32, height: u32) -> Picture {
        let size = (width.max(1), height.max(1));
        if self.target.as_ref().is_none_or(|t| t.size != size) {
            self.resize(size.0, size.1);
        }
        if !self.is_settled() {
            self.app.update();
            self.frames += 1;
            self.since_change += 1;
            self.following = self.following.saturating_sub(1);
        }
        let settled = self.is_settled();
        let Some(target) = &self.target else {
            unreachable!("resized above");
        };
        Picture {
            view: target.view.clone(),
            settled,
        }
    }

    fn is_settled(&self) -> bool {
        self.since_change >= PATIENCE || (self.following == 0 && !self.waiting())
    }

    /// How many frames the engine has drawn.
    #[must_use]
    pub fn frames(&self) -> u64 {
        self.frames
    }

    /// The last error of the device since this was last asked, the host's
    /// own errors included.
    pub fn take_error(&mut self) -> Option<String> {
        self.app.world_mut().resource_mut::<LastError>().0.take()
    }
}
