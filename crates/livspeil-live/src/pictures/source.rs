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

        // A picture taken goes back exactly once, whatever else this frame
        // returned: it is the Floor's lease, and its frame callbacks are
        // answered with it. Without one, a host frame that returned no
        // frame still answers the window's callbacks.
        if fresh.is_some() || (composed.is_none() && !frame_returned) {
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
