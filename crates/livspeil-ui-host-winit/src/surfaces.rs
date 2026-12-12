// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: MPL-2.0

//! Pictures something other than the UI draws, shown by elements
//! ([`Element::surface`](livspeil_ui_core::Element::surface)): a 3D view,
//! a video.
//!
//! A [`SurfaceSource`] renders them on the host's own device, so a picture
//! is never copied. While drawing a frame the host asks it for each surface
//! the frame shows, at the size in physical pixels it appears; a surface
//! out of view is not asked for. A picture that changes while the UI does
//! not needs a frame asked for
//! ([`App::request_frame`](livspeil_ui_core::App::request_frame)).

use livspeil_ui_core::App;
use livspeil_ui_render::{GPU_TIMER_FEATURES, SurfaceRequest, SurfaceTexture};

/// The host's GPU, for a source to make its own resources on. The handles
/// are cheap to clone.
#[derive(Debug, Clone, Copy)]
pub struct SurfaceGpu<'a> {
    /// The instance the window's surface was made with.
    pub instance: &'a wgpu::Instance,
    /// The adapter chosen for the window.
    pub adapter: &'a wgpu::Adapter,
    /// The device the UI draws with. The host owns its error handling.
    pub device: &'a wgpu::Device,
    /// Its queue.
    pub queue: &'a wgpu::Queue,
}

/// What a source needs of the device beyond what the UI does. The host asks
/// for as much of it as the adapter has, so a source checks the device it
/// is given and draws nothing if that is not enough.
#[derive(Debug, Clone, Default)]
pub struct DeviceNeeds {
    /// Features wanted. Experimental ones are never requested.
    pub features: wgpu::Features,
    /// Limits wanted at least; `None` for the UI's own.
    pub limits: Option<wgpu::Limits>,
}

/// Draws the pictures of surfaces.
pub trait SurfaceSource {
    /// Asked once, before the device is made.
    fn needs(&self) -> DeviceNeeds {
        DeviceNeeds::default()
    }

    /// A device was made. Whatever was made on an earlier one is gone.
    fn attach(&mut self, gpu: &SurfaceGpu<'_>);

    /// Begin the host GPU frame. Sources use this to acquire external images
    /// before their views are handed to the scene renderer.
    fn begin_frame(&mut self) {}

    /// Finish the host GPU frame. Sources use this to release external images
    /// after the scene renderer has submitted all reads from their views.
    fn end_frame(&mut self) {}

    /// The host presented a frame of `scene` to its window: the refresh of
    /// the surfaces it shows. Hosts call this once per frame presented.
    fn presented(&mut self, scene: &livspeil_ui_core::Scene) {
        let _ = scene;
    }

    /// Reclaim resources for surfaces that disappeared even when no visible
    /// surface is rendered in this frame. Hosts call this once per frame.
    fn maintain(&mut self) {}

    /// The picture of `request`, rendered now if it is out of date, or
    /// `None` to leave the placeholder. Submit its work on the queue before
    /// returning. The view is as
    /// [`Renderer::set_surfaces`](livspeil_ui_render::Renderer::set_surfaces)
    /// requires; return the same one while the picture's texture is the
    /// same. A picture not complete yet asks for another frame
    /// ([`App::request_frame`]); what changes the app here shows from the
    /// next frame.
    fn picture(&mut self, app: &mut App, request: SurfaceRequest) -> Option<SurfaceTexture>;
}

/// The features and limits to request: the UI's, and what a source needs as
/// far as the adapter has it, so that asking never fails for wanting more.
pub(crate) fn device_request(
    adapter_features: wgpu::Features,
    adapter_limits: &wgpu::Limits,
    needs: &DeviceNeeds,
) -> (wgpu::Features, wgpu::Limits) {
    let wanted = needs.features - wgpu::Features::all_experimental_mask();
    let features = adapter_features & (GPU_TIMER_FEATURES | wanted);
    let ui = wgpu::Limits::downlevel_defaults().using_resolution(adapter_limits.clone());
    let limits = match &needs.limits {
        None => ui,
        Some(wanted) => ui
            .or_better_values_from(wanted)
            .or_worse_values_from(adapter_limits),
    };
    (features, limits)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn without_a_source_the_ui_asks_for_little() {
        let adapter = wgpu::Limits::default();
        let (features, limits) =
            device_request(wgpu::Features::all(), &adapter, &DeviceNeeds::default());
        assert_eq!(features, GPU_TIMER_FEATURES);
        assert_eq!(
            limits.max_storage_textures_per_shader_stage,
            wgpu::Limits::downlevel_defaults().max_storage_textures_per_shader_stage
        );
    }

    #[test]
    fn needs_are_met_as_far_as_the_adapter_goes() {
        let wanted = wgpu::Limits::default();
        let adapter = wgpu::Limits {
            max_color_attachments: 4,
            ..wgpu::Limits::default()
        };
        let needs = DeviceNeeds {
            features: wgpu::Features::all(),
            limits: Some(wanted.clone()),
        };
        let has = wgpu::Features::TEXTURE_COMPRESSION_BC;
        let (features, limits) = device_request(has, &adapter, &needs);
        assert_eq!(features, has);
        // What was wanted, except where the adapter has less.
        assert_eq!(
            limits.max_storage_textures_per_shader_stage,
            wanted.max_storage_textures_per_shader_stage
        );
        assert_eq!(limits.max_color_attachments, 4);

        let (features, _) = device_request(wgpu::Features::all(), &adapter, &needs);
        assert!(!features.intersects(wgpu::Features::all_experimental_mask()));
    }
}
