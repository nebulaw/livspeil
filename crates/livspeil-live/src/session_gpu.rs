// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Select the Vulkan device that actually drives the session's scanout.
//!
//! DMA-BUFs are device-owned resources. A session host must therefore match
//! the render node reported by Floor before importing its buffers; choosing a
//! default or merely high-performance adapter is unsafe on multi-GPU Linux.

use livspeil_gpu_interop::dmabuf_support;
use livspeil_ui_render::GpuContext;

/// A DMA-BUF-capable UI device matched to Floor's render node.
#[derive(Debug)]
pub struct SessionGpu {
    /// The selected rendering context.
    pub context: GpuContext,
    /// The selected adapter, used to advertise importable layouts.
    pub adapter: wgpu::Adapter,
    /// The adapter's identity, useful for diagnostics.
    pub adapter_info: wgpu::AdapterInfo,
    /// Keeps the wgpu instance alive for the adapter and device.
    instance: wgpu::Instance,
}

impl SessionGpu {
    /// Select and create a device for Floor's DRM render node.
    ///
    /// # Errors
    /// When Vulkan is unavailable, no adapter supports DMA-BUF external
    /// memory, or no adapter reports `render_node`.
    pub fn for_render_node(render_node: u64) -> Result<Self, String> {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends: wgpu::Backends::VULKAN,
            ..wgpu::InstanceDescriptor::new_without_display_handle()
        });
        let adapters = pollster::block_on(instance.enumerate_adapters(wgpu::Backends::VULKAN));
        let feature = wgpu::Features::VULKAN_EXTERNAL_MEMORY_DMA_BUF;
        let mut reasons = Vec::new();
        for adapter in adapters {
            let info = adapter.get_info();
            if !adapter.features().contains(feature) {
                reasons.push(format!("{} lacks DMA-BUF external memory", info.name));
                continue;
            }
            let context = match GpuContext::from_adapter(&adapter, feature) {
                Ok(context) => context,
                Err(error) => {
                    reasons.push(format!("{}: {error}", info.name));
                    continue;
                }
            };
            let Some(support) = dmabuf_support(&adapter, &context.device) else {
                reasons.push(format!("{} has no importable DMA-BUF layouts", info.name));
                continue;
            };
            if support.render_node != render_node {
                reasons.push(format!(
                    "{} is render node {}, wanted {}",
                    info.name, support.render_node, render_node
                ));
                continue;
            }
            return Ok(SessionGpu {
                context,
                adapter,
                adapter_info: info,
                instance,
            });
        }
        let detail = if reasons.is_empty() {
            "no Vulkan adapters were enumerated".to_owned()
        } else {
            reasons.join("; ")
        };
        Err(format!(
            "cannot find Vulkan device for render node {render_node}: {detail}"
        ))
    }

    /// The wgpu instance is intentionally kept alive for this device.
    #[must_use]
    pub fn instance(&self) -> &wgpu::Instance {
        &self.instance
    }

    /// The device as the host gives it to a picture source
    /// ([`livspeil_ui_host_winit::SurfaceSource::attach`]).
    #[must_use]
    pub fn surface_gpu(&self) -> livspeil_ui_host_winit::SurfaceGpu<'_> {
        livspeil_ui_host_winit::SurfaceGpu {
            instance: &self.instance,
            adapter: &self.adapter,
            device: &self.context.device,
            queue: &self.context.queue,
        }
    }
}
