// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The host's [`SurfaceSource`]: one picture per window per frame.

use super::*;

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
        self.publish_diagnostics();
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
        self.note_part_evidence(window, frame.as_ref());
        let facts = self.frame_facts(window, frame.as_ref());
        let frame_returned = frame.is_some();
        let consumed = match frame {
            Some(frame) => self.consume_frame(window, frame, facts),
            None => Consumed::default(),
        };
        let composed_layout = facts.root_layout.filter(|_| consumed.composed_frame);
        if consumed.composed_frame {
            // Only a tree that composed replaces the source shown so far: a
            // failed one keeps the last good picture on screen.
            self.retire_standalone(window);
            self.resend_pending.remove(&window);
        }
        // A root shown alone was laid out by its own content (an upload, or
        // the GPU buffer's crop), not by a composition's layout.
        let root_layout = facts.root_layout.filter(|_| consumed.alone.is_none());
        self.show_root_content(window, consumed, frame_returned);
        if let Some(layout) = composed_layout {
            self.note_rendered(window, facts.root, layout);
        }
        self.refresh_resident_storage();
        let texture = self.current_texture(window, root_layout);
        self.publish_diagnostics();
        texture
    }

    fn end_frame(&mut self) {
        self.release_sampled_frame();
    }

    fn maintain(&mut self) {
        self.tidy();
        self.publish_diagnostics();
    }
}

fn area_tuple(area: Area) -> (u32, u32, u32, u32) {
    (area.x, area.y, area.width, area.height)
}

fn sample_alpha(picture: &Picture, budget: &mut usize) -> Option<(u16, u32)> {
    if picture.opaque || *budget == 0 {
        return None;
    }
    let mut sampled = 0u32;
    let mut visible = 0u32;
    for pixel in picture
        .pixels
        .as_chunks::<4>()
        .0
        .iter()
        .step_by(61)
        .take(*budget)
    {
        sampled = sampled.saturating_add(1);
        visible = visible.saturating_add(u32::from(pixel[3] != 0));
    }
    *budget = (*budget).saturating_sub(usize::try_from(sampled).unwrap_or(usize::MAX));
    if sampled == 0 {
        None
    } else {
        let per_mille = visible
            .saturating_mul(1000)
            .checked_div(sampled)
            .unwrap_or(0)
            .min(1000);
        Some((u16::try_from(per_mille).unwrap_or(1000), sampled))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn alpha_probe_is_bounded_and_ignores_opaque_sources() {
        let mut picture = Picture::new(128, 128);
        picture.opaque = false;
        picture
            .pixels
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .for_each(|pixel| {
                pixel[3] = 255;
            });
        let mut budget = 3;
        assert_eq!(sample_alpha(&picture, &mut budget), Some((1000, 3)));
        assert_eq!(budget, 0);

        picture.opaque = true;
        let mut budget = 3;
        assert_eq!(sample_alpha(&picture, &mut budget), None);
        assert_eq!(budget, 3);
    }

    #[test]
    fn normalized_uv_is_clamped_to_the_source() {
        assert_eq!(
            normalized_uv(
                Area {
                    x: 10,
                    y: 20,
                    width: 40,
                    height: 60,
                },
                (100, 200),
            ),
            Some(UvRect {
                left: 100,
                top: 100,
                right: 500,
                bottom: 400,
            })
        );
        assert_eq!(
            normalized_uv(
                Area {
                    x: 90,
                    y: 190,
                    width: 40,
                    height: 40,
                },
                (100, 200),
            ),
            Some(UvRect {
                left: 900,
                top: 950,
                right: 1000,
                bottom: 1000,
            })
        );
    }
}

/// What a frame taken for a window says, read once before it is consumed.
#[derive(Clone, Copy, Debug, Default)]
struct FrameFacts {
    /// A root-only frame that keeps the root: no new content.
    keep_only: bool,
    /// A kept root Live retains as a tree part: composed from that part,
    /// so parts that left the window (a closed popup) leave the picture.
    compose_kept: bool,
    /// The frame's root part and its layout.
    root: Option<SurfacePartId>,
    root_layout: Option<SurfaceLayout>,
}

/// What consuming a frame produced.
#[derive(Debug, Default)]
struct Consumed {
    /// The CPU compositor's picture of the tree, to upload.
    picture: Option<Picture>,
    /// The tree composed (on the GPU or the CPU).
    composed_frame: bool,
    /// A keep-only frame, returned after the root content is settled.
    control: Option<SurfaceFrame>,
    /// A root-only frame with new content, shown alone (uploaded, or the
    /// GPU buffer shown as it is) and then given back.
    alone: Option<SurfaceFrame>,
}

impl Pictures {
    /// Keep a small, detached description of the latest tree parts.  Alpha
    /// sampling is bounded per host frame and only applies to SHM pictures;
    /// DMA-BUF alpha remains represented by its protocol opacity metadata
    /// until a safe readback probe exists.
    fn note_part_evidence(&mut self, window: WindowId, frame: Option<&SurfaceFrame>) {
        const PART_CAPACITY: usize = 128;
        const ALPHA_SAMPLE_BUDGET: usize = 16_384;
        let Some(frame) = frame else {
            return;
        };
        let capture_pixel_samples = self.diagnostics.borrow().capture_pixel_samples;
        let mut budget = ALPHA_SAMPLE_BUDGET;
        let parts = frame
            .parts
            .iter()
            .take(PART_CAPACITY)
            .map(|part| {
                let (source, source_size, alpha, changed) = match &part.content {
                    SurfaceContent::Keep => (
                        SourceKind::Composed,
                        self.cached_source_size(window, part.id),
                        None,
                        None,
                    ),
                    SurfaceContent::Picture(picture) => (
                        SourceKind::SharedMemory,
                        Some((picture.width, picture.height)),
                        capture_pixel_samples
                            .then(|| sample_alpha(picture, &mut budget))
                            .flatten(),
                        (!picture.changed.is_empty()).then_some(area_tuple(picture.changed)),
                    ),
                    SurfaceContent::Buffer(buffer) => {
                        (SourceKind::DmaBuf, Some(buffer.size), None, None)
                    }
                };
                PartEvidence {
                    id: part.id.0,
                    offset: part.offset,
                    source,
                    logical_size: part.layout.logical,
                    crop: area_tuple(part.layout.crop),
                    opaque: part.layout.opaque,
                    changed,
                    uv: source_size.and_then(|size| normalized_uv(part.layout.crop, size)),
                    alpha_visible_per_mille: alpha.map(|(visible, _)| visible),
                    sampled_pixels: alpha.map_or(0, |(_, sampled)| sampled),
                }
            })
            .collect();
        self.part_evidence.insert(window, parts);
    }

    fn cached_source_size(&self, window: WindowId, part: SurfacePartId) -> Option<(u32, u32)> {
        match self.cached_parts.get(&(window, part)).copied()? {
            CachedPart::Shm { size, .. } | CachedPart::Dmabuf { size, .. } => Some(size),
            CachedPart::Snapshot { source_size, .. } => Some(source_size),
        }
    }

    fn frame_facts(&self, window: WindowId, frame: Option<&SurfaceFrame>) -> FrameFacts {
        let Some(frame) = frame else {
            return FrameFacts::default();
        };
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
        let keep_only = frame.is_root_only()
            && matches!(
                frame.parts.first().map(|part| &part.content),
                Some(SurfaceContent::Keep)
            );
        FrameFacts {
            keep_only,
            compose_kept: keep_only
                && self.gpu.is_some()
                && self.cached_parts.contains_key(&(window, frame.root)),
            root: Some(frame.root),
            root_layout: frame
                .parts
                .iter()
                .find(|part| part.id == frame.root)
                .map(|part| part.layout),
        }
    }

    /// Compose or set aside the frame taken for `window`, returning it to
    /// the Floor when its content has been read.
    fn consume_frame(
        &mut self,
        window: WindowId,
        frame: SurfaceFrame,
        facts: FrameFacts,
    ) -> Consumed {
        if facts.keep_only && !facts.compose_kept {
            if let Some(layout) = facts.root_layout
                && self
                    .rendered_layouts
                    .get(&window)
                    .is_some_and(|rendered| *rendered != layout)
                && self.store.borrow().shows_gpu(window).is_some()
            {
                let _ = self.refresh_showing_gpu_layout(window, layout);
            }
            return Consumed {
                control: Some(frame),
                ..Consumed::default()
            };
        }
        if frame
            .alone()
            .is_some_and(|root| !matches!(root.content, SurfaceContent::Keep))
        {
            return Consumed {
                alone: Some(frame),
                ..Consumed::default()
            };
        }
        if self.gpu.is_some() || self.frame_requires_gpu(window, &frame) {
            return Consumed {
                composed_frame: self.compose_frame_on_gpu(window, frame),
                ..Consumed::default()
            };
        }
        let picture = self.compose_frame_on_cpu(window, &frame);
        self.store.borrow().shown_frame(window, frame);
        Consumed {
            composed_frame: picture.is_some(),
            picture,
            ..Consumed::default()
        }
    }

    /// With a GPU every tree is composed there: shared-memory parts are
    /// uploaded where they changed into retained per-part textures,
    /// nothing is blended on the CPU. Returns whether it composed.
    fn compose_frame_on_gpu(&mut self, window: WindowId, frame: SurfaceFrame) -> bool {
        self.trace_parts(window, &frame);
        self.trace_pictures(window, &frame);
        let samples_client_buffers = self.frame_requires_gpu(window, &frame);
        let started = Instant::now();
        let composed = match self.compose_gpu_frame(window, &frame) {
            Ok(()) => {
                let mut store = self.store.borrow_mut();
                store.counts.gpu_compositions += 1;
                store.counts.gpu_composition_cpu_ns = store
                    .counts
                    .gpu_composition_cpu_ns
                    .saturating_add(elapsed_nanos(started));
                true
            }
            Err(error) => {
                self.store.borrow_mut().counts.composition_failures += 1;
                self.log_composition_failure(window, frame.generation, "gpu", error);
                if matches!(error, CompositionError::MissingPart) {
                    self.request_resend(window);
                }
                false
            }
        };
        if samples_client_buffers {
            self.store.borrow().shown_frame_after_gpu(window, frame);
        } else {
            // `write_texture` copied the pictures already: they can go back
            // to their clients now.
            self.store.borrow().shown_frame(window, frame);
        }
        composed
    }

    /// At debug level, what a composition holds when its set of parts
    /// changed (a menu opening or closing): each part's place, content
    /// kind, crop and size. Once per change, so the log stays small.
    fn trace_parts(&mut self, window: WindowId, frame: &SurfaceFrame) {
        if !tracing::enabled!(tracing::Level::DEBUG) {
            return;
        }
        let ids: Vec<SurfacePartId> = frame.parts.iter().map(|part| part.id).collect();
        if self.traced_parts.get(&window) == Some(&ids) {
            return;
        }
        let parts: Vec<String> = frame
            .parts
            .iter()
            .map(|part| {
                let content = match &part.content {
                    SurfaceContent::Keep => "keep".to_owned(),
                    SurfaceContent::Picture(p) => {
                        format!("picture {}x{}", p.width, p.height)
                    }
                    SurfaceContent::Buffer(b) => {
                        format!("buffer {:?} crop {:?}", b.size, b.crop)
                    }
                };
                format!(
                    "{:?} at {:?} {content} crop {:?} logical {:?} opaque {}",
                    part.id, part.offset, part.layout.crop, part.layout.logical, part.layout.opaque
                )
            })
            .collect();
        tracing::debug!(
            window = window.0,
            generation = frame.generation,
            ?parts,
            "composing parts"
        );
        self.traced_parts.insert(window, ids);
    }

    /// At debug level, the first few shared-memory pictures of each part:
    /// how much of each is visible (sampled pixels with alpha) and what
    /// changed, to tell a transparent picture from one not drawn.
    fn trace_pictures(&mut self, window: WindowId, frame: &SurfaceFrame) {
        const TRACED: u8 = 5;
        if !tracing::enabled!(tracing::Level::DEBUG) {
            return;
        }
        for part in &frame.parts {
            let SurfaceContent::Picture(picture) = &part.content else {
                continue;
            };
            let count = self.traced_pictures.entry((window, part.id)).or_default();
            if *count >= TRACED {
                continue;
            }
            *count += 1;
            // Every 61st pixel's alpha (a prime stride, so rows do not alias).
            let (mut sampled, mut visible) = (0u32, 0u32);
            for pixel in picture.pixels.as_chunks::<4>().0.iter().step_by(61) {
                sampled += 1;
                visible += u32::from(pixel[3] != 0);
            }
            tracing::debug!(
                window = window.0,
                generation = frame.generation,
                part = ?part.id,
                size = ?(picture.width, picture.height),
                changed = ?picture.changed,
                visible_per_mille = visible * 1000 / sampled.max(1),
                "part picture"
            );
        }
    }

    /// Hosts without a GPU blend the tree on the CPU.
    fn compose_frame_on_cpu(&mut self, window: WindowId, frame: &SurfaceFrame) -> Option<Picture> {
        let started = Instant::now();
        let composition = self.store.borrow_mut().compose_shm_frame(window, frame);
        match composition {
            Ok(picture) => {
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
        }
    }

    /// Show what consuming `window`'s frame produced: a root shown alone
    /// (its picture uploaded, or its GPU buffer shown as it is) or the CPU
    /// compositor's picture, and give back what this host frame is done
    /// with. A host frame that took no frame still answers the window's
    /// callbacks (an idle repaint).
    fn show_root_content(&mut self, window: WindowId, consumed: Consumed, frame_returned: bool) {
        if let Some(mut frame) = consumed.alone {
            // New root content shown alone replaces the tree's parts; the
            // Floor sends the root again with the next tree frame.
            self.clear_surface_cache(window);
            if let Some(part) = frame.parts.first_mut() {
                match std::mem::replace(&mut part.content, SurfaceContent::Keep) {
                    SurfaceContent::Buffer(buffer) => {
                        // The showing holds the buffer; the frame goes
                        // back without it.
                        self.show_gpu(window, &buffer);
                    }
                    SurfaceContent::Picture(picture) => {
                        self.show_picture(window, &picture);
                        part.content = SurfaceContent::Picture(picture);
                    }
                    SurfaceContent::Keep => {}
                }
            }
            self.store.borrow().shown_frame(window, frame);
        }
        if let Some(picture) = &consumed.picture {
            self.show_picture(window, picture);
        }
        if let Some(frame) = consumed.control {
            self.store.borrow().shown_frame(window, frame);
        }
        if consumed.picture.is_none() && !frame_returned {
            self.store.borrow().repainted(window);
        }
    }

    /// Upload `picture` as `window`'s texture; a GPU buffer it showed
    /// before goes back.
    fn show_picture(&mut self, window: WindowId, picture: &Picture) {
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

    /// A tree composed: its root's size and, for a GPU root, the crop Live
    /// applied are what the window's texture now shows.
    fn note_rendered(
        &mut self,
        window: WindowId,
        root: Option<SurfacePartId>,
        layout: SurfaceLayout,
    ) {
        self.rendered_sizes.insert(window, layout.logical);
        if root.is_some_and(|root| self.root_is_gpu_backed(window, root)) {
            self.rendered_layouts.insert(window, layout);
        } else {
            self.rendered_layouts.remove(&window);
        }
    }

    /// The texture to draw `window` from this host frame, or none (the
    /// placeholder) while what Live has is not what the window now is.
    fn current_texture(
        &mut self,
        window: WindowId,
        root_layout: Option<SurfaceLayout>,
    ) -> Option<SurfaceTexture> {
        let rendered_layout = self.rendered_layouts.get(&window).copied();
        if !rendered_layout_is_current(root_layout, rendered_layout) {
            tracing::trace!(
                window = window.0,
                ?root_layout,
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
}

fn normalized_uv(crop: Area, source_size: (u32, u32)) -> Option<UvRect> {
    let (width, height) = source_size;
    if width == 0 || height == 0 || crop.width == 0 || crop.height == 0 {
        return None;
    }
    let right = crop.x.saturating_add(crop.width).min(width);
    let bottom = crop.y.saturating_add(crop.height).min(height);
    (right > crop.x && bottom > crop.y).then(|| UvRect {
        left: uv_component(crop.x, width),
        top: uv_component(crop.y, height),
        right: uv_component(right, width),
        bottom: uv_component(bottom, height),
    })
}

fn uv_component(value: u32, extent: u32) -> u16 {
    let scaled = u64::from(value)
        .saturating_mul(1000)
        .checked_div(u64::from(extent))
        .unwrap_or(0)
        .min(1000);
    u16::try_from(scaled).unwrap_or(1000)
}
