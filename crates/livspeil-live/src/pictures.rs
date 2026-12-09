// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The pictures of Wayland windows, from the Floor to the screen (D90).
//!
//! Two kinds arrive. A shared-memory picture ([`Picture`]) is lent whole
//! by the Floor: only its changed part is uploaded into the window's
//! texture, and it goes back with "frame done". A GPU buffer
//! ([`GpuBuffer`], a DMA-BUF) is imported once per buffer through
//! `livspeil-gpu-interop` and shown with no copy; when a complete surface
//! frame retains it, the part is snapshotted into compositor-owned storage
//! before the client may reuse the buffer. When the window geometry cuts it
//! (a client drawing its own shadows), the part shown is copied on the GPU.
//! Each commit of a GPU buffer goes back to its client
//! ([`ToFloor::Release`], with the last commit of it the window is done
//! with) once nothing shows it and the GPU work submitted so far is done.
//!
//! [`Store`] is what the Floor's messages fill, on the UI thread;
//! [`Pictures`] is the host's [`SurfaceSource`], which uploads, imports and
//! answers each frame.
//!
//! On the seat a window's GPU buffer can also go to the screen as it is
//! (direct scanout, [`Pictures::scanout`]): then the screen holds it too,
//! and a commit of it goes back to its client only once the screen let
//! go of it ([`Pictures::off_screen`]) as well.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use livspeil_desk::SurfaceId;
use livspeil_floor::{
    DmabufLayout,
    server::{
        Area, DmabufPlane, FloorSender, GpuBuffer, Picture, SurfaceContent, SurfaceFrame,
        SurfaceLayout, SurfacePartId, ToFloor, WindowId,
    },
};
use livspeil_gpu_interop::{
    Dmabuf, ExternalSampledUse, ImportedFormat, NV12, Nv12Dmabuf, SyncError, acquire_sampled,
    dmabuf_support, import, import_nv12, release_sampled,
};
use livspeil_ui_core::App;
use livspeil_ui_host_winit::wgpu;
use livspeil_ui_host_winit::{
    DeviceNeeds, SurfaceGpu, SurfaceRequest, SurfaceSource, SurfaceTexture,
};
use livspeil_ui_render::GpuTimer;

use crate::launcher::bounded_log_text;
use crate::nested::{Children, LaunchGate};

struct FrameComposer {
    pipeline: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    yuv_pipeline: wgpu::RenderPipeline,
    yuv_layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    uniforms: wgpu::Buffer,
    uniform_stride: u64,
    uniform_capacity: u64,
    gpu_timer: Option<GpuTimer>,
    last_gpu_time: Option<Duration>,
}

struct GpuLayer {
    source: LayerSource,
    rect: [f32; 4],
    uv: [f32; 4],
    opaque: bool,
}

#[derive(Clone)]
enum LayerSource {
    Rgb(wgpu::TextureView),
    Nv12 {
        luma: wgpu::TextureView,
        chroma: wgpu::TextureView,
    },
}

impl FrameComposer {
    fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Self {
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

    fn ensure_uniform_capacity(&mut self, device: &wgpu::Device, layers: usize) {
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

    fn gpu_timing_supported(&self) -> bool {
        self.gpu_timer.is_some()
    }

    fn render(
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

/// How many pictures and GPU buffers went through a [`Store`] since it
/// was made, to read (probes and tests); counting changes nothing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    /// Shared-memory pictures that arrived.
    pub pictures: u64,
    /// GPU buffers committed (each commit, a buffer committed again too).
    pub gpu_buffers: u64,
    /// GPU buffers that came with their plane: each buffer the first time
    /// it is sent, and again after a resend.
    pub gpu_planes: u64,
    /// Release operations sent ([`ToFloor::Release`]). One operation gives
    /// back the requested commit and all earlier commits of that buffer for
    /// the window, so this is intentionally not a per-commit counter.
    pub released: u64,
    /// GPU buffers that could not be imported.
    pub refused: u64,
    /// Complete surface frames successfully composed through the GPU path.
    pub gpu_compositions: u64,
    /// Complete surface frames successfully composed through the SHM path.
    pub shm_compositions: u64,
    /// Complete surface frames whose composition failed.
    pub composition_failures: u64,
    /// Host frames that got no picture for a window that had one, by
    /// reason: the host draws the placeholder there.
    pub withheld: WithheldCounts,
    /// Complete surface frames submitted for composition with at least one
    /// newly supplied surface part. Keep-only control frames are excluded.
    pub changed_surface_frames: u64,
    /// Newly supplied parts carried by frames submitted for composition.
    /// This counts work opportunities, not unique surface identities.
    pub changed_surface_parts: u64,
    /// Nanoseconds spent submitting GPU compositions to the compositor
    /// queue. This measures CPU submission time, not GPU execution time.
    pub gpu_composition_cpu_ns: u64,
    /// Nanoseconds spent executing GPU composition command buffers, when
    /// optional timestamp queries are supported by the device.
    pub gpu_composition_gpu_ns: u64,
    /// Whether GPU timestamp queries are available for composition timing.
    pub gpu_timing_supported: bool,
    /// Nanoseconds spent composing SHM frames on the CPU.
    pub shm_composition_cpu_ns: u64,
    /// Bytes uploaded from client shared memory into GPU textures.
    pub shm_upload_bytes: u64,
    /// Bytes copied from imported DMA-BUFs into compositor-owned snapshots.
    pub gpu_snapshot_bytes: u64,
    /// Bytes currently occupied by retained window and surface-part textures.
    pub resident_texture_bytes: u64,
    /// Highest retained texture storage observed since the store was made.
    pub peak_resident_texture_bytes: u64,
}

/// The pictures of Wayland windows lent by the Floor, until the host
/// draws them and gives them back.
#[derive(Debug)]
pub struct Store {
    floor: FloorSender,
    /// Whether this host owns an XWayland capability.
    xwayland: bool,
    /// Releases queued native launches after the picture source is ready.
    ready_gate: Option<LaunchGate>,
    /// What went through, to read ([`Store::counts`]); the releases are
    /// shared with GPU callbacks.
    counts: Counts,
    released: Arc<AtomicU64>,
    /// Pictures not uploaded yet.
    fresh: HashMap<WindowId, Picture>,
    /// Windows that have had a picture.
    known: HashSet<WindowId>,
    /// The latest Floor content generation known for each window. This is
    /// the token echoed when the corresponding content reaches a physical
    /// output submission.
    generations: HashMap<WindowId, u64>,
    /// Windows gone since the source last looked.
    gone: Vec<WindowId>,
    /// The logical size of each window's latest picture.
    sizes: HashMap<WindowId, (u32, u32)>,
    /// The desktop's surface of each window.
    surfaces: HashMap<WindowId, SurfaceId>,
    /// GPU buffers to show, by window, not drawn yet.
    gpu: HashMap<WindowId, GpuBuffer>,
    /// Multi-part frames waiting for renderer migration. They remain owned
    /// until the window is queried, then are returned intact.
    frames: HashMap<WindowId, SurfaceFrame>,
    /// Windows whose latest protocol state is represented by a complete
    /// surface-tree frame rather than the legacy root-only path.
    tree_windows: HashSet<WindowId>,
    /// Last composed SHM content for parts that may be kept by a later frame.
    frame_parts: HashMap<WindowId, HashMap<SurfacePartId, Picture>>,
    /// Last layout metadata used to invalidate moved or removed parts.
    frame_layouts: HashMap<WindowId, HashMap<SurfacePartId, PartLayout>>,
    /// Planes of GPU buffers not imported yet, by buffer number.
    planes: HashMap<u64, Vec<DmabufPlane>>,
    /// The GPU buffer each window shows as it is (not copied): its
    /// number and the last commit of it the window holds.
    pub(crate) showing: HashMap<WindowId, (u64, u64)>,
    /// The queue of Live's GPU, once known: releases wait for the work
    /// submitted to it, in order.
    queue: Option<wgpu::Queue>,
    /// GPU buffers their clients destroyed since the source last looked.
    forgotten: Vec<u64>,
    /// Clients to start once the source knows what the GPU imports: the
    /// commands, the socket, and where they are kept.
    start: Option<(Vec<String>, String, Children)>,
}

impl Store {
    pub(crate) fn with_xwayland(floor: FloorSender, xwayland: bool) -> Self {
        Store {
            floor,
            xwayland,
            ready_gate: None,
            counts: Counts::default(),
            released: Arc::new(AtomicU64::new(0)),
            fresh: HashMap::new(),
            known: HashSet::new(),
            generations: HashMap::new(),
            gone: Vec::new(),
            sizes: HashMap::new(),
            surfaces: HashMap::new(),
            gpu: HashMap::new(),
            frames: HashMap::new(),
            tree_windows: HashSet::new(),
            frame_parts: HashMap::new(),
            frame_layouts: HashMap::new(),
            planes: HashMap::new(),
            showing: HashMap::new(),
            queue: None,
            forgotten: Vec::new(),
            start: None,
        }
    }

    /// Keep GPU `buffer` to show in `window` (its plane until it is
    /// imported). A buffer it replaces before any frame drew it goes back
    /// to its client at once. Returns whether the logical size changed.
    pub(crate) fn set_gpu(
        &mut self,
        window: WindowId,
        generation: u64,
        mut buffer: GpuBuffer,
    ) -> bool {
        self.return_pending_frame(window);
        self.known.insert(window);
        self.generations.insert(window, generation);
        self.counts.gpu_buffers += 1;
        if let Some(planes) = buffer.planes.take() {
            self.counts.gpu_planes = self
                .counts
                .gpu_planes
                .saturating_add(u64::try_from(planes.len()).unwrap_or(u64::MAX));
            self.planes.insert(buffer.id, planes);
        }
        if let Some(picture) = self.fresh.remove(&window) {
            // A shared-memory picture not drawn: it goes back unused.
            self.shown(window, Some(picture));
        }
        let size = buffer.logical;
        let id = buffer.id;
        if let Some(older) = self.gpu.insert(window, buffer)
            && older.id != id
        {
            // (The same buffer committed again holds it for both.)
            self.let_go(window, &older);
        }
        self.sizes.insert(window, size) != Some(size)
    }

    /// GPU `buffer`, waiting for `window`, will not be drawn: give its
    /// commit back, or, when the window shows the same buffer, let that
    /// showing hold it for this commit too (given back together).
    fn let_go(&mut self, window: WindowId, buffer: &GpuBuffer) {
        match self.showing.get_mut(&window) {
            Some((id, commit)) if *id == buffer.id => *commit = (*commit).max(buffer.commit),
            _ => self.release(buffer.id, buffer.commit),
        }
    }

    /// Take the GPU buffer waiting for `window`.
    pub(crate) fn take_gpu(&mut self, window: WindowId) -> Option<GpuBuffer> {
        self.gpu.remove(&window)
    }

    /// Return all content waiting at the Floor/Live boundary without
    /// presenting it. This is used for a physical-session pause: clients stay
    /// connected, but a paused output must not accumulate a retained frame or
    /// DMA-BUF lease while the host cannot render.
    pub(crate) fn discard_pending(&mut self, window: WindowId) {
        if let Some(frame) = self.frames.remove(&window) {
            for part in &frame.parts {
                if let SurfaceContent::Buffer(buffer) = &part.content {
                    self.planes.remove(&buffer.id);
                }
            }
            self.send(ToFloor::SurfaceFrameDone { window, frame });
        }
        if let Some(picture) = self.fresh.remove(&window) {
            self.shown(window, Some(picture));
        }
        if let Some(buffer) = self.gpu.remove(&window) {
            self.planes.remove(&buffer.id);
            self.let_go(window, &buffer);
        }
    }

    /// Drain every pending client submission while the physical session is
    /// paused. Retained compositor textures remain valid and are refreshed by
    /// `resend_all` after resume.
    pub(crate) fn discard_all_pending(&mut self) {
        let mut windows: Vec<_> = self
            .fresh
            .keys()
            .chain(self.gpu.keys())
            .chain(self.frames.keys())
            .copied()
            .collect();
        windows.sort_unstable();
        windows.dedup();
        for window in windows {
            self.discard_pending(window);
        }
    }

    /// The number of the GPU buffer waiting for `window`, if one is.
    #[must_use]
    pub fn gpu_waiting(&self, window: WindowId) -> Option<u64> {
        self.gpu.get(&window).map(|b| b.id)
    }

    /// The GPU buffer `window` shows as it is, if it does (not a copy).
    #[must_use]
    pub fn shows_gpu(&self, window: WindowId) -> Option<u64> {
        self.showing.get(&window).map(|&(id, _)| id)
    }

    /// Take the plane of GPU buffer `id`, to import it.
    pub(crate) fn take_planes(&mut self, id: u64) -> Option<Vec<DmabufPlane>> {
        self.planes.remove(&id)
    }

    /// The client destroyed GPU buffer `id`.
    pub(crate) fn forget(&mut self, id: u64) {
        self.planes.remove(&id);
        self.forgotten.push(id);
    }

    fn take_forgotten(&mut self) -> Vec<u64> {
        std::mem::take(&mut self.forgotten)
    }

    /// Start `commands` as clients of `socket` once the source knows
    /// what the GPU imports (so they see `linux-dmabuf-v1` from the
    /// start), keeping them in `children`.
    pub(crate) fn start_when_ready(
        &mut self,
        commands: Vec<String>,
        socket: String,
        children: Children,
    ) {
        self.start = Some((commands, socket, children));
    }

    /// Complete startup after the Floor has either started XWayland or
    /// reported that it is unavailable. The result is deliberately
    /// optional: Wayland-only clients should still start when XWayland is
    /// not installed or cannot acquire a display.
    pub(crate) fn xwayland_ready(&mut self, display: Option<u32>) {
        if let Some((commands, socket, mut children)) = self.start.take() {
            for cmd in commands {
                if let Err(e) = children.spawn_with_display(&cmd, &socket, display) {
                    tracing::warn!(command = %bounded_log_text(&cmd), error = %e, "cannot start client");
                }
            }
        }
        if let Some(gate) = &self.ready_gate {
            gate.resolve(display);
        }
    }

    pub(crate) fn set_ready_gate(&mut self, gate: LaunchGate) {
        self.ready_gate = Some(gate);
    }

    /// Send `message` to the Floor.
    fn send(&self, message: ToFloor) {
        self.floor.send(message);
    }

    /// Give commit `upto` of GPU buffer `id` (and the earlier ones of
    /// the same window) back to its client, once the GPU work submitted
    /// so far is done (at once without a GPU). Releases go in the order
    /// asked, so one cannot overtake an earlier one still waiting for
    /// the GPU.
    fn release(&self, id: u64, upto: u64) {
        let message = ToFloor::Release { id, upto };
        match &self.queue {
            Some(queue) => {
                let (floor, released) = (self.floor.clone(), self.released.clone());
                queue.on_submitted_work_done(move || {
                    released.fetch_add(1, Ordering::Relaxed);
                    floor.send(message);
                });
            }
            None => {
                self.released.fetch_add(1, Ordering::Relaxed);
                self.floor.send(message);
            }
        }
    }

    /// How many pictures and GPU buffers went through so far.
    #[must_use]
    pub fn counts(&self) -> Counts {
        Counts {
            released: self.released.load(Ordering::Relaxed),
            ..self.counts
        }
    }

    /// Keep `picture` for `window`. Returns whether its logical size
    /// changed.
    pub(crate) fn set(&mut self, window: WindowId, generation: u64, mut picture: Picture) -> bool {
        self.return_pending_frame(window);
        self.known.insert(window);
        self.generations.insert(window, generation);
        self.counts.pictures += 1;
        let size = picture.logical;
        if let Some(older) = self.fresh.remove(&window) {
            // Not drawn yet: what it changed is still to upload.
            picture.changed = picture.changed.union(older.changed);
        }
        if let Some(buffer) = self.gpu.remove(&window) {
            self.let_go(window, &buffer);
        }
        self.fresh.insert(window, picture);
        self.sizes.insert(window, size) != Some(size)
    }

    /// Keep a complete surface-tree frame and report changes to its logical
    /// root size, just as the single-picture and single-buffer paths do.
    pub(crate) fn set_frame(&mut self, window: WindowId, mut frame: SurfaceFrame) -> bool {
        if let Err(error) = frame.validate() {
            tracing::warn!(
                window = window.0,
                generation = frame.generation,
                error = ?error,
                "rejecting invalid surface frame and returning ownership"
            );
            self.send(ToFloor::SurfaceFrameDone { window, frame });
            return false;
        }
        let keep_only = frame.is_root_only()
            && matches!(
                frame.parts.first().map(|part| &part.content),
                Some(SurfaceContent::Keep)
            );
        if keep_only {
            self.generations.insert(window, frame.generation);
            let layout = frame.parts[0].layout;
            self.tree_windows.remove(&window);
            self.frame_parts.remove(&window);
            self.frame_layouts.remove(&window);
            self.return_pending_frame(window);
            self.known.insert(window);
            let resized = self.sizes.insert(window, layout.logical) != Some(layout.logical);
            if let Some(picture) = self.fresh.get_mut(&window) {
                picture.logical = layout.logical;
                picture.opaque = layout.opaque;
            }
            if let Some(buffer) = self.gpu.get_mut(&window) {
                buffer.crop = layout.crop;
                buffer.logical = layout.logical;
                buffer.opaque = layout.opaque;
            }
            self.frames.insert(window, frame);
            return resized;
        }
        if !frame.is_root_only() {
            self.known.insert(window);
            self.generations.insert(window, frame.generation);
            self.tree_windows.insert(window);
            let resized = match frame.parts.iter().find(|part| part.id == frame.root) {
                Some(part) => match &part.content {
                    SurfaceContent::Picture(picture) => {
                        self.sizes.insert(window, picture.logical) != Some(picture.logical)
                    }
                    SurfaceContent::Buffer(buffer) => {
                        self.sizes.insert(window, buffer.logical) != Some(buffer.logical)
                    }
                    SurfaceContent::Keep => {
                        self.sizes.insert(window, part.layout.logical) != Some(part.layout.logical)
                    }
                },
                None => false,
            };
            self.stash_frame_planes(&mut frame);
            if let Some(mut previous) = self.frames.remove(&window) {
                preserve_frame_dependencies(&mut previous, &mut frame);
                self.send(ToFloor::SurfaceFrameDone {
                    window,
                    frame: previous,
                });
            }
            self.frames.insert(window, frame);
            return resized;
        }
        self.tree_windows.remove(&window);
        self.frame_parts.remove(&window);
        self.frame_layouts.remove(&window);
        self.return_pending_frame(window);
        let generation = frame.generation;
        let Some(part) = frame.parts.into_iter().next() else {
            return false;
        };
        match part.content {
            SurfaceContent::Keep => false,
            SurfaceContent::Picture(picture) => self.set(window, generation, picture),
            SurfaceContent::Buffer(buffer) => self.set_gpu(window, generation, buffer),
        }
    }

    fn stash_frame_planes(&mut self, frame: &mut SurfaceFrame) {
        for part in &mut frame.parts {
            let SurfaceContent::Buffer(buffer) = &mut part.content else {
                continue;
            };
            if let Some(planes) = buffer.planes.take() {
                self.counts.gpu_planes = self
                    .counts
                    .gpu_planes
                    .saturating_add(u64::try_from(planes.len()).unwrap_or(u64::MAX));
                self.planes.insert(buffer.id, planes);
            }
        }
    }

    /// Compose a SHM-only frame into the existing one-texture renderer
    /// boundary. DMA-BUF parts are handled by the GPU compositor, so a mixed
    /// frame returns `None` without changing the SHM cache.
    fn compose_shm_frame(
        &mut self,
        window: WindowId,
        frame: &SurfaceFrame,
    ) -> Result<Picture, CompositionError> {
        let mut parts = self.frame_parts.get(&window).cloned().unwrap_or_default();
        let previous_layouts = self.frame_layouts.get(&window).cloned().unwrap_or_default();
        for part in &frame.parts {
            match &part.content {
                SurfaceContent::Picture(picture) => {
                    parts.insert(part.id, picture.clone());
                }
                SurfaceContent::Keep => {
                    let Some(previous) = parts.get_mut(&part.id) else {
                        return Err(CompositionError::MissingPart);
                    };
                    previous.logical = part.layout.logical;
                    previous.opaque = part.layout.opaque;
                }
                SurfaceContent::Buffer(_) => return Err(CompositionError::GpuContentInShmPath),
            }
        }
        let root = parts
            .get(&frame.root)
            .ok_or(CompositionError::MissingPart)?;
        let mut composed = Picture::new(root.width, root.height);
        composed.logical = root.logical;
        composed.opaque = root.opaque;
        let scale_x = if root.logical.0 == 0 {
            1.0
        } else {
            f64::from(root.width) / f64::from(root.logical.0)
        };
        let scale_y = if root.logical.1 == 0 {
            1.0
        } else {
            f64::from(root.height) / f64::from(root.logical.1)
        };
        let mut layouts = HashMap::with_capacity(frame.parts.len());
        let mut changed = Area::EMPTY;
        for part in &frame.parts {
            let picture = parts.get(&part.id).ok_or(CompositionError::MissingPart)?;
            let x = (f64::from(part.offset.0) * scale_x).round() as i64;
            let y = (f64::from(part.offset.1) * scale_y).round() as i64;
            let (width, height) =
                composed_size(picture.logical, (root.width, root.height), root.logical);
            let layout = PartLayout {
                x,
                y,
                width,
                height,
                opaque: picture.opaque,
            };
            let part_changed = matches!(&part.content, SurfaceContent::Picture(p) if !p.changed.is_empty())
                || previous_layouts.get(&part.id) != Some(&layout);
            if part_changed {
                changed = changed
                    .union(layout_area(layout, root.width, root.height))
                    .union(previous_layouts.get(&part.id).map_or(Area::EMPTY, |old| {
                        layout_area(*old, root.width, root.height)
                    }));
            }
            layouts.insert(part.id, layout);
            blend_picture_scaled(&mut composed, picture, x, y, width, height);
        }
        for (id, old) in &previous_layouts {
            if !layouts.contains_key(id) {
                changed = changed.union(layout_area(*old, root.width, root.height));
            }
        }
        composed.changed = changed;
        self.frame_parts.insert(window, parts);
        self.frame_layouts.insert(window, layouts);
        Ok(composed)
    }

    pub(crate) fn link(&mut self, window: WindowId, surface: SurfaceId) {
        self.surfaces.insert(window, surface);
    }

    pub(crate) fn surface(&self, window: WindowId) -> Option<SurfaceId> {
        self.surfaces.get(&window).copied()
    }

    /// The size of the latest picture of `window` in logical pixels, if
    /// it has had one.
    #[must_use]
    pub fn size(&self, window: WindowId) -> Option<(u32, u32)> {
        self.sizes.get(&window).copied()
    }

    pub(crate) fn remove(&mut self, window: WindowId) {
        self.sizes.remove(&window);
        self.generations.remove(&window);
        self.surfaces.remove(&window);
        self.fresh.remove(&window);
        self.frame_parts.remove(&window);
        self.frame_layouts.remove(&window);
        self.tree_windows.remove(&window);
        self.return_pending_frame(window);
        if let Some(buffer) = self.gpu.remove(&window) {
            self.let_go(window, &buffer);
        }
        if self.known.remove(&window) {
            self.gone.push(window);
        }
    }

    /// The size of the picture waiting for `window`, if one is.
    #[must_use]
    pub fn waiting(&self, window: WindowId) -> Option<(u32, u32)> {
        self.fresh.get(&window).map(|p| (p.width, p.height))
    }

    /// Whether `window` has had a picture and is not gone.
    #[must_use]
    pub fn has(&self, window: WindowId) -> bool {
        self.known.contains(&window)
    }

    /// Take the picture waiting for `window`.
    pub fn take(&mut self, window: WindowId) -> Option<Picture> {
        self.fresh.remove(&window)
    }

    /// A frame showed `window`: its client may draw again. The picture
    /// taken for that frame, if one was, goes back to the Floor.
    pub fn shown(&self, window: WindowId, picture: Option<Picture>) {
        self.floor.send(ToFloor::FrameDone { window, picture });
    }

    /// Take a pending multi-part frame when the host asks for this window.
    pub(crate) fn take_frame(&mut self, window: WindowId) -> Option<SurfaceFrame> {
        self.frames.remove(&window)
    }

    /// Whether a complete surface-tree frame is pending or has retained
    /// shared-memory composition state for `window`.
    /// Drop the CPU copies of a window's parts: the GPU compositor keeps
    /// its own per-part textures.
    pub(crate) fn forget_cpu_parts(&mut self, window: WindowId) {
        self.frame_parts.remove(&window);
        self.frame_layouts.remove(&window);
    }

    pub(crate) fn has_surface_frame_state(&self, window: WindowId) -> bool {
        self.tree_windows.contains(&window)
            || self.frames.contains_key(&window)
            || self.frame_parts.contains_key(&window)
    }

    /// Return the exact Floor generation currently represented by this
    /// window's retained content.
    pub(crate) fn generation(&self, window: WindowId) -> Option<u64> {
        self.generations.get(&window).copied()
    }

    /// Return a frame consumed by the migration boundary. The current
    /// renderer keeps the window's previous texture until composition exists.
    pub(crate) fn shown_frame(&self, window: WindowId, frame: SurfaceFrame) {
        self.floor.send(ToFloor::SurfaceFrameDone { window, frame });
    }

    /// Return a frame only after submitted GPU work has completed. This is
    /// required for frames containing DMA-BUF parts; SHM-only frames may use
    /// [`Store::shown_frame`] after their CPU pixels have been copied.
    pub(crate) fn shown_frame_after_gpu(&self, window: WindowId, frame: SurfaceFrame) {
        let message = ToFloor::SurfaceFrameDone { window, frame };
        let Some(queue) = &self.queue else {
            self.floor.send(message);
            return;
        };
        let floor = self.floor.clone();
        queue.on_submitted_work_done(move || floor.send(message));
    }

    /// Ask the Floor for the pictures of every window that has none
    /// waiting (the textures were lost).
    pub(crate) fn resend_all(&self) {
        for &window in &self.known {
            if !self.fresh.contains_key(&window)
                && !self.gpu.contains_key(&window)
                && !self.frames.contains_key(&window)
            {
                self.floor.send(ToFloor::Resend(window));
            }
        }
    }

    fn return_pending_frame(&mut self, window: WindowId) {
        if let Some(frame) = self.frames.remove(&window) {
            self.send(ToFloor::SurfaceFrameDone { window, frame });
        }
    }

    pub(crate) fn take_gone(&mut self) -> Vec<WindowId> {
        std::mem::take(&mut self.gone)
    }
}

/// Move content owned by an older pending frame into a newer frame that says
/// `Keep` for the same part.
///
/// A complete frame is allowed to be replaced before the renderer consumes
/// it. In that interval the older frame may be the only owner of a lent SHM
/// picture or a held DMA-BUF commit. Returning the older frame unchanged and
/// leaving `Keep` in the newer one would release the only renderable content.
/// Replacing the old entry with `Keep` transfers the ownership obligation to
/// the newer frame without returning it twice.
fn preserve_frame_dependencies(previous: &mut SurfaceFrame, next: &mut SurfaceFrame) {
    for next_part in &mut next.parts {
        if !matches!(next_part.content, SurfaceContent::Keep) {
            continue;
        }
        let Some(previous_part) = previous
            .parts
            .iter_mut()
            .find(|part| part.id == next_part.id)
        else {
            continue;
        };
        if matches!(previous_part.content, SurfaceContent::Keep) {
            continue;
        }
        next_part.content = std::mem::replace(&mut previous_part.content, SurfaceContent::Keep);
    }
}

/// Return elapsed nanoseconds without allowing a platform-sized duration to
/// wrap the public diagnostic counter.
fn elapsed_nanos(started: Instant) -> u64 {
    u64::try_from(started.elapsed().as_nanos()).unwrap_or(u64::MAX)
}

/// Return a completed GPU duration in the counter's integer unit.
fn duration_nanos(duration: Duration) -> u64 {
    u64::try_from(duration.as_nanos()).unwrap_or(u64::MAX)
}

/// Keep the first few failures visible, then sample at powers of two. This
/// gives fast feedback for a new failure while bounding diagnostic volume for
/// a client that can submit unbounded bad frames.
/// Why Live gave the host no picture for a window it has shown before.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Withheld {
    /// The window's crop changed and Live has not applied the new one.
    Crop,
    /// The window's size changed and Live has no picture of that size.
    Size,
    /// The GPU buffer on screen could not be made ready to sample.
    Import,
}

/// Host frames without a picture, per [`Withheld`] reason.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WithheldCounts {
    /// [`Withheld::Crop`].
    pub crop: u64,
    /// [`Withheld::Size`].
    pub size: u64,
    /// [`Withheld::Import`].
    pub import: u64,
}

impl WithheldCounts {
    fn add(&mut self, reason: Withheld) -> u64 {
        let count = match reason {
            Withheld::Crop => &mut self.crop,
            Withheld::Size => &mut self.size,
            Withheld::Import => &mut self.import,
        };
        *count = count.saturating_add(1);
        *count
    }
}

fn should_log_composition_failure(count: u32) -> bool {
    count <= 4 || count.is_power_of_two()
}

/// Count the content-bearing parts in a frame before it enters either
/// composition path. A `Keep` part is retained compositor state and does not
/// represent new client content; pictures and DMA-BUF commits do.
fn changed_surface_parts(frame: &SurfaceFrame) -> u64 {
    frame
        .parts
        .iter()
        .filter(|part| !matches!(part.content, SurfaceContent::Keep))
        .count()
        .try_into()
        .unwrap_or(u64::MAX)
}

fn scanout_geometry_eligible(candidate: &GpuBuffer, size: (u32, u32)) -> bool {
    candidate.size == size
        && candidate.crop == Area::whole(candidate.size.0, candidate.size.1)
        && candidate.opaque
}

/// A renderer source is safe to bind only while it represents the logical
/// size currently published by Floor. Returning an older source here would
/// make the UI renderer scale it into the new rectangle, producing blur or a
/// cropped intermediate image during resize/fullscreen transitions.
fn rendered_content_is_current(
    requested: Option<(u32, u32)>,
    rendered: Option<(u32, u32)>,
) -> bool {
    requested.is_none_or(|size| rendered == Some(size))
}

/// A texture made by applying a client crop in Live is safe to reuse only
/// while that crop and destination still match the newest root layout: a
/// state-only commit can move the visible source rectangle without changing
/// the logical size. `rendered` is `None` when Live applied no crop (the
/// Floor already cropped a shared-memory picture); such a texture is judged
/// by its logical size alone.
fn rendered_layout_is_current(
    requested: Option<SurfaceLayout>,
    rendered: Option<SurfaceLayout>,
) -> bool {
    match (requested, rendered) {
        (Some(requested), Some(rendered)) => requested == rendered,
        _ => true,
    }
}

fn crop_is_within(crop: Area, size: (u32, u32)) -> bool {
    crop.width != 0
        && crop.height != 0
        && crop
            .x
            .checked_add(crop.width)
            .is_some_and(|right| right <= size.0)
        && crop
            .y
            .checked_add(crop.height)
            .is_some_and(|bottom| bottom <= size.1)
}

/// A window's texture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct PartLayout {
    x: i64,
    y: i64,
    width: u32,
    height: u32,
    opaque: bool,
}

struct Texture {
    view: wgpu::TextureView,
    size: (u32, u32),
    opaque: bool,
    texture: wgpu::Texture,
}

/// A GPU buffer made a texture.
struct Imported {
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    chroma: Option<wgpu::TextureView>,
    opaque: bool,
    format: ImportedFormat,
    /// Its plane and size, to show it on the screen as it is.
    scan: Option<(DmabufPlane, (u32, u32))>,
}

impl Imported {
    fn layer_source(&self) -> Option<LayerSource> {
        match self.format {
            ImportedFormat::Rgb => Some(LayerSource::Rgb(self.view.clone())),
            ImportedFormat::Nv12 => Some(LayerSource::Nv12 {
                luma: self.view.clone(),
                chroma: self.chroma.clone()?,
            }),
        }
    }
}

/// The source and presentation metadata needed to retain one DMA-BUF part.
/// Keeping this as a value object makes the snapshot boundary explicit and
/// prevents format/ownership parameters from being reordered at call sites.
struct SnapshotRequest {
    window: WindowId,
    part: SurfacePartId,
    id: u64,
    source: wgpu::Texture,
    source_layer: LayerSource,
    format: wgpu::TextureFormat,
    source_size: (u32, u32),
    crop: Area,
    logical: (u32, u32),
    opaque: bool,
}

/// Metadata retained for a surface part whose content may be selected by a
/// later frame with [`SurfaceContent::Keep`]. The texture itself lives in
/// `part_textures` for SHM or `imported` for DMA-BUF content.
#[derive(Clone, Copy, Debug)]
enum CachedPart {
    Shm {
        size: (u32, u32),
        logical: (u32, u32),
        opaque: bool,
    },
    Dmabuf {
        id: u64,
        crop: Area,
        size: (u32, u32),
        logical: (u32, u32),
        opaque: bool,
    },
    /// A DMA-BUF part copied into compositor-owned texture storage.
    ///
    /// The imported texture remains available for the current submission and
    /// direct scanout, but a later `Keep` frame samples this snapshot after
    /// the client is allowed to reuse its original buffer.
    Snapshot {
        source_size: (u32, u32),
        crop: Area,
        logical: (u32, u32),
        opaque: bool,
    },
}

#[derive(Clone, Copy, Debug)]
enum CompositionError {
    MissingGpu,
    InvalidFrame,
    MissingPart,
    ImportUnavailable,
    SnapshotUnavailable,
    UploadUnavailable,
    TargetUnavailable,
    ComposerUnavailable,
    GpuContentInShmPath,
    InvalidDimensions,
    ExternalSync,
}

/// The GPU buffers the screen holds (shown as they are, or about to
/// be), and the commits of them a window is done with, given back only
/// once the screen lets go.
#[derive(Debug, Default)]
struct ScreenHolds {
    on: HashSet<u64>,
    /// The last commit of each buffer held, to give back after.
    after: HashMap<u64, u64>,
    /// Buffers the screen would not show as they are.
    refused: HashSet<u64>,
}

impl ScreenHolds {
    fn hold(&mut self, id: u64) {
        self.on.insert(id);
    }

    fn holds(&self, id: u64) -> bool {
        self.on.contains(&id)
    }

    fn held(&self) -> Vec<u64> {
        self.on.iter().copied().collect()
    }

    /// Commits of `id` up to `upto` are done with: kept for later (true)
    /// while the screen holds it, else to give back now (false).
    fn keep(&mut self, id: u64, upto: u64) -> bool {
        if !self.on.contains(&id) {
            return false;
        }
        let last = self.after.entry(id).or_insert(upto);
        *last = (*last).max(upto);
        true
    }

    /// The screen let go of `id` (`refused`: it would not show it): the
    /// last commit kept for it, to give back now.
    fn let_go(&mut self, id: u64, refused: bool) -> Option<u64> {
        self.on.remove(&id);
        if refused {
            self.refused.insert(id);
        }
        self.after.remove(&id)
    }
}

/// What [`Pictures::scanout`] makes of a window that is the whole screen.
#[derive(Debug)]
pub enum Direct {
    /// Show this buffer as it is: the screen holds it until it lets go
    /// ([`Pictures::off_screen`]).
    Present {
        /// The buffer's number.
        id: u64,
        /// The Floor content generation carried by this scanout buffer.
        generation: u64,
        /// Its plane (a copy of the file).
        plane: DmabufPlane,
        /// Its size in pixels.
        size: (u32, u32),
    },
    /// The screen shows (or is about to show) this window's buffer
    /// already: nothing to do.
    Showing,
}

/// Draws the pictures of Wayland windows for the host. A shared-memory
/// picture goes into a texture of the window's own (`Bgra8Unorm`: the
/// pixels as the client wrote them), only the part that changed
/// (`queue.write_texture`), all of it when the texture is new. A GPU
/// buffer is imported once and drawn as it is, or its window's part copied
/// into the window's texture when the geometry cuts it.
pub struct Pictures {
    store: Rc<RefCell<Store>>,
    gpu: Option<(wgpu::Device, wgpu::Queue)>,
    composer: Option<FrameComposer>,
    textures: HashMap<WindowId, Texture>,
    part_textures: HashMap<(WindowId, SurfacePartId), Texture>,
    /// The last successfully composed source for each stable surface part.
    cached_parts: HashMap<(WindowId, SurfacePartId), CachedPart>,
    /// GPU buffers imported, by number.
    imported: HashMap<u64, Imported>,
    /// GPU buffers destroyed by their clients but still shown.
    forgotten: HashSet<u64>,
    /// Buffers whose external ownership handoff failed. They remain retained
    /// until the device is rebuilt rather than being returned unsafely.
    sync_blocked: HashSet<u64>,
    /// GPU buffers that failed to import (said once).
    refused: HashSet<u64>,
    /// Imported client images acquired for the current host GPU frame.
    sampled: HashSet<u64>,
    /// GPU buffers the screen holds, and those it would not show.
    screen: ScreenHolds,
    /// GPU buffers ever offered to the screen.
    offered: HashSet<u64>,
    /// Of those, the ones their clients destroyed, for the screen to let
    /// go of ([`Pictures::take_gone_scanouts`]).
    gone_scanouts: Vec<u64>,
    /// Logical size of the content currently represented by the renderer
    /// source. Floor may publish a newer layout before its pixels have been
    /// composed; keeping this separate prevents an older texture from being
    /// stretched into a resize or fullscreen rectangle.
    rendered_sizes: HashMap<WindowId, (u32, u32)>,
    /// The root crop Live applied to make the renderer source (a GPU import
    /// or a tree with a GPU root). This catches state-only crop changes that
    /// keep the logical size. A window shown from a picture the Floor
    /// already cropped has no entry.
    rendered_layouts: HashMap<WindowId, SurfaceLayout>,
    /// Per-window composition warning counts. Warnings use exponential
    /// backoff so a broken client cannot turn one bad frame into a log flood.
    composition_warning_counts: HashMap<WindowId, u32>,
    /// Windows asked to send their parts again because a `Keep` named a
    /// part Live does not hold; one request in flight per window.
    resend_pending: HashSet<WindowId>,
}

impl std::fmt::Debug for Pictures {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Pictures")
            .field("textures", &self.textures.len())
            .finish_non_exhaustive()
    }
}

impl Pictures {
    /// Whether `surface` has a new picture waiting (its client drew since
    /// the last frame took one): where it shows is damaged.
    #[must_use]
    pub fn changed(&self, surface: livspeil_ui_core::SurfaceId) -> bool {
        let window = WindowId(surface.0);
        let store = self.store.borrow();
        store.waiting(window).is_some()
            || store.gpu_waiting(window).is_some()
            || store.frames.contains_key(&window)
    }

    /// Return the exact Floor generation represented by `surface`'s current
    /// retained content. The session host uses this only when it records an
    /// output submission; the driver's later `Shown` event closes the chain.
    pub(crate) fn presentation_generation(&self, window: WindowId) -> Option<u64> {
        self.store.borrow().generation(window)
    }

    pub(crate) fn new(store: Rc<RefCell<Store>>) -> Self {
        Pictures {
            store,
            gpu: None,
            composer: None,
            textures: HashMap::new(),
            part_textures: HashMap::new(),
            cached_parts: HashMap::new(),
            imported: HashMap::new(),
            forgotten: HashSet::new(),
            sync_blocked: HashSet::new(),
            refused: HashSet::new(),
            sampled: HashSet::new(),
            screen: ScreenHolds::default(),
            offered: HashSet::new(),
            gone_scanouts: Vec::new(),
            rendered_sizes: HashMap::new(),
            rendered_layouts: HashMap::new(),
            composition_warning_counts: HashMap::new(),
            resend_pending: HashSet::new(),
        }
    }

    /// Show `surface`'s GPU buffer on the screen as it is, if it can be:
    /// its newest buffer (taken now, as a frame would), opaque, shown
    /// whole, `size` pixels, and not refused by the screen before. `None`
    /// when it cannot (a shared-memory picture, a buffer cut by its
    /// window, another size): draw the frame instead.
    pub fn scanout(
        &mut self,
        surface: livspeil_ui_core::SurfaceId,
        size: (u32, u32),
    ) -> Option<Direct> {
        self.tidy();
        let window = WindowId(surface.0);
        let gpu = {
            let mut store = self.store.borrow_mut();
            if !store.has(window) || store.waiting(window).is_some() {
                return None;
            }
            if store.has_surface_frame_state(window) {
                return None;
            }
            // Direct scanout is an ownership transfer, not a fallback
            // renderer. Reject anything that needs cropping, blending or a
            // size conversion before taking it out of the pending slot. If
            // this check happened after `take_gpu`, a failed fallback copy
            // could consume the only client frame that can still be drawn.
            let candidate = store.gpu.get(&window)?;
            if !scanout_geometry_eligible(candidate, size) {
                return None;
            }
            // A root-only control frame ends the tree protocol state before
            // this method is called on the next output tick. Reconcile the
            // renderer's retained part cache here as well, so stale child
            // textures cannot block direct scanout for one extra frame.
            if self.has_cached_parts(window) {
                drop(store);
                self.clear_surface_cache(window);
                store = self.store.borrow_mut();
                if store.has_surface_frame_state(window) {
                    return None;
                }
            }
            store.take_gpu(window)
        };
        if let Some(buffer) = &gpu {
            // Direct scanout does not call `picture`, so it has no later
            // legacy `shown` path to answer the client's frame callback.
            // Report the same Floor→Live consumption boundary here once the
            // imported buffer is actually accepted into the retained source.
            if !self.show_gpu(window, buffer) {
                return None;
            }
            self.store.borrow().shown(window, None);
        }
        let id = self.store.borrow().shows_gpu(window)?;
        if self.screen.holds(id) {
            return Some(Direct::Showing);
        }
        if self.screen.refused.contains(&id) {
            return None;
        }
        let imported = self.imported.get(&id)?;
        let (plane, at) = imported.scan.as_ref()?;
        if !imported.opaque || *at != size {
            return None;
        }
        let fd = plane.fd.try_clone().ok()?;
        let generation = self.store.borrow().generation(window)?;
        self.screen.hold(id);
        self.offered.insert(id);
        Some(Direct::Present {
            id,
            generation,
            plane: DmabufPlane {
                fd,
                format: plane.format,
                modifier: plane.modifier,
                offset: plane.offset,
                stride: plane.stride,
            },
            size,
        })
    }

    /// The screen let go of buffer `id` (another frame replaced it, or
    /// the session paused), or `refused` to show it as it is (it is
    /// drawn from now on). Its commits the window is done with go back
    /// to its client.
    pub fn off_screen(&mut self, id: u64, refused: bool) {
        if let Some(upto) = self.screen.let_go(id, refused) {
            self.release_after_gpu(id, upto);
        }
    }

    /// A new screen: the old one let go of every buffer it held (it
    /// is gone with its flips).
    pub fn all_off_screen(&mut self) {
        for id in self.screen.held() {
            self.off_screen(id, false);
        }
    }

    /// End every output-owned boundary before a physical-session pause.
    /// Client submissions already waiting in Store are returned immediately;
    /// compositor-owned textures stay retained so a resume can repaint
    /// without forcing clients to reconnect.
    pub(crate) fn pause(&mut self) {
        self.release_sampled_frame();
        self.all_off_screen();
        self.tidy();
        self.store.borrow_mut().discard_all_pending();
    }

    /// Re-enter the content flow after a physical-session pause. Floor keeps
    /// the client identities and asks each mapped surface for a fresh commit
    /// so the first resumed frame cannot sample a stale external lease.
    pub(crate) fn resume(&mut self) {
        self.store.borrow().resend_all();
    }

    /// Buffers offered to the screen that their clients destroyed since
    /// the last call: the screen may let go of their framebuffers.
    pub fn take_gone_scanouts(&mut self) -> Vec<u64> {
        std::mem::take(&mut self.gone_scanouts)
    }

    /// Windows gone and buffers destroyed: let go of what they held.
    fn tidy(&mut self) {
        let (gone, forgotten) = {
            let mut store = self.store.borrow_mut();
            (store.take_gone(), store.take_forgotten())
        };
        for w in gone {
            self.textures.remove(&w);
            self.part_textures.retain(|(window, _), _| *window != w);
            self.cached_parts.retain(|(window, _), _| *window != w);
            self.rendered_sizes.remove(&w);
            self.rendered_layouts.remove(&w);
            self.composition_warning_counts.remove(&w);
            self.resend_pending.remove(&w);
            let shown = self.store.borrow_mut().showing.remove(&w);
            if let Some((id, commit)) = shown {
                self.release_after_gpu(id, commit);
            }
        }
        for id in forgotten {
            if self.offered.remove(&id) {
                self.gone_scanouts.push(id);
                self.screen.refused.remove(&id);
            }
            let shown = self.store.borrow().showing.values().any(|&(s, _)| s == id);
            let cached = self.cached_gpu_part(id);
            if shown || cached {
                self.forgotten.insert(id);
            } else {
                self.imported.remove(&id);
            }
        }
        self.refresh_resident_storage();
    }

    /// Give the host no picture for `window` this frame, counting why. The
    /// seat log gets the reason at a bounded rate (1, 2, 3, 4, 8, ... per
    /// reason, across windows), since each one is a placeholder on screen.
    fn withhold(&mut self, window: WindowId, reason: Withheld) -> Option<SurfaceTexture> {
        let count = self.store.borrow_mut().counts.withheld.add(reason);
        if count <= 4 || count.is_power_of_two() {
            tracing::info!(
                window = window.0,
                ?reason,
                count,
                "window shown without a picture"
            );
        }
        None
    }

    /// Log one composition failure at a bounded rate for this window. The
    /// store's counter remains exact; only the diagnostic emission is
    /// sampled (1, 2, 3, 4, 8, 16, ...).
    fn log_composition_failure(
        &mut self,
        window: WindowId,
        generation: u64,
        path: &'static str,
        error: CompositionError,
    ) {
        let count = self.composition_warning_counts.entry(window).or_default();
        *count = count.saturating_add(1);
        if should_log_composition_failure(*count) {
            tracing::warn!(
                window = window.0,
                generation,
                path,
                failures = *count,
                error = ?error,
                "surface frame composition failed"
            );
        }
    }

    /// The texture of `window`, made anew unless it already has this
    /// size and format; also whether it is new. `None` when the size is
    /// out of the device's range.
    fn window_texture(
        &mut self,
        window: WindowId,
        size: (u32, u32),
        format: wgpu::TextureFormat,
    ) -> Option<(&mut Texture, bool)> {
        let (device, _) = self.gpu.as_ref()?;
        let (w, h) = size;
        let max = device.limits().max_texture_dimension_2d;
        if w == 0 || h == 0 || w > max || h > max {
            self.textures.remove(&window);
            return None;
        }
        let reuse = self
            .textures
            .get(&window)
            .is_some_and(|t| t.size == size && t.texture.format() == format);
        if !reuse {
            let texture = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("wayland window"),
                size: wgpu::Extent3d {
                    width: w,
                    height: h,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage: wgpu::TextureUsages::TEXTURE_BINDING
                    | wgpu::TextureUsages::COPY_DST
                    | wgpu::TextureUsages::RENDER_ATTACHMENT,
                view_formats: &[],
            });
            let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
            self.textures.insert(
                window,
                Texture {
                    view,
                    size,
                    opaque: false,
                    texture,
                },
            );
        }
        self.textures.get_mut(&window).map(|t| (t, !reuse))
    }

    fn upload(&mut self, window: WindowId, picture: &Picture) {
        let Some((_, queue)) = self.gpu.clone() else {
            return;
        };
        let (w, h) = (picture.width, picture.height);
        let Some((t, new)) = self.window_texture(window, (w, h), wgpu::TextureFormat::Bgra8Unorm)
        else {
            return;
        };
        let area = if new {
            picture.whole()
        } else {
            picture.changed
        };
        t.opaque = picture.opaque;
        let Some(copy) = Upload::of(area, (w, h)) else {
            return;
        };
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &t.texture,
                mip_level: 0,
                origin: wgpu::Origin3d {
                    x: copy.x,
                    y: copy.y,
                    z: 0,
                },
                aspect: wgpu::TextureAspect::All,
            },
            &picture.pixels,
            wgpu::TexelCopyBufferLayout {
                offset: copy.offset,
                bytes_per_row: Some(w * 4),
                rows_per_image: Some(copy.height),
            },
            wgpu::Extent3d {
                width: copy.width,
                height: copy.height,
                depth_or_array_layers: 1,
            },
        );
        self.add_shm_upload_bytes(rgba_bytes((copy.width, copy.height)));
    }

    fn upload_part(
        &mut self,
        window: WindowId,
        part: SurfacePartId,
        picture: &Picture,
    ) -> Option<wgpu::TextureView> {
        let (device, queue) = self.gpu.clone()?;
        let size = (picture.width, picture.height);
        let key = (window, part);
        let max = device.limits().max_texture_dimension_2d;
        if size.0 == 0 || size.1 == 0 || size.0 > max || size.1 > max {
            self.part_textures.remove(&key);
            return None;
        }
        let reuse = self
            .part_textures
            .get(&key)
            .is_some_and(|texture| texture.size == size);
        if !reuse {
            let texture = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("surface part"),
                size: wgpu::Extent3d {
                    width: size.0,
                    height: size.1,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Bgra8Unorm,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
            });
            let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
            self.part_textures.insert(
                key,
                Texture {
                    view,
                    size,
                    opaque: picture.opaque,
                    texture,
                },
            );
        }
        let area = if reuse {
            picture.changed
        } else {
            picture.whole()
        };
        if let Some(copy) = Upload::of(area, size) {
            let texture = &self.part_textures.get(&key)?.texture;
            queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture,
                    mip_level: 0,
                    origin: wgpu::Origin3d {
                        x: copy.x,
                        y: copy.y,
                        z: 0,
                    },
                    aspect: wgpu::TextureAspect::All,
                },
                &picture.pixels,
                wgpu::TexelCopyBufferLayout {
                    offset: copy.offset,
                    bytes_per_row: Some(size.0 * 4),
                    rows_per_image: Some(copy.height),
                },
                wgpu::Extent3d {
                    width: copy.width,
                    height: copy.height,
                    depth_or_array_layers: 1,
                },
            );
            self.add_shm_upload_bytes(rgba_bytes((copy.width, copy.height)));
        }
        self.part_textures
            .get(&key)
            .map(|texture| texture.view.clone())
    }

    /// Copy a DMA-BUF part into storage owned by the compositor.
    ///
    /// The copy is submitted before the frame composition submission. Queue
    /// ordering therefore guarantees that the snapshot is complete before it
    /// is sampled, while the frame's GPU completion callback still covers
    /// both operations before the Floor releases the client buffer.
    fn snapshot_part(&mut self, request: SnapshotRequest) -> Option<CachedPart> {
        let SnapshotRequest {
            window,
            part,
            id,
            source,
            source_layer,
            format,
            source_size,
            crop,
            logical,
            opaque,
        } = request;
        let (device, queue) = self.gpu.clone()?;
        if source_size.0 == 0
            || source_size.1 == 0
            || crop.width == 0
            || crop.height == 0
            || crop
                .x
                .checked_add(crop.width)
                .is_none_or(|right| right > source_size.0)
            || crop
                .y
                .checked_add(crop.height)
                .is_none_or(|bottom| bottom > source_size.1)
        {
            return None;
        }
        let key = (window, part);
        let size = source_size;
        let max = device.limits().max_texture_dimension_2d;
        if size.0 > max || size.1 > max {
            self.part_textures.remove(&key);
            return None;
        }
        let snapshot_format = if matches!(source_layer, LayerSource::Nv12 { .. }) {
            wgpu::TextureFormat::Bgra8Unorm
        } else {
            format
        };
        let reuse = self.part_textures.get(&key).is_some_and(|texture| {
            texture.size == size && texture.texture.format() == snapshot_format
        });
        if !reuse {
            let texture = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("surface DMA-BUF snapshot"),
                size: wgpu::Extent3d {
                    width: size.0,
                    height: size.1,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: snapshot_format,
                usage: wgpu::TextureUsages::TEXTURE_BINDING
                    | wgpu::TextureUsages::COPY_DST
                    | wgpu::TextureUsages::RENDER_ATTACHMENT,
                view_formats: &[],
            });
            let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
            self.part_textures.insert(
                key,
                Texture {
                    view,
                    size,
                    opaque,
                    texture,
                },
            );
        } else if let Some(texture) = self.part_textures.get_mut(&key) {
            texture.opaque = opaque;
        }
        let destination = &self.part_textures.get(&key)?.texture;
        let usage = if matches!(source_layer, LayerSource::Nv12 { .. }) {
            ExternalSampledUse::Fragment
        } else {
            ExternalSampledUse::Transfer
        };
        let acquire = match acquire_sampled(&device, &source, usage) {
            Ok(command) => command,
            Err(error) => {
                self.sync_blocked.insert(id);
                tracing::error!(id, %error, "cannot acquire imported DMA-BUF for snapshot");
                return None;
            }
        };
        queue.submit([acquire]);
        if matches!(&source_layer, LayerSource::Nv12 { .. }) {
            let layer = GpuLayer {
                source: source_layer,
                rect: [0.0, 0.0, 1.0, 1.0],
                uv: [
                    crop.x as f32 / source_size.0 as f32,
                    crop.y as f32 / source_size.1 as f32,
                    crop.width as f32 / source_size.0 as f32,
                    crop.height as f32 / source_size.1 as f32,
                ],
                opaque: true,
            };
            if let Some(composer) = &mut self.composer {
                composer.render(&device, &queue, destination, &[layer]);
            }
        } else {
            let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("surface DMA-BUF snapshot"),
            });
            encoder.copy_texture_to_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &source,
                    mip_level: 0,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                destination.as_image_copy(),
                wgpu::Extent3d {
                    width: source_size.0,
                    height: source_size.1,
                    depth_or_array_layers: 1,
                },
            );
            queue.submit([encoder.finish()]);
        }
        let release = match release_sampled(&device, &source, usage) {
            Ok(command) => command,
            Err(error) => {
                self.sync_blocked.insert(id);
                tracing::error!(id, %error, "cannot release imported DMA-BUF after snapshot");
                return None;
            }
        };
        queue.submit([release]);
        self.add_gpu_snapshot_bytes(rgba_bytes(source_size));
        Some(CachedPart::Snapshot {
            source_size,
            crop,
            logical,
            opaque,
        })
    }

    #[allow(clippy::cast_precision_loss)]
    fn compose_gpu_frame(
        &mut self,
        window: WindowId,
        frame: &SurfaceFrame,
    ) -> Result<(), CompositionError> {
        let (device, queue) = self.gpu.clone().ok_or(CompositionError::MissingGpu)?;
        let root = frame
            .parts
            .iter()
            .find(|part| part.id == frame.root)
            .ok_or(CompositionError::InvalidFrame)?;
        // Retained parts are read from `cached_parts`, which nothing below
        // changes until the frame is complete.
        let mut next = HashMap::with_capacity(frame.parts.len());
        let root_cached = match &root.content {
            SurfaceContent::Picture(picture) => CachedPart::Shm {
                size: (picture.width, picture.height),
                logical: picture.logical,
                opaque: picture.opaque,
            },
            SurfaceContent::Buffer(buffer) => {
                let id = self
                    .ensure_imported(window, buffer)
                    .ok_or(CompositionError::ImportUnavailable)?;
                CachedPart::Dmabuf {
                    id,
                    crop: buffer.crop,
                    size: buffer.size,
                    logical: buffer.logical,
                    opaque: buffer.opaque,
                }
            }
            SurfaceContent::Keep => apply_layout(
                *self
                    .cached_parts
                    .get(&(window, root.id))
                    .ok_or(CompositionError::MissingPart)?,
                root.layout,
            ),
        };
        let (target_size, logical, root_opaque) = cached_part_geometry(root_cached);
        if target_size.0 == 0 || target_size.1 == 0 || logical.0 == 0 || logical.1 == 0 {
            return Err(CompositionError::InvalidDimensions);
        }
        let mut layers = Vec::with_capacity(frame.parts.len());
        let mut sampled = HashSet::new();
        for part in &frame.parts {
            let cached = match &part.content {
                SurfaceContent::Picture(picture) => {
                    let _ = self
                        .upload_part(window, part.id, picture)
                        .ok_or(CompositionError::UploadUnavailable)?;
                    CachedPart::Shm {
                        size: (picture.width, picture.height),
                        logical: picture.logical,
                        opaque: picture.opaque,
                    }
                }
                SurfaceContent::Buffer(buffer) => {
                    let id = self
                        .ensure_imported(window, buffer)
                        .ok_or(CompositionError::ImportUnavailable)?;
                    let (source, source_layer, format, opaque) = {
                        let imported = self
                            .imported
                            .get(&id)
                            .ok_or(CompositionError::ImportUnavailable)?;
                        (
                            imported.texture.clone(),
                            imported
                                .layer_source()
                                .ok_or(CompositionError::MissingPart)?,
                            imported.texture.format(),
                            imported.opaque,
                        )
                    };
                    self.snapshot_part(SnapshotRequest {
                        window,
                        part: part.id,
                        id,
                        source,
                        source_layer,
                        format,
                        source_size: buffer.size,
                        crop: buffer.crop,
                        logical: buffer.logical,
                        opaque,
                    })
                    .ok_or(CompositionError::SnapshotUnavailable)?
                }
                SurfaceContent::Keep => apply_layout(
                    *self
                        .cached_parts
                        .get(&(window, part.id))
                        .ok_or(CompositionError::MissingPart)?,
                    part.layout,
                ),
            };
            let (source, _, uv) = cached_part_source(self, window, part.id, cached)
                .ok_or(CompositionError::MissingPart)?;
            if let CachedPart::Dmabuf { id, .. } = cached {
                sampled.insert(id);
            }
            next.insert((window, part.id), cached);
            let x = f64::from(part.offset.0) * f64::from(target_size.0) / f64::from(logical.0);
            let y = f64::from(part.offset.1) * f64::from(target_size.1) / f64::from(logical.1);
            let part_logical = cached_part_geometry(cached).1;
            let (width, height) = composed_size(part_logical, target_size, logical);
            layers.push(GpuLayer {
                source,
                rect: [
                    x as f32 / target_size.0 as f32,
                    y as f32 / target_size.1 as f32,
                    width as f32 / target_size.0 as f32,
                    height as f32 / target_size.1 as f32,
                ],
                uv,
                opaque: cached_part_geometry(cached).2,
            });
        }
        for id in sampled {
            if !self.prepare_sampled(id) {
                return Err(CompositionError::ExternalSync);
            }
        }
        let target_texture = {
            let (target, _) = self
                .window_texture(window, target_size, wgpu::TextureFormat::Bgra8Unorm)
                .ok_or(CompositionError::TargetUnavailable)?;
            target.opaque = root_opaque;
            target.texture.clone()
        };
        let composer = self
            .composer
            .as_mut()
            .ok_or(CompositionError::ComposerUnavailable)?;
        let gpu_time = composer.render(&device, &queue, &target_texture, &layers);
        // The per-part textures are the retained state now; CPU copies are
        // kept only by the compositor for hosts without a GPU.
        self.store.borrow_mut().forget_cpu_parts(window);
        self.cached_parts
            .retain(|(cached_window, _), _| *cached_window != window);
        self.cached_parts.extend(next);
        self.part_textures.retain(|(cached_window, part), _| {
            *cached_window != window || self.cached_parts.contains_key(&(*cached_window, *part))
        });
        self.prune_forgotten_imports();
        if let Some(gpu_time) = gpu_time {
            let mut store = self.store.borrow_mut();
            store.counts.gpu_composition_gpu_ns = store
                .counts
                .gpu_composition_gpu_ns
                .saturating_add(duration_nanos(gpu_time));
        }
        Ok(())
    }

    /// Whether a complete frame needs the GPU compositor, including parts
    /// carried forward with `Keep`. A frame can contain no new DMA-BUF while
    /// still depending on one imported by an earlier frame.
    fn frame_requires_gpu(&self, window: WindowId, frame: &SurfaceFrame) -> bool {
        frame.parts.iter().any(|part| match &part.content {
            SurfaceContent::Buffer(_) => true,
            SurfaceContent::Keep => matches!(
                self.cached_parts.get(&(window, part.id)),
                Some(CachedPart::Dmabuf { .. } | CachedPart::Snapshot { .. })
            ),
            SurfaceContent::Picture(_) => false,
        })
    }

    /// Whether the composed tree's root was cropped by Live (a DMA-BUF or a
    /// snapshot of one) rather than by the Floor (a shared-memory picture).
    fn root_is_gpu_backed(&self, window: WindowId, root: SurfacePartId) -> bool {
        self.cached_parts
            .get(&(window, root))
            .is_some_and(|part| !matches!(part, CachedPart::Shm { .. }))
    }

    fn cached_gpu_part(&self, id: u64) -> bool {
        self.cached_parts.values().any(
            |part| matches!(part, CachedPart::Dmabuf { id: cached_id, .. } if *cached_id == id),
        )
    }

    fn prune_forgotten_imports(&mut self) {
        let showing: HashSet<_> = self
            .store
            .borrow()
            .showing
            .values()
            .map(|&(id, _)| id)
            .collect();
        let held: HashSet<_> = self.screen.held().into_iter().collect();
        let forgotten: Vec<_> = self.forgotten.drain().collect();
        for id in forgotten {
            if !showing.contains(&id) && !held.contains(&id) && !self.cached_gpu_part(id) {
                self.imported.remove(&id);
            } else {
                self.forgotten.insert(id);
            }
        }
    }

    fn add_shm_upload_bytes(&self, bytes: u64) {
        let mut store = self.store.borrow_mut();
        store.counts.shm_upload_bytes = store.counts.shm_upload_bytes.saturating_add(bytes);
    }

    fn add_gpu_snapshot_bytes(&self, bytes: u64) {
        let mut store = self.store.borrow_mut();
        store.counts.gpu_snapshot_bytes = store.counts.gpu_snapshot_bytes.saturating_add(bytes);
    }

    /// Refresh the retained texture-storage gauge after the frame's ownership
    /// transitions. Texture sizes are bounded by the device and accumulated
    /// with saturation so diagnostics cannot wrap on hostile client sizes.
    fn refresh_resident_storage(&mut self) {
        let bytes = self
            .textures
            .values()
            .chain(self.part_textures.values())
            .map(|texture| rgba_bytes(texture.size))
            .fold(0, u64::saturating_add);
        let mut store = self.store.borrow_mut();
        store.counts.resident_texture_bytes = bytes;
        store.counts.peak_resident_texture_bytes =
            store.counts.peak_resident_texture_bytes.max(bytes);
    }

    /// Acquire an imported image before a host render or compositor pass
    /// samples it. The image remains acquired until [`Self::end_frame`].
    fn prepare_sampled(&mut self, id: u64) -> bool {
        if self.sampled.contains(&id) {
            return true;
        }
        let Some((device, queue)) = self.gpu.clone() else {
            return false;
        };
        let Some(imported) = self.imported.get(&id) else {
            return false;
        };
        let Ok(command) = acquire_sampled(&device, &imported.texture, ExternalSampledUse::Fragment)
        else {
            self.sync_blocked.insert(id);
            tracing::error!(id, "cannot acquire imported DMA-BUF for sampling");
            return false;
        };
        queue.submit([command]);
        self.sampled.insert(id);
        true
    }

    /// Release every image acquired for the host frame after the renderer has
    /// submitted its reads. Queue ordering keeps the foreign handoff after
    /// all scene commands, while the next client release callback is ordered
    /// after this submission.
    fn release_sampled_frame(&mut self) {
        let Some((device, queue)) = self.gpu.clone() else {
            self.sampled.clear();
            return;
        };
        let mut ids: Vec<_> = self.sampled.drain().collect();
        ids.sort_unstable();
        let commands: Vec<_> = ids
            .into_iter()
            .filter_map(|id| {
                let imported = self.imported.get(&id)?;
                match release_sampled(&device, &imported.texture, ExternalSampledUse::Fragment) {
                    Ok(command) => Some(command),
                    Err(error) => {
                        self.sync_blocked.insert(id);
                        tracing::error!(id, %error, "cannot release imported DMA-BUF after sampling");
                        None
                    }
                }
            })
            .collect();
        if !commands.is_empty() {
            queue.submit(commands);
        }
    }
}

fn rgba_bytes((width, height): (u32, u32)) -> u64 {
    u64::from(width)
        .saturating_mul(u64::from(height))
        .saturating_mul(4)
}

fn cached_part_geometry(part: CachedPart) -> ((u32, u32), (u32, u32), bool) {
    match part {
        CachedPart::Shm {
            size,
            logical,
            opaque,
        } => (size, logical, opaque),
        CachedPart::Dmabuf {
            crop,
            logical,
            opaque,
            ..
        } => ((crop.width, crop.height), logical, opaque),
        CachedPart::Snapshot {
            crop,
            logical,
            opaque,
            ..
        } => ((crop.width, crop.height), logical, opaque),
    }
}

fn cached_part_source(
    pictures: &Pictures,
    window: WindowId,
    part: SurfacePartId,
    cached: CachedPart,
) -> Option<(LayerSource, (u32, u32), [f32; 4])> {
    match cached {
        CachedPart::Shm { size, .. } => Some((
            LayerSource::Rgb(pictures.part_textures.get(&(window, part))?.view.clone()),
            size,
            [0.0, 0.0, 1.0, 1.0],
        )),
        CachedPart::Dmabuf { id, crop, size, .. } => {
            if size.0 == 0 || size.1 == 0 {
                return None;
            }
            Some((
                pictures.imported.get(&id)?.layer_source()?,
                (crop.width, crop.height),
                [
                    crop.x as f32 / size.0 as f32,
                    crop.y as f32 / size.1 as f32,
                    crop.width as f32 / size.0 as f32,
                    crop.height as f32 / size.1 as f32,
                ],
            ))
        }
        CachedPart::Snapshot {
            source_size, crop, ..
        } => Some((
            LayerSource::Rgb(pictures.part_textures.get(&(window, part))?.view.clone()),
            (crop.width, crop.height),
            [
                crop.x as f32 / source_size.0 as f32,
                crop.y as f32 / source_size.1 as f32,
                crop.width as f32 / source_size.0 as f32,
                crop.height as f32 / source_size.1 as f32,
            ],
        )),
    }
}

fn apply_layout(cached: CachedPart, layout: SurfaceLayout) -> CachedPart {
    match cached {
        CachedPart::Shm { size, .. } => CachedPart::Shm {
            size,
            logical: layout.logical,
            opaque: layout.opaque,
        },
        CachedPart::Dmabuf { id, size, .. } => CachedPart::Dmabuf {
            id,
            crop: layout.crop,
            size,
            logical: layout.logical,
            opaque: layout.opaque,
        },
        CachedPart::Snapshot { source_size, .. } => CachedPart::Snapshot {
            source_size,
            crop: layout.crop,
            logical: layout.logical,
            opaque: layout.opaque,
        },
    }
}

/// The part of a picture to upload: where it goes in the texture, its size,
/// and where its first pixel is in the picture's bytes (rows of the whole
/// picture's width).
#[derive(Debug, PartialEq, Eq)]
struct Upload {
    x: u32,
    y: u32,
    width: u32,
    height: u32,
    offset: u64,
}

impl Upload {
    /// `area` of a `size` picture, clipped to it; `None` when nothing is
    /// left.
    fn of(area: livspeil_floor::server::Area, size: (u32, u32)) -> Option<Upload> {
        let (w, h) = size;
        let x = area.x.min(w);
        let y = area.y.min(h);
        let width = area.width.min(w - x);
        let height = area.height.min(h - y);
        (width > 0 && height > 0).then(|| Upload {
            x,
            y,
            width,
            height,
            offset: (u64::from(y) * u64::from(w) + u64::from(x)) * 4,
        })
    }
}

/// Alpha-composite one premultiplied BGRA picture into `destination`.
/// Coordinates outside the destination are clipped without indexing before
/// bounds are checked; subsurfaces may legitimately have negative offsets.
fn layout_area(layout: PartLayout, width: u32, height: u32) -> Area {
    let x0 = layout.x.clamp(0, i64::from(width));
    let y0 = layout.y.clamp(0, i64::from(height));
    let x1 = layout
        .x
        .saturating_add(i64::from(layout.width))
        .clamp(0, i64::from(width));
    let y1 = layout
        .y
        .saturating_add(i64::from(layout.height))
        .clamp(0, i64::from(height));
    if x1 <= x0 || y1 <= y0 {
        return Area::EMPTY;
    }
    Area {
        x: u32::try_from(x0).unwrap_or(0),
        y: u32::try_from(y0).unwrap_or(0),
        width: u32::try_from(x1 - x0).unwrap_or(0),
        height: u32::try_from(y1 - y0).unwrap_or(0),
    }
}

/// A root-only frame is the explicit ownership boundary back to the
/// compatibility path. Drop per-part renderer state before composing it so a
/// later direct-scanout decision cannot observe a retired child cache.
fn composed_size(
    logical: (u32, u32),
    target_size: (u32, u32),
    root_logical: (u32, u32),
) -> (u32, u32) {
    let scale_x = f64::from(target_size.0) / f64::from(root_logical.0.max(1));
    let scale_y = f64::from(target_size.1) / f64::from(root_logical.1.max(1));
    (
        (f64::from(logical.0) * scale_x).round().max(1.0) as u32,
        (f64::from(logical.1) * scale_y).round().max(1.0) as u32,
    )
}

fn blend_picture_scaled(
    destination: &mut Picture,
    source: &Picture,
    x: i64,
    y: i64,
    width: u32,
    height: u32,
) {
    let dst_width = i64::from(destination.width);
    let dst_height = i64::from(destination.height);
    if width == 0 || height == 0 || source.width == 0 || source.height == 0 {
        return;
    }
    for dy_part in 0..i64::from(height) {
        let dy = y + dy_part;
        if !(0..dst_height).contains(&dy) {
            continue;
        }
        let sy = (u64::try_from(dy_part).unwrap_or(0) * u64::from(source.height)
            / u64::from(height))
        .min(u64::from(source.height - 1)) as i64;
        for dx_part in 0..i64::from(width) {
            let dx = x + dx_part;
            if !(0..dst_width).contains(&dx) {
                continue;
            }
            let sx = (u64::try_from(dx_part).unwrap_or(0) * u64::from(source.width)
                / u64::from(width))
            .min(u64::from(source.width - 1)) as i64;
            let source_index = ((sy * i64::from(source.width) + sx) * 4) as usize;
            let destination_index = ((dy * dst_width + dx) * 4) as usize;
            let alpha = if source.opaque {
                255
            } else {
                source.pixels[source_index + 3]
            };
            let inverse = 255u16 - u16::from(alpha);
            for channel in 0..3 {
                let src = u16::from(source.pixels[source_index + channel]);
                let dst = u16::from(destination.pixels[destination_index + channel]);
                destination.pixels[destination_index + channel] =
                    src.saturating_add((dst * inverse + 127) / 255).min(255) as u8;
            }
            let dst_alpha = u16::from(destination.pixels[destination_index + 3]);
            destination.pixels[destination_index + 3] =
                (u16::from(alpha) + (dst_alpha * inverse + 127) / 255).min(255) as u8;
        }
    }
}

impl Pictures {
    /// Stop treating a standalone root buffer as the displayed source when a
    /// complete tree takes ownership of the window's scene. The session may
    /// still hold the same buffer for scanout; `release_after_gpu` preserves
    /// that lease until the session explicitly lets it go.
    /// A frame kept a part Live does not hold: ask the Floor once for the
    /// window's parts again rather than failing every frame.
    fn request_resend(&mut self, window: WindowId) {
        if self.resend_pending.insert(window) {
            self.store.borrow().send(ToFloor::Resend(window));
        }
    }

    fn retire_standalone(&mut self, window: WindowId) {
        let shown = self.store.borrow_mut().showing.remove(&window);
        if let Some((id, commit)) = shown {
            self.release_after_gpu(id, commit);
        }
    }

    /// Drop retained per-part textures: new root content shown alone
    /// replaced them.
    fn clear_surface_cache(&mut self, window: WindowId) {
        self.cached_parts
            .retain(|(cached_window, _), _| *cached_window != window);
        self.part_textures
            .retain(|(cached_window, _), _| *cached_window != window);
        self.prune_forgotten_imports();
    }

    fn has_cached_parts(&self, window: WindowId) -> bool {
        self.cached_parts
            .keys()
            .any(|(cached_window, _)| *cached_window == window)
    }

    /// Give commit `upto` of GPU buffer `id` back: nothing read it.
    fn release_now(&self, id: u64, upto: u64) {
        self.store.borrow().release(id, upto);
    }

    /// Give commit `upto` of GPU buffer `id` (and the window's earlier
    /// ones) back once the GPU work submitted so far (every frame that
    /// drew it, a copy from it) is done; let go of its texture if its
    /// client destroyed it.
    fn release_after_gpu(&mut self, id: u64, upto: u64) {
        if self.sync_blocked.contains(&id) {
            return;
        }
        if self.screen.keep(id, upto) {
            // The screen shows it as it is: once it lets go.
            return;
        }
        self.store.borrow().release(id, upto);
        if self.forgotten.contains(&id) && !self.cached_gpu_part(id) {
            self.forgotten.remove(&id);
            self.imported.remove(&id);
        }
    }

    /// Import a DMA-BUF once and retain its sampled texture by stable buffer
    /// identity. Plane transfer, refusal accounting, and device-loss resend
    /// behavior are shared by root and future surface-part paths.
    fn ensure_imported(&mut self, window: WindowId, buffer: &GpuBuffer) -> Option<u64> {
        let Some((device, _)) = self.gpu.clone() else {
            self.release_now(buffer.id, buffer.commit);
            return None;
        };
        let id = buffer.id;
        if self.sync_blocked.contains(&id) {
            return None;
        }
        if self.imported.contains_key(&id) {
            return Some(id);
        }
        let planes = self.store.borrow_mut().take_planes(id);
        let Some(mut planes) = planes else {
            // Its planes went with a device made again: ask again.
            self.release_now(id, buffer.commit);
            self.store.borrow().send(ToFloor::Resend(window));
            return None;
        };
        let format = planes.first().map(|plane| plane.format);
        let imported_result = match (format, planes.len()) {
            (Some(NV12), 2) => {
                let uv = planes.pop().expect("plane count checked");
                let y = planes.pop().expect("plane count checked");
                if uv.format != NV12 || uv.modifier != y.modifier {
                    self.store.borrow_mut().counts.refused += 1;
                    if self.refused.insert(id) {
                        tracing::warn!(id, "GPU buffer has inconsistent NV12 plane metadata");
                    }
                    self.release_now(id, buffer.commit);
                    return None;
                }
                let dmabuf = Nv12Dmabuf {
                    y_fd: y.fd,
                    uv_fd: uv.fd,
                    modifier: y.modifier,
                    width: buffer.size.0,
                    height: buffer.size.1,
                    y_offset: y.offset,
                    y_stride: y.stride,
                    uv_offset: uv.offset,
                    uv_stride: uv.stride,
                };
                import_nv12(&device, dmabuf).map(|imported| (imported, None))
            }
            (Some(_), 1) => {
                let plane = planes.pop().expect("plane count checked");
                // Keep a copy for direct scanout while the imported texture
                // owns the descriptor used by the compositor.
                let scan = plane.fd.try_clone().ok().map(|fd| {
                    (
                        DmabufPlane {
                            fd,
                            format: plane.format,
                            modifier: plane.modifier,
                            offset: plane.offset,
                            stride: plane.stride,
                        },
                        buffer.size,
                    )
                });
                import(
                    &device,
                    Dmabuf {
                        fd: plane.fd,
                        format: plane.format,
                        modifier: plane.modifier,
                        width: buffer.size.0,
                        height: buffer.size.1,
                        offset: plane.offset,
                        stride: plane.stride,
                    },
                )
                .map(|imported| (imported, scan))
            }
            _ => Err(livspeil_gpu_interop::ImportError::Planes),
        };
        match imported_result {
            Ok((imported, scan)) => {
                let (view, chroma) = match imported.format {
                    ImportedFormat::Rgb => (
                        imported
                            .texture
                            .create_view(&wgpu::TextureViewDescriptor::default()),
                        None,
                    ),
                    ImportedFormat::Nv12 => (
                        imported.texture.create_view(&wgpu::TextureViewDescriptor {
                            format: Some(wgpu::TextureFormat::R8Unorm),
                            aspect: wgpu::TextureAspect::Plane0,
                            ..Default::default()
                        }),
                        Some(imported.texture.create_view(&wgpu::TextureViewDescriptor {
                            format: Some(wgpu::TextureFormat::Rg8Unorm),
                            aspect: wgpu::TextureAspect::Plane1,
                            ..Default::default()
                        })),
                    ),
                };
                self.imported.insert(
                    id,
                    Imported {
                        texture: imported.texture,
                        view,
                        chroma,
                        opaque: imported.opaque,
                        scan,
                        format: imported.format,
                    },
                );
                Some(id)
            }
            Err(e) => {
                self.store.borrow_mut().counts.refused += 1;
                if self.refused.insert(id) {
                    tracing::warn!(window = window.0, error = %e, "GPU buffer import refused");
                }
                self.release_now(id, buffer.commit);
                None
            }
        }
    }

    /// Reproject the still-held standalone GPU source after a state-only
    /// geometry commit. The client has not supplied a new buffer, so the
    /// source remains valid; only the visible crop and destination metadata
    /// changed. This keeps a root-only `Keep` transition live instead of
    /// withholding the old source indefinitely.
    fn refresh_showing_gpu_layout(&mut self, window: WindowId, layout: SurfaceLayout) -> bool {
        let Some(id) = self.store.borrow().shows_gpu(window) else {
            return false;
        };
        let Some((device, queue)) = self.gpu.clone() else {
            return false;
        };
        let Some(imported) = self.imported.get(&id) else {
            return false;
        };
        let source_size = (imported.texture.width(), imported.texture.height());
        if !crop_is_within(layout.crop, source_size) {
            tracing::warn!(
                window = window.0,
                id,
                ?layout.crop,
                ?source_size,
                "rejecting invalid retained GPU crop"
            );
            return false;
        }
        let whole = layout.crop == Area::whole(source_size.0, source_size.1);
        let native_rgb = imported.format == ImportedFormat::Rgb;
        if whole && native_rgb {
            self.textures.remove(&window);
        } else if let Err(error) = self.copy(window, id, layout.crop, &device, &queue) {
            self.sync_blocked.insert(id);
            tracing::error!(window = window.0, id, %error, "cannot reproject retained GPU source");
            return false;
        }
        self.rendered_sizes.insert(window, layout.logical);
        self.rendered_layouts.insert(window, layout);
        true
    }

    /// Show GPU `buffer` in `window`: import it the first time, then draw
    /// it as it is, or copy the window's part when its geometry cuts it.
    /// What the window showed before goes back to its client.
    fn show_gpu(&mut self, window: WindowId, buffer: &GpuBuffer) -> bool {
        let Some((device, queue)) = self.gpu.clone() else {
            self.release_now(buffer.id, buffer.commit);
            return false;
        };
        let (id, commit) = (buffer.id, buffer.commit);
        if self.ensure_imported(window, buffer).is_none() {
            return false;
        }
        let before = self.store.borrow_mut().showing.remove(&window);
        let whole = buffer.crop == Area::whole(buffer.size.0, buffer.size.1);
        let native_rgb = self
            .imported
            .get(&id)
            .is_some_and(|imported| imported.format == ImportedFormat::Rgb);
        // The same buffer shown before is held by this newer commit too
        // (a release up to it gives back both).
        if whole && native_rgb {
            self.store.borrow_mut().showing.insert(window, (id, commit));
            self.textures.remove(&window);
        } else {
            match self.copy(window, id, buffer.crop, &device, &queue) {
                Ok(()) => self.release_after_gpu(id, commit),
                Err(error) => {
                    self.sync_blocked.insert(id);
                    self.store.borrow_mut().showing.insert(window, (id, commit));
                    tracing::error!(id, %error, "cannot synchronize cropped imported DMA-BUF");
                }
            }
        }
        if let Some((old, old_commit)) = before
            && old != id
        {
            self.release_after_gpu(old, old_commit);
        }
        self.rendered_sizes.insert(window, buffer.logical);
        self.rendered_layouts.insert(
            window,
            SurfaceLayout {
                crop: buffer.crop,
                logical: buffer.logical,
                opaque: buffer.opaque,
            },
        );
        true
    }

    /// Copy `crop` of imported buffer `id` into `window`'s texture.
    fn copy(
        &mut self,
        window: WindowId,
        id: u64,
        crop: Area,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
    ) -> Result<(), SyncError> {
        let Some(source) = self.imported.get(&id) else {
            return Ok(());
        };
        let (texture, format, opaque, source) = (
            source.texture.clone(),
            source.texture.format(),
            source.opaque,
            source.layer_source().ok_or(SyncError::Unsupported)?,
        );
        let target_format = if matches!(source, LayerSource::Nv12 { .. }) {
            wgpu::TextureFormat::Bgra8Unorm
        } else {
            format
        };
        let target_texture = {
            let Some((t, _)) =
                self.window_texture(window, (crop.width, crop.height), target_format)
            else {
                return Ok(());
            };
            t.opaque = opaque;
            t.texture.clone()
        };
        match source {
            LayerSource::Rgb(_) => {
                let acquire = acquire_sampled(device, &texture, ExternalSampledUse::Transfer)?;
                queue.submit([acquire]);
                let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("window part"),
                });
                encoder.copy_texture_to_texture(
                    wgpu::TexelCopyTextureInfo {
                        texture: &texture,
                        mip_level: 0,
                        origin: wgpu::Origin3d {
                            x: crop.x,
                            y: crop.y,
                            z: 0,
                        },
                        aspect: wgpu::TextureAspect::All,
                    },
                    target_texture.as_image_copy(),
                    wgpu::Extent3d {
                        width: crop.width,
                        height: crop.height,
                        depth_or_array_layers: 1,
                    },
                );
                queue.submit([encoder.finish()]);
                let release = release_sampled(device, &texture, ExternalSampledUse::Transfer)?;
                queue.submit([release]);
            }
            LayerSource::Nv12 { .. } => {
                let acquire = acquire_sampled(device, &texture, ExternalSampledUse::Fragment)?;
                queue.submit([acquire]);
                let crop_size = (texture.width(), texture.height());
                let layer = GpuLayer {
                    source,
                    rect: [0.0, 0.0, 1.0, 1.0],
                    uv: [
                        crop.x as f32 / crop_size.0 as f32,
                        crop.y as f32 / crop_size.1 as f32,
                        crop.width as f32 / crop_size.0 as f32,
                        crop.height as f32 / crop_size.1 as f32,
                    ],
                    opaque: true,
                };
                if let Some(composer) = &mut self.composer {
                    composer.render(device, queue, &target_texture, &[layer]);
                }
                let release = release_sampled(device, &texture, ExternalSampledUse::Fragment)?;
                queue.submit([release]);
            }
        }
        Ok(())
    }
}

impl SurfaceSource for Pictures {
    fn needs(&self) -> DeviceNeeds {
        DeviceNeeds {
            features: wgpu::Features::VULKAN_EXTERNAL_MEMORY_DMA_BUF
                | wgpu::Features::TEXTURE_FORMAT_NV12,
            limits: None,
        }
    }

    fn attach(&mut self, gpu: &SurfaceGpu<'_>) {
        self.gpu = Some((gpu.device.clone(), gpu.queue.clone()));
        let composer = FrameComposer::new(gpu.device, gpu.queue);
        let gpu_timing_supported = composer.gpu_timing_supported();
        self.composer = Some(composer);
        self.textures.clear();
        // A retained part is only as good as its texture: on a new device
        // the parts come again through `resend_all`.
        self.part_textures.clear();
        self.cached_parts.clear();
        self.resend_pending.clear();
        self.rendered_sizes.clear();
        self.rendered_layouts.clear();
        self.imported.clear();
        self.forgotten.clear();
        self.sampled.clear();
        self.sync_blocked.clear();
        let mut store = self.store.borrow_mut();
        store.counts.gpu_timing_supported = gpu_timing_supported;
        store.queue = Some(gpu.queue.clone());
        // What the old device showed is nobody's now.
        let shown: Vec<(u64, u64)> = store.showing.drain().map(|(_, s)| s).collect();
        for (id, commit) in shown {
            store.release(id, commit);
        }
        // Clients draw on the GPU when it imports their buffers; they are
        // told before any starts.
        match dmabuf_support(gpu.adapter, gpu.device) {
            Some(support) => store.send(ToFloor::Dmabuf {
                render_node: support.render_node,
                layouts: support
                    .layouts
                    .iter()
                    .map(|l| DmabufLayout {
                        format: l.format,
                        modifier: l.modifier,
                        plane_count: l.planes,
                        max_width: l.max.0,
                        max_height: l.max.1,
                    })
                    .collect(),
            }),
            None => tracing::warn!("GPU cannot import DMA-BUFs; clients use shared memory"),
        }
        // XWayland is started only after DMA-BUF negotiation, so clients
        // never observe a compositor that is not ready to import their GPU
        // buffers. Store::xwayland_ready starts the queued clients after the
        // asynchronous result arrives.
        if store.xwayland {
            store.send(ToFloor::StartXwayland);
        } else {
            // Native-only hosts have no XWayland result to release the
            // startup queue. Keep the same readiness boundary as the
            // XWayland path, but resolve it with no DISPLAY.
            store.xwayland_ready(None);
        }
        // Every window's picture comes again whole: those waiting when they
        // are drawn, the others when the Floor sends them.
        store.resend_all();
        drop(store);
        self.refresh_resident_storage();
    }

    fn begin_frame(&mut self) {
        if !self.sampled.is_empty() {
            tracing::warn!(
                count = self.sampled.len(),
                "discarding stale sampled DMA-BUF leases"
            );
            self.release_sampled_frame();
        }
    }

    fn picture(&mut self, _app: &mut App, request: SurfaceRequest) -> Option<SurfaceTexture> {
        let window = WindowId(request.id);
        // Windows gone and buffers destroyed first: the host asks only
        // for windows still laid out (a closed one during its close
        // animation), so the last window closed lets go too.
        self.tidy();
        let frame = {
            let mut store = self.store.borrow_mut();
            if !store.has(window) {
                return None;
            }
            store.take_frame(window)
        };
        let keep_only = frame.as_ref().is_some_and(|frame| {
            frame.is_root_only()
                && matches!(
                    frame.parts.first().map(|part| &part.content),
                    Some(SurfaceContent::Keep)
                )
        });
        let frame_logical_size = frame.as_ref().and_then(|frame| {
            frame
                .parts
                .iter()
                .find(|part| part.id == frame.root)
                .map(|part| part.layout.logical)
        });
        let frame_root = frame.as_ref().map(|frame| frame.root);
        // A window that was a tree keeps its root as a retained part: a
        // root-only frame keeping it is composed from that part, so parts
        // that left the window (a closed popup) leave the picture too.
        let compose_kept = keep_only
            && self.gpu.is_some()
            && frame_root.is_some_and(|root| self.cached_parts.contains_key(&(window, root)));
        let frame_root_layout = frame.as_ref().and_then(|frame| {
            frame
                .parts
                .iter()
                .find(|part| part.id == frame.root)
                .map(|part| part.layout)
        });
        if let Some(frame) = frame.as_ref() {
            let changed_parts = changed_surface_parts(frame);
            if changed_parts != 0 {
                let mut store = self.store.borrow_mut();
                store.counts.changed_surface_frames =
                    store.counts.changed_surface_frames.saturating_add(1);
                store.counts.changed_surface_parts = store
                    .counts
                    .changed_surface_parts
                    .saturating_add(changed_parts);
            }
        }
        let mut frame_returned = false;
        let mut frame_composed = false;
        let mut control_frame = None;
        let composed = if let Some(frame) = frame {
            frame_returned = true;
            if keep_only && !compose_kept {
                if let Some(layout) = frame_root_layout
                    && self
                        .rendered_layouts
                        .get(&window)
                        .is_some_and(|rendered| *rendered != layout)
                    && self.store.borrow().shows_gpu(window).is_some()
                {
                    let _ = self.refresh_showing_gpu_layout(window, layout);
                }
                control_frame = Some(frame);
                None
            } else if self.gpu.is_some() || self.frame_requires_gpu(window, &frame) {
                // With a GPU every tree is composed there: shared-memory
                // parts are uploaded where they changed into retained
                // per-part textures, nothing is blended on the CPU.
                let samples_client_buffers = self.frame_requires_gpu(window, &frame);
                let started = Instant::now();
                match self.compose_gpu_frame(window, &frame) {
                    Ok(()) => {
                        frame_composed = true;
                        let mut store = self.store.borrow_mut();
                        store.counts.gpu_compositions += 1;
                        store.counts.gpu_composition_cpu_ns = store
                            .counts
                            .gpu_composition_cpu_ns
                            .saturating_add(elapsed_nanos(started));
                    }
                    Err(error) => {
                        self.store.borrow_mut().counts.composition_failures += 1;
                        self.log_composition_failure(window, frame.generation, "gpu", error);
                        if matches!(error, CompositionError::MissingPart) {
                            self.request_resend(window);
                        }
                    }
                }
                if samples_client_buffers {
                    self.store.borrow().shown_frame_after_gpu(window, frame);
                } else {
                    // `write_texture` copied the pictures already: they can
                    // go back to their clients now.
                    self.store.borrow().shown_frame(window, frame);
                }
                None
            } else {
                let started = Instant::now();
                let composition = {
                    let mut store = self.store.borrow_mut();
                    store.compose_shm_frame(window, &frame)
                };
                let composed = match composition {
                    Ok(picture) => {
                        frame_composed = true;
                        let mut store = self.store.borrow_mut();
                        store.counts.shm_compositions += 1;
                        store.counts.shm_composition_cpu_ns = store
                            .counts
                            .shm_composition_cpu_ns
                            .saturating_add(elapsed_nanos(started));
                        Some(picture)
                    }
                    Err(error) => {
                        self.store.borrow_mut().counts.composition_failures += 1;
                        self.log_composition_failure(window, frame.generation, "shm", error);
                        None
                    }
                };
                self.store.borrow().shown_frame(window, frame);
                composed
            }
        } else {
            None
        };
        if frame_composed {
            // Only a tree that composed replaces the source shown so far: a
            // failed one keeps the last good picture on screen.
            self.retire_standalone(window);
            self.resend_pending.remove(&window);
        }
        let (fresh, gpu) = {
            let mut store = self.store.borrow_mut();
            let fresh = composed.is_none().then(|| store.take(window)).flatten();
            (fresh, store.take_gpu(window))
        };
        if fresh.is_some() || gpu.is_some() {
            // New root content shown alone replaces the tree's parts; the
            // Floor sends the root again with the next tree frame.
            self.clear_surface_cache(window);
        }
        if let Some(buffer) = &gpu {
            self.show_gpu(window, buffer);
        }
        if let Some(picture) = composed.as_ref().or(fresh.as_ref()) {
            self.upload(window, picture);
            if self.textures.contains_key(&window) {
                self.rendered_sizes.insert(window, picture.logical);
                // The Floor cropped this picture; Live applied no crop.
                self.rendered_layouts.remove(&window);
            }
            let shown = self.store.borrow_mut().showing.remove(&window);
            if let Some((id, commit)) = shown {
                self.release_after_gpu(id, commit);
            }
        }

        if let Some(frame) = control_frame {
            self.store.borrow().shown_frame(window, frame);
        }

        if composed.is_none() && !frame_returned {
            self.store.borrow().shown(window, fresh);
        }
        if frame_composed && let Some(size) = frame_logical_size {
            self.rendered_sizes.insert(window, size);
        }
        if frame_composed && let Some(layout) = frame_root_layout {
            if frame_root.is_some_and(|root| self.root_is_gpu_backed(window, root)) {
                self.rendered_layouts.insert(window, layout);
            } else {
                self.rendered_layouts.remove(&window);
            }
        }
        self.refresh_resident_storage();
        let rendered_layout = self.rendered_layouts.get(&window).copied();
        if !rendered_layout_is_current(frame_root_layout, rendered_layout) {
            tracing::trace!(
                window = window.0,
                ?frame_root_layout,
                ?rendered_layout,
                "withholding stale surface crop during geometry transition"
            );
            return self.withhold(window, Withheld::Crop);
        }
        let requested = self.store.borrow().size(window);
        let rendered = self.rendered_sizes.get(&window).copied();
        if !rendered_content_is_current(requested, rendered) {
            tracing::trace!(
                window = window.0,
                ?requested,
                ?rendered,
                "withholding stale surface texture during geometry transition"
            );
            return self.withhold(window, Withheld::Size);
        }
        let shown = self.store.borrow().shows_gpu(window);
        if let Some(id) = shown {
            if !self.prepare_sampled(id) {
                return self.withhold(window, Withheld::Import);
            }
            if let Some(i) = self.imported.get(&id) {
                return Some(SurfaceTexture {
                    view: i.view.clone(),
                    opaque: i.opaque,
                });
            }
        }
        self.textures.get(&window).map(|t| SurfaceTexture {
            view: t.view.clone(),
            opaque: t.opaque,
        })
    }

    fn end_frame(&mut self) {
        self.release_sampled_frame();
    }

    fn maintain(&mut self) {
        self.tidy();
    }
}

#[cfg(test)]
mod tests {
    use super::{
        CachedPart, PartLayout, ScreenHolds, Upload, apply_layout, blend_picture_scaled,
        cached_part_geometry, changed_surface_parts, composed_size, crop_is_within, layout_area,
        preserve_frame_dependencies, rendered_content_is_current, rendered_layout_is_current,
        scanout_geometry_eligible, should_log_composition_failure,
    };
    use livspeil_floor::server::{
        Area, GpuBuffer, Picture, SurfaceContent, SurfaceFrame, SurfaceLayout, SurfacePart,
        SurfacePartId,
    };

    #[test]
    fn retained_gpu_layout_updates_without_changing_its_lease() {
        let layout = SurfaceLayout {
            crop: Area {
                x: 12,
                y: 8,
                width: 320,
                height: 180,
            },
            logical: (640, 360),
            opaque: true,
        };
        let cached = apply_layout(
            CachedPart::Snapshot {
                source_size: (1920, 1080),
                crop: Area::whole(1920, 1080),
                logical: (1920, 1080),
                opaque: false,
            },
            layout,
        );
        assert_eq!(cached_part_geometry(cached), ((320, 180), (640, 360), true));
        assert!(matches!(
            cached,
            CachedPart::Snapshot {
                source_size: (1920, 1080),
                ..
            }
        ));
    }

    #[test]
    fn a_buffer_on_the_screen_goes_back_only_once_the_screen_lets_go() {
        let mut s = ScreenHolds::default();
        // Not on the screen: given back at once.
        assert!(!s.keep(1, 3));
        s.hold(1);
        assert!(s.holds(1));
        // Replaced in its window twice while shown: kept, the last commit.
        assert!(s.keep(1, 3));
        assert!(s.keep(1, 5));
        assert!(s.keep(1, 4));
        assert!(!s.keep(2, 1), "another buffer is not held");
        assert_eq!(s.let_go(1, false), Some(5));
        assert!(!s.holds(1));
        assert!(!s.keep(1, 6), "let go: at once again");
        // Let go while its window still shows it: nothing to give back.
        s.hold(2);
        assert_eq!(s.let_go(2, true), None);
        assert!(s.refused.contains(&2));
        assert_eq!(s.held(), Vec::<u64>::new());
    }
    #[test]
    fn only_what_changed_is_uploaded_from_where_it_is() {
        let area = Area {
            x: 10,
            y: 20,
            width: 30,
            height: 5,
        };
        assert_eq!(
            Upload::of(area, (480, 300)),
            Some(Upload {
                x: 10,
                y: 20,
                width: 30,
                height: 5,
                // Row 20 of 480 pixels, then 10 pixels, 4 bytes each.
                offset: (20 * 480 + 10) * 4,
            })
        );
        // Clipped to the picture; nothing when nothing is left.
        let past = Area {
            x: 470,
            y: 295,
            width: 30,
            height: 30,
        };
        assert_eq!(
            Upload::of(past, (480, 300)).map(|u| (u.width, u.height)),
            Some((10, 5))
        );
        assert_eq!(Upload::of(Area::EMPTY, (480, 300)), None);
        assert_eq!(Upload::of(Area { x: 480, ..area }, (480, 300)), None);
    }

    #[test]
    fn surface_parts_blend_with_clipping_and_premultiplied_alpha() {
        let mut destination = Picture::new(2, 2);
        let mut source = Picture::new(2, 2);
        source.pixels = vec![
            10, 20, 30, 255, // top-left
            40, 50, 60, 128, // top-right
            70, 80, 90, 255, // bottom-left
            100, 110, 120, 255,
        ];
        blend_picture_scaled(&mut destination, &source, -1, -1, 2, 2);
        assert_eq!(&destination.pixels[0..4], &[100, 110, 120, 255]);
    }

    #[test]
    fn surface_part_is_scaled_from_its_logical_size() {
        let mut destination = Picture::new(2, 2);
        let mut source = Picture::new(1, 1);
        source.logical = (1, 1);
        source.pixels = vec![10, 20, 30, 255];
        let size = composed_size(source.logical, (2, 2), (1, 1));
        blend_picture_scaled(&mut destination, &source, 0, 0, size.0, size.1);
        assert_eq!(
            destination.pixels,
            vec![
                10, 20, 30, 255, 10, 20, 30, 255, 10, 20, 30, 255, 10, 20, 30, 255,
            ]
        );
    }

    #[test]
    fn opaque_surface_parts_ignore_the_unused_alpha_byte() {
        let mut destination = Picture::new(1, 1);
        let mut source = Picture::new(1, 1);
        source.opaque = true;
        source.pixels = vec![10, 20, 30, 0];
        blend_picture_scaled(&mut destination, &source, 0, 0, 1, 1);
        assert_eq!(destination.pixels, vec![10, 20, 30, 255]);
    }

    #[test]
    fn direct_scanout_requires_an_opaque_whole_buffer_at_output_size() {
        let mut buffer = GpuBuffer {
            id: 1,
            commit: 1,
            planes: None,
            size: (4, 4),
            crop: Area::whole(4, 4),
            logical: (4, 4),
            opaque: true,
        };
        assert!(scanout_geometry_eligible(&buffer, (4, 4)));

        buffer.crop = Area {
            x: 1,
            y: 0,
            width: 3,
            height: 4,
        };
        assert!(!scanout_geometry_eligible(&buffer, (4, 4)));
        buffer.crop = Area::whole(4, 4);
        buffer.opaque = false;
        assert!(!scanout_geometry_eligible(&buffer, (4, 4)));
        buffer.opaque = true;
        assert!(!scanout_geometry_eligible(&buffer, (5, 4)));
    }

    #[test]
    fn stale_rendered_content_is_rejected_during_a_size_transition() {
        assert!(rendered_content_is_current(None, None));
        assert!(rendered_content_is_current(
            Some((480, 300)),
            Some((480, 300))
        ));
        assert!(!rendered_content_is_current(
            Some((1920, 1080)),
            Some((480, 300))
        ));
        assert!(!rendered_content_is_current(Some((480, 300)), None));
    }

    #[test]
    fn stale_rendered_layout_is_rejected_during_a_crop_transition() {
        let old = SurfaceLayout {
            crop: Area::whole(480, 300),
            logical: (480, 300),
            opaque: true,
        };
        let moved = SurfaceLayout {
            crop: Area {
                x: 20,
                y: 12,
                width: 480,
                height: 300,
            },
            logical: (480, 300),
            opaque: true,
        };

        assert!(rendered_layout_is_current(None, None));
        assert!(rendered_layout_is_current(Some(old), Some(old)));
        assert!(!rendered_layout_is_current(Some(moved), Some(old)));
        // No crop applied in Live (a picture the Floor cropped): only the
        // logical size decides, so a control frame never blanks it.
        assert!(rendered_layout_is_current(Some(moved), None));
    }

    #[test]
    fn retained_gpu_crops_must_stay_inside_the_imported_source() {
        let source = (1920, 1080);
        assert!(crop_is_within(Area::whole(1920, 1080), source));
        assert!(crop_is_within(
            Area {
                x: 20,
                y: 12,
                width: 1132,
                height: 744,
            },
            source,
        ));
        assert!(!crop_is_within(
            Area {
                x: 1900,
                y: 0,
                width: 21,
                height: 10,
            },
            source,
        ));
        assert!(!crop_is_within(Area::EMPTY, source));
    }

    #[test]
    fn surface_part_damage_is_clipped_to_the_composed_picture() {
        let layout = PartLayout {
            x: -3,
            y: 2,
            width: 8,
            height: 5,
            opaque: false,
        };
        assert_eq!(
            layout_area(layout, 4, 4),
            Area {
                x: 0,
                y: 2,
                width: 4,
                height: 2,
            }
        );
    }

    #[test]
    fn composition_failure_logging_uses_exponential_backoff() {
        let logged: Vec<_> = (1..=32)
            .filter(|count| should_log_composition_failure(*count))
            .collect();
        assert_eq!(logged, [1, 2, 3, 4, 8, 16, 32]);
        assert!(!should_log_composition_failure(5));
        assert!(!should_log_composition_failure(31));
    }

    #[test]
    fn composition_warning_volume_stays_bounded_for_a_hostile_window() {
        let logged = (1..=1_000_000)
            .filter(|count| should_log_composition_failure(*count))
            .count();
        assert!(logged <= 24, "warning sample grew to {logged} entries");
    }

    #[test]
    fn changed_surface_parts_excludes_retained_content() {
        let layout = SurfaceLayout {
            crop: Area::whole(4, 4),
            logical: (4, 4),
            opaque: false,
        };
        let frame = SurfaceFrame {
            generation: 1,
            root: SurfacePartId(1),
            parts: vec![
                SurfacePart {
                    id: SurfacePartId(1),
                    offset: (0, 0),
                    layout,
                    content: SurfaceContent::Picture(Picture::new(4, 4)),
                },
                SurfacePart {
                    id: SurfacePartId(2),
                    offset: (4, 0),
                    layout,
                    content: SurfaceContent::Keep,
                },
            ],
        };
        assert_eq!(changed_surface_parts(&frame), 1);
    }

    #[test]
    fn pending_frame_replacement_transfers_shm_and_gpu_dependencies_once() {
        let layout = SurfaceLayout {
            crop: Area::whole(4, 4),
            logical: (4, 4),
            opaque: true,
        };
        let gpu = GpuBuffer {
            id: 9,
            commit: 3,
            planes: None,
            size: (4, 4),
            crop: layout.crop,
            logical: layout.logical,
            opaque: layout.opaque,
        };
        let mut previous = SurfaceFrame {
            generation: 1,
            root: SurfacePartId(1),
            parts: vec![
                SurfacePart {
                    id: SurfacePartId(1),
                    offset: (0, 0),
                    layout,
                    content: SurfaceContent::Picture(Picture::new(4, 4)),
                },
                SurfacePart {
                    id: SurfacePartId(2),
                    offset: (4, 0),
                    layout,
                    content: SurfaceContent::Buffer(gpu),
                },
            ],
        };
        let mut next = SurfaceFrame {
            generation: 2,
            root: SurfacePartId(1),
            parts: vec![
                SurfacePart {
                    id: SurfacePartId(1),
                    offset: (0, 0),
                    layout,
                    content: SurfaceContent::Keep,
                },
                SurfacePart {
                    id: SurfacePartId(2),
                    offset: (4, 0),
                    layout,
                    content: SurfaceContent::Keep,
                },
            ],
        };

        preserve_frame_dependencies(&mut previous, &mut next);

        assert!(
            previous
                .parts
                .iter()
                .all(|part| matches!(part.content, SurfaceContent::Keep)),
            "the returned frame must not retain release ownership"
        );
        assert!(matches!(next.parts[0].content, SurfaceContent::Picture(_)));
        let SurfaceContent::Buffer(buffer) = &next.parts[1].content else {
            panic!("the replacement dropped the DMA-BUF dependency");
        };
        assert_eq!((buffer.id, buffer.commit), (9, 3));
    }
}
