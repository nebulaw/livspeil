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
        SurfaceLayout, SurfacePart, SurfacePartId, ToFloor, WindowId,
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

use crate::debug::{Health, PartEvidence, SourceKind, SurfaceEvidence, Target, UvRect};
use crate::launcher::bounded_log_text;
use crate::nested::{Children, LaunchGate};

mod compose;
mod composer;
mod lease;
mod source;
mod store;

use store::*;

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
    /// The frame waiting for each window, root-only or a tree: at most
    /// one, owned until the window is drawn, then given back.
    frames: HashMap<WindowId, SurfaceFrame>,
    /// Windows whose latest protocol state is represented by a complete
    /// surface-tree frame rather than the legacy root-only path.
    tree_windows: HashSet<WindowId>,
    /// How many parts each window's last frame had (for the debug log).
    part_counts: HashMap<WindowId, usize>,
    /// Last composed SHM content for parts that may be kept by a later frame.
    frame_parts: HashMap<WindowId, HashMap<SurfacePartId, Picture>>,
    /// Last layout metadata used to invalidate moved or removed parts.
    frame_layouts: HashMap<WindowId, HashMap<SurfacePartId, PartLayout>>,
    /// Planes of GPU buffers not imported yet, by buffer number.
    planes: HashMap<u64, Vec<DmabufPlane>>,
    /// Destroyed buffers whose planes stay because a waiting frame names
    /// them ([`Store::forget`]).
    forgotten_planes: HashSet<u64>,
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

fn pending_source(frame: &SurfaceFrame) -> SourceKind {
    let has_picture = frame
        .parts
        .iter()
        .any(|part| matches!(part.content, SurfaceContent::Picture(_)));
    let has_buffer = frame
        .parts
        .iter()
        .any(|part| matches!(part.content, SurfaceContent::Buffer(_)));
    match (has_picture, has_buffer) {
        (false, false) => SourceKind::Unknown,
        (true, false) => SourceKind::SharedMemory,
        (false, true) => SourceKind::DmaBuf,
        (true, true) => SourceKind::Composed,
    }
}

fn pending_buffer_id(frame: &SurfaceFrame) -> Option<u64> {
    frame.parts.iter().find_map(|part| match &part.content {
        SurfaceContent::Buffer(buffer) => Some(buffer.id),
        SurfaceContent::Keep | SurfaceContent::Picture(_) => None,
    })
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
    diagnostics: Rc<RefCell<crate::debug::HostSnapshot>>,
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
    /// The parts of each window's last traced composition (debug log).
    traced_parts: HashMap<WindowId, Vec<SurfacePartId>>,
    /// How many pictures of each part were traced (the first few are).
    traced_pictures: HashMap<(WindowId, SurfacePartId), u8>,
    /// The latest bounded source evidence for each surface tree.
    part_evidence: HashMap<WindowId, Vec<PartEvidence>>,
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
        store.frames.contains_key(&window)
    }

    /// Return the exact Floor generation represented by `surface`'s current
    /// retained content. The session host uses this only when it records an
    /// output submission; the driver's later `Shown` event closes the chain.
    pub(crate) fn presentation_generation(&self, window: WindowId) -> Option<u64> {
        self.store.borrow().generation(window)
    }

    pub(crate) fn new(
        store: Rc<RefCell<Store>>,
        diagnostics: Rc<RefCell<crate::debug::HostSnapshot>>,
    ) -> Self {
        let pictures = Pictures {
            store,
            diagnostics,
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
            traced_parts: HashMap::new(),
            traced_pictures: HashMap::new(),
            part_evidence: HashMap::new(),
            resend_pending: HashSet::new(),
        };
        pictures.publish_diagnostics();
        pictures
    }

    /// Publish a bounded, value-only view of the host boundary.  This is
    /// deliberately a pull from the renderer's current state: no GPU object,
    /// client buffer or Floor object crosses into the debugger.
    pub(crate) fn publish_diagnostics(&self) {
        let mut surfaces = {
            let store = self.store.borrow();
            let mut windows: Vec<_> = store
                .surfaces
                .iter()
                .map(|(window, surface)| (*surface, *window))
                .collect();
            windows.sort_unstable_by_key(|(surface, _)| *surface);
            windows
                .into_iter()
                .take(crate::debug::LAYER_CAPACITY)
                .map(|(surface, window)| {
                    let pending = store.frames.get(&window);
                    let pending_source = pending.map(pending_source);
                    let showing_id = store.showing.get(&window).map(|(id, _)| *id);
                    let source = if showing_id.is_some() {
                        SourceKind::DmaBuf
                    } else if self.has_cached_parts(window) {
                        SourceKind::Composed
                    } else if self.textures.contains_key(&window) {
                        SourceKind::SharedMemory
                    } else {
                        pending_source.unwrap_or_default()
                    };
                    let logical_size = store.sizes.get(&window).copied();
                    let rendered_size = self.rendered_sizes.get(&window).copied();
                    let rendered_layout = self.rendered_layouts.get(&window).copied();
                    let pending_layout = pending.and_then(|frame| {
                        frame
                            .parts
                            .iter()
                            .find(|part| part.id == frame.root)
                            .map(|part| part.layout)
                    });
                    let layout = rendered_layout.or(pending_layout);
                    let opaque = showing_id
                        .and_then(|id| self.imported.get(&id).map(|image| image.opaque))
                        .or_else(|| self.textures.get(&window).map(|texture| texture.opaque))
                        .or_else(|| layout.map(|layout| layout.opaque));
                    let blocked = showing_id.is_some_and(|id| self.sync_blocked.contains(&id))
                        || pending.and_then(pending_buffer_id).is_some_and(|id| {
                            self.refused.contains(&id) || self.sync_blocked.contains(&id)
                        });
                    let ready = self.textures.contains_key(&window) || showing_id.is_some();
                    let geometry_current = logical_size.is_none()
                        || rendered_size.is_none()
                        || logical_size == rendered_size;
                    let health = if blocked {
                        Health::Error
                    } else if pending.is_some() || !ready || !geometry_current {
                        Health::Waiting
                    } else {
                        Health::Healthy
                    };
                    SurfaceEvidence {
                        target: Target::Surface(surface),
                        host_id: window.0,
                        source,
                        generation: store.generations.get(&window).copied(),
                        logical_size,
                        rendered_size,
                        crop: layout.map(|layout| {
                            (
                                layout.crop.x,
                                layout.crop.y,
                                layout.crop.width,
                                layout.crop.height,
                            )
                        }),
                        opaque,
                        pending: pending.is_some(),
                        showing: showing_id.is_some(),
                        texture: self.textures.contains_key(&window),
                        health,
                        parts: self.part_evidence.get(&window).cloned().unwrap_or_default(),
                    }
                })
                .collect::<Vec<_>>()
        };
        surfaces.shrink_to_fit();
        let store = self.store.borrow();
        let counts = store.counts();
        let mut diagnostics = self.diagnostics.borrow_mut();
        diagnostics.backend = "Floor/Pictures".to_owned();
        diagnostics.attached = self.gpu.is_some();
        diagnostics.known_windows = store.known.len();
        diagnostics.waiting_windows = store.frames.len();
        diagnostics.showing_windows = store.showing.len();
        diagnostics.imported_buffers = self.imported.len();
        diagnostics.import_refused_buffers = self.refused.len();
        diagnostics.scanout_refused_buffers = self.screen.refused.len();
        diagnostics.sync_blocked_buffers = self.sync_blocked.len();
        diagnostics.held_scanout_buffers = self.screen.on.len();
        diagnostics.gpu_timing_supported = counts.gpu_timing_supported;
        diagnostics.gpu_compositions = counts.gpu_compositions;
        diagnostics.shm_compositions = counts.shm_compositions;
        diagnostics.composition_failures = counts.composition_failures;
        diagnostics.withheld_crop = counts.withheld.crop;
        diagnostics.withheld_size = counts.withheld.size;
        diagnostics.withheld_import = counts.withheld.import;
        diagnostics.resident_texture_bytes = counts.resident_texture_bytes;
        diagnostics.peak_resident_texture_bytes = counts.peak_resident_texture_bytes;
        diagnostics.surfaces = surfaces;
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
            // this check happened after taking it, a failed fallback copy
            // could consume the only client frame that can still be drawn.
            let candidate = store.pending_root_buffer(window)?;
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
            store.take_root_buffer(window)
        };
        if let Some((buffer, mut frame)) = gpu {
            // Direct scanout does not call `picture`: its frame goes back
            // here, once the imported buffer is accepted into the retained
            // source (the showing holds the buffer). One that cannot be
            // shown goes back with its buffer.
            if !self.show_gpu(window, &buffer) {
                if let Some(part) = frame.parts.first_mut() {
                    part.content = SurfaceContent::Buffer(buffer);
                }
                self.store.borrow_mut().give_back(window, frame);
                return None;
            }
            self.store.borrow().shown_frame(window, frame);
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
        self.publish_diagnostics();
    }

    /// A new screen: the old one let go of every buffer it held (it
    /// is gone with its flips).
    pub fn all_off_screen(&mut self) {
        for id in self.screen.held() {
            self.off_screen(id, false);
        }
    }

    /// End every output-owned boundary before a physical-session pause:
    /// the screen lets go of what it scanned out. Frames keep arriving and
    /// wait in the store, one per window, as when the host is busy: Live
    /// holds every part a later frame keeps, and clients get no frame
    /// callbacks (so they stop drawing) until the host draws again.
    pub fn pause(&mut self) {
        self.release_sampled_frame();
        self.all_off_screen();
        self.tidy();
    }

    /// Re-enter the content flow after a physical-session pause: the
    /// frames that waited are drawn by the next host frame, and the
    /// textures Live kept are still valid, so nothing is asked again.
    pub fn resume(&mut self) {
        self.tidy();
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
            self.traced_parts.remove(&w);
            self.traced_pictures.retain(|(window, _), _| *window != w);
            self.part_evidence.remove(&w);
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
            let waiting = self.store.borrow().names_buffer(id);
            if shown || cached || waiting {
                self.forgotten.insert(id);
            } else {
                self.imported.remove(&id);
            }
        }
        self.store.borrow_mut().prune_forgotten_planes();
        self.refresh_resident_storage();
        self.publish_diagnostics();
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

#[cfg(test)]
mod tests {
    use super::compose::{apply_layout, cached_part_geometry};
    use super::{
        CachedPart, PartLayout, ScreenHolds, SourceKind, Upload, blend_picture_scaled,
        changed_surface_parts, composed_size, crop_is_within, layout_area, pending_buffer_id,
        pending_source, preserve_frame_dependencies, rendered_content_is_current,
        rendered_layout_is_current, scanout_geometry_eligible, should_log_composition_failure,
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
    fn pending_frame_evidence_distinguishes_sources_and_buffers() {
        let layout = SurfaceLayout {
            crop: Area::whole(4, 4),
            logical: (4, 4),
            opaque: true,
        };
        let picture_frame = SurfaceFrame {
            generation: 1,
            root: SurfacePartId(1),
            parts: vec![SurfacePart {
                id: SurfacePartId(1),
                offset: (0, 0),
                layout,
                content: SurfaceContent::Picture(Picture::new(4, 4)),
            }],
        };
        assert_eq!(pending_source(&picture_frame), SourceKind::SharedMemory);
        assert_eq!(pending_buffer_id(&picture_frame), None);

        let buffer_frame = SurfaceFrame {
            generation: 2,
            root: SurfacePartId(1),
            parts: vec![SurfacePart {
                id: SurfacePartId(1),
                offset: (0, 0),
                layout,
                content: SurfaceContent::Buffer(GpuBuffer {
                    id: 7,
                    commit: 1,
                    planes: None,
                    size: (4, 4),
                    crop: layout.crop,
                    logical: layout.logical,
                    opaque: true,
                }),
            }],
        };
        assert_eq!(pending_source(&buffer_frame), SourceKind::DmaBuf);
        assert_eq!(pending_buffer_id(&buffer_frame), Some(7));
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
