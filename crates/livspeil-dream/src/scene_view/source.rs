// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Drawing the picture of the room for the window.

use std::fmt;

use livspeil_ui_core::{App, Model};
use livspeil_ui_host_winit::{DeviceNeeds, SurfaceGpu, SurfaceRequest, SurfaceSource};
use livspeil_world::{Gpu, Stage};

use super::{SCENE_SURFACE, View3d};
use crate::canvas::Editor;

struct Handles {
    instance: wgpu::Instance,
    adapter: wgpu::Adapter,
    device: wgpu::Device,
    queue: wgpu::Queue,
}

/// Draws the scene view's pictures: give it to the host
/// ([`crate::app::Mounted::surfaces`]). The 3D engine starts when the first
/// picture is wanted.
pub struct SceneSource {
    editor: Model<Editor>,
    view: Model<View3d>,
    gpu: Option<Handles>,
    stage: Option<Stage>,
}

impl fmt::Debug for SceneSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SceneSource")
            .field("stage", &self.stage)
            .finish_non_exhaustive()
    }
}

impl SceneSource {
    pub(crate) fn new(editor: Model<Editor>, view: Model<View3d>) -> Self {
        SceneSource {
            editor,
            view,
            gpu: None,
            stage: None,
        }
    }
}

impl SurfaceSource for SceneSource {
    fn needs(&self) -> DeviceNeeds {
        DeviceNeeds {
            limits: Some(Stage::limits()),
            ..DeviceNeeds::default()
        }
    }

    fn attach(&mut self, gpu: &SurfaceGpu<'_>) {
        self.stage = None;
        self.gpu = Some(Handles {
            instance: gpu.instance.clone(),
            adapter: gpu.adapter.clone(),
            device: gpu.device.clone(),
            queue: gpu.queue.clone(),
        });
    }

    fn picture(&mut self, app: &mut App, request: SurfaceRequest) -> Option<wgpu::TextureView> {
        if request.id != SCENE_SURFACE.0 || self.view.read(app).problem().is_some() {
            return None;
        }
        let editor = self.editor.read(app);
        let room = editor.room();
        let scene = editor.session().scene()?.ok()?;
        if self.stage.is_none() {
            let gpu = self.gpu.as_ref()?;
            match Stage::new(&Gpu {
                instance: &gpu.instance,
                adapter: &gpu.adapter,
                device: &gpu.device,
                queue: &gpu.queue,
            }) {
                Ok(stage) => self.stage = Some(stage),
                Err(e) => {
                    log::warn!("{e}");
                    self.view.update(app, |v, cx| {
                        v.fail(e.to_string());
                        cx.notify();
                    });
                    return None;
                }
            }
        }
        let viewpoint = self.view.read(app).viewpoint(room, &scene);
        let stage = self.stage.as_mut()?;
        stage.set_scene(&scene);
        stage.set_viewpoint(viewpoint);
        let picture = stage.picture(request.width, request.height);
        if let Some(error) = stage.take_error() {
            // The engine hears every error of the device, the UI's too.
            log::error!("graphics: {error}");
        }
        if !picture.settled {
            app.request_frame();
        }
        Some(picture.view)
    }
}
