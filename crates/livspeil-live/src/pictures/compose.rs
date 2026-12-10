// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Uploads, retained per-part textures and GPU composition of surface frames.

use super::*;

impl Pictures {
    /// The texture of `window`, made anew unless it already has this
    /// size and format; also whether it is new. `None` when the size is
    /// out of the device's range.
    pub(super) fn window_texture(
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

    pub(super) fn upload(&mut self, window: WindowId, picture: &Picture) {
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

    pub(super) fn upload_part(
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
    pub(super) fn snapshot_part(&mut self, request: SnapshotRequest) -> Option<CachedPart> {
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
    pub(super) fn compose_gpu_frame(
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
    pub(super) fn frame_requires_gpu(&self, window: WindowId, frame: &SurfaceFrame) -> bool {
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
    pub(super) fn root_is_gpu_backed(&self, window: WindowId, root: SurfacePartId) -> bool {
        self.cached_parts
            .get(&(window, root))
            .is_some_and(|part| !matches!(part, CachedPart::Shm { .. }))
    }

    pub(super) fn cached_gpu_part(&self, id: u64) -> bool {
        self.cached_parts.values().any(
            |part| matches!(part, CachedPart::Dmabuf { id: cached_id, .. } if *cached_id == id),
        )
    }

    pub(super) fn prune_forgotten_imports(&mut self) {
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
            let waiting = self.store.borrow().names_buffer(id);
            if !showing.contains(&id)
                && !held.contains(&id)
                && !self.cached_gpu_part(id)
                && !waiting
            {
                self.imported.remove(&id);
            } else {
                self.forgotten.insert(id);
            }
        }
    }

    pub(super) fn add_shm_upload_bytes(&self, bytes: u64) {
        let mut store = self.store.borrow_mut();
        store.counts.shm_upload_bytes = store.counts.shm_upload_bytes.saturating_add(bytes);
    }

    pub(super) fn add_gpu_snapshot_bytes(&self, bytes: u64) {
        let mut store = self.store.borrow_mut();
        store.counts.gpu_snapshot_bytes = store.counts.gpu_snapshot_bytes.saturating_add(bytes);
    }

    /// Refresh the retained texture-storage gauge after the frame's ownership
    /// transitions. Texture sizes are bounded by the device and accumulated
    /// with saturation so diagnostics cannot wrap on hostile client sizes.
    pub(super) fn refresh_resident_storage(&mut self) {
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
}

pub(super) fn rgba_bytes((width, height): (u32, u32)) -> u64 {
    u64::from(width)
        .saturating_mul(u64::from(height))
        .saturating_mul(4)
}

pub(super) fn cached_part_geometry(part: CachedPart) -> ((u32, u32), (u32, u32), bool) {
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

pub(super) fn cached_part_source(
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

pub(super) fn apply_layout(cached: CachedPart, layout: SurfaceLayout) -> CachedPart {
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

impl Upload {
    /// `area` of a `size` picture, clipped to it; `None` when nothing is
    /// left.
    pub(super) fn of(area: livspeil_floor::server::Area, size: (u32, u32)) -> Option<Upload> {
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
