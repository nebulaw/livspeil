// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The GPU pass that draws a window's parts into its texture.

use super::*;

/// The most layers one window's frame is composed of: the Floor's bound on
/// a surface tree (`MAX_SURFACE_TREE_NODES`), so the layer parameters a
/// client can make Live allocate stay bounded (1 MiB at 256-byte strides).
pub(super) const MAX_LAYERS: usize = 4096;

impl FrameComposer {
    pub(super) fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Self {
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("surface frame layer"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::NonFiltering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: true,
                        min_binding_size: Some(wgpu::BufferSize::new(48).expect("non-zero")),
                    },
                    count: None,
                },
            ],
        });
        let yuv_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("surface frame NV12 layer"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::NonFiltering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: true,
                        min_binding_size: Some(wgpu::BufferSize::new(48).expect("non-zero")),
                    },
                    count: None,
                },
            ],
        });
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("surface_compose.wgsl"),
            source: wgpu::ShaderSource::Wgsl(include_str!("surface_compose.wgsl").into()),
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("surface frame composer"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("surface frame composer"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: wgpu::TextureFormat::Bgra8Unorm,
                    blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });
        let yuv_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("surface_compose_nv12.wgsl"),
            source: wgpu::ShaderSource::Wgsl(include_str!("surface_compose_nv12.wgsl").into()),
        });
        let yuv_pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("surface frame NV12 composer"),
            bind_group_layouts: &[Some(&yuv_layout)],
            immediate_size: 0,
        });
        let yuv_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("surface frame NV12 composer"),
            layout: Some(&yuv_pipeline_layout),
            vertex: wgpu::VertexState {
                module: &yuv_shader,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &yuv_shader,
                entry_point: Some("fs_main"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: wgpu::TextureFormat::Bgra8Unorm,
                    blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("surface frame nearest"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Nearest,
            min_filter: wgpu::FilterMode::Nearest,
            mipmap_filter: wgpu::MipmapFilterMode::Nearest,
            ..Default::default()
        });
        let uniform_stride = 48u64.div_ceil(u64::from(
            device.limits().min_uniform_buffer_offset_alignment,
        )) * u64::from(device.limits().min_uniform_buffer_offset_alignment);
        let uniform_capacity = uniform_stride;
        let uniforms = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("surface frame layer parameters"),
            size: uniform_capacity,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Self {
            pipeline,
            layout,
            yuv_pipeline,
            yuv_layout,
            sampler,
            uniforms,
            uniform_stride,
            uniform_capacity,
            gpu_timer: GpuTimer::new(device, queue),
            last_gpu_time: None,
        }
    }

    /// Grow the layer parameters to `layers`, which a caller keeps at most
    /// [`MAX_LAYERS`]: the buffer stays below `MAX_LAYERS` strides.
    pub(super) fn ensure_uniform_capacity(&mut self, device: &wgpu::Device, layers: usize) {
        let needed = self.uniform_stride * u64::try_from(layers.max(1)).unwrap_or(u64::MAX);
        if needed <= self.uniform_capacity {
            return;
        }
        let capacity = needed.next_power_of_two();
        self.uniforms = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("surface frame layer parameters"),
            size: capacity,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        self.uniform_capacity = capacity;
    }

    pub(super) fn gpu_timing_supported(&self) -> bool {
        self.gpu_timer.is_some()
    }

    pub(super) fn render(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        target: &wgpu::Texture,
        layers: &[GpuLayer],
    ) -> Option<Duration> {
        self.ensure_uniform_capacity(device, layers.len());
        let target_view = target.create_view(&wgpu::TextureViewDescriptor::default());
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("surface frame composition"),
        });
        if let Some(timer) = &mut self.gpu_timer {
            timer.start(device, &mut encoder);
        }
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("surface frame composition"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &target_view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        for (index, layer) in layers.iter().enumerate() {
            let offset = self.uniform_stride * u64::try_from(index).unwrap_or(u64::MAX);
            let mut bytes = Vec::with_capacity(48);
            for value in layer.rect.into_iter().chain(layer.uv) {
                bytes.extend_from_slice(&value.to_ne_bytes());
            }
            bytes.extend_from_slice(&(if layer.opaque { 1.0f32 } else { 0.0 }).to_ne_bytes());
            bytes.extend_from_slice(&[0; 12]);
            queue.write_buffer(&self.uniforms, offset, &bytes);
            match &layer.source {
                LayerSource::Rgb(view) => {
                    pass.set_pipeline(&self.pipeline);
                    let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                        label: Some("surface frame RGB layer"),
                        layout: &self.layout,
                        entries: &[
                            wgpu::BindGroupEntry {
                                binding: 0,
                                resource: wgpu::BindingResource::TextureView(view),
                            },
                            wgpu::BindGroupEntry {
                                binding: 1,
                                resource: wgpu::BindingResource::Sampler(&self.sampler),
                            },
                            wgpu::BindGroupEntry {
                                binding: 2,
                                resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                                    buffer: &self.uniforms,
                                    offset: 0,
                                    size: Some(wgpu::BufferSize::new(48).expect("non-zero")),
                                }),
                            },
                        ],
                    });
                    pass.set_bind_group(
                        0,
                        &bind_group,
                        &[u32::try_from(offset).unwrap_or(u32::MAX)],
                    );
                }
                LayerSource::Nv12 { luma, chroma } => {
                    pass.set_pipeline(&self.yuv_pipeline);
                    let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                        label: Some("surface frame NV12 layer"),
                        layout: &self.yuv_layout,
                        entries: &[
                            wgpu::BindGroupEntry {
                                binding: 0,
                                resource: wgpu::BindingResource::TextureView(luma),
                            },
                            wgpu::BindGroupEntry {
                                binding: 1,
                                resource: wgpu::BindingResource::TextureView(chroma),
                            },
                            wgpu::BindGroupEntry {
                                binding: 2,
                                resource: wgpu::BindingResource::Sampler(&self.sampler),
                            },
                            wgpu::BindGroupEntry {
                                binding: 3,
                                resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                                    buffer: &self.uniforms,
                                    offset: 0,
                                    size: Some(wgpu::BufferSize::new(48).expect("non-zero")),
                                }),
                            },
                        ],
                    });
                    pass.set_bind_group(
                        0,
                        &bind_group,
                        &[u32::try_from(offset).unwrap_or(u32::MAX)],
                    );
                }
            }
            pass.draw(0..6, 0..1);
        }
        drop(pass);
        if let Some(timer) = &mut self.gpu_timer {
            timer.stop(&mut encoder);
        }
        queue.submit([encoder.finish()]);
        let Some(timer) = &mut self.gpu_timer else {
            return None;
        };
        timer.submitted();
        let latest = timer.latest();
        if latest == self.last_gpu_time {
            return None;
        }
        self.last_gpu_time = latest;
        latest
    }
}
