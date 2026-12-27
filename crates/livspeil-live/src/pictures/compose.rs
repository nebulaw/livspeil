// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Uploads, retained per-part textures and GPU composition of surface frames.

use super::*;

impl Pictures {
    /// The texture to draw `window`'s next picture into: its own (not a part's,
    /// shown as it is) when it has this size and format, else a new one; also whether it is new. A
    /// new texture is the window's only once the caller has drawn into it
    /// ([`Drawn`]), so a refusal on the way leaves what it shows as it was. `None` when the size is out of the device's
    /// range, or when the GPU made no new texture (D109).
    pub(super) fn window_texture(
        &mut self,
        window: WindowId,
        size: (u32, u32),
        format: wgpu::TextureFormat,
    ) -> Option<(Texture, bool)> {
        let (device, _) = self.gpu.clone()?;
        let (w, h) = size;
        let max = device.limits().max_texture_dimension_2d;
        if w == 0 || h == 0 || w > max || h > max {
            self.drawn.remove(&window);
            return None;
        }
        if let Some(texture) = self
            .drawn
            .get(&window)
            .and_then(|drawn| drawn.source.own())
            .filter(|t| t.size == size && t.texture.format() == format)
        {
            return Some((texture.clone(), false));
        }
        let usage = wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_DST
            | wgpu::TextureUsages::RENDER_ATTACHMENT;
        let descriptor = content_texture("wayland window", size, format, usage);
        let texture = self
            .client_texture(&device, window, &descriptor, false)
            .ok()?;
        Some((texture, true))
    }

    /// The texture that keeps `part`, `size` pixels of `format`: the one it has,
    /// or a new one, and whether it is new. The caller keeps it
    /// ([`Pictures::parts`]) once written, so a refusal on the way
    /// leaves nothing half made. `None` when the size is out of range or the GPU
    /// made none (D109).
    fn part_texture(
        &mut self,
        (window, part): (WindowId, SurfacePartId),
        size: (u32, u32),
        format: wgpu::TextureFormat,
    ) -> Option<(Texture, bool)> {
        let (device, _) = self.gpu.clone()?;
        let max = device.limits().max_texture_dimension_2d;
        if size.0 == 0 || size.1 == 0 || size.0 > max || size.1 > max {
            return None;
        }
        let kept = self.parts.get(&(window, part)).map(|kept| &kept.texture);
        let fits = |kept: &&Texture| kept.size == size && kept.texture.format() == format;
        if let Some(kept) = kept.filter(fits) {
            return Some((kept.clone(), false));
        }
        let usage = wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_DST
            | wgpu::TextureUsages::RENDER_ATTACHMENT;
        let descriptor = content_texture("surface part", size, format, usage);
        let texture = self
            .client_texture(&device, window, &descriptor, false)
            .ok()?;
        Some((texture, true))
    }

    /// Upload what changed of `picture` into `part`'s texture, or all of it into
    /// a new one: the texture, or `None` when the size is out of range or the GPU
    /// refused (the caller then drops the part).
    fn upload_part(
        &mut self,
        window: WindowId,
        part: SurfacePartId,
        picture: &Picture,
    ) -> Option<Texture> {
        let (device, queue) = self.gpu.clone()?;
        let size = (picture.width, picture.height);
        let (texture, new) =
            self.part_texture((window, part), size, wgpu::TextureFormat::Bgra8Unorm)?;
        let area = if new {
            picture.whole()
        } else {
            picture.changed
        };
        if let Some(copy) = Upload::of(area, size) {
            self.client_gpu(&device, window, || {
                copy.write(&queue, &texture.texture, &picture.pixels, size.0);
                Ok(())
            })
            .ok()?;
            self.add_shm_upload_bytes(rgba_bytes((copy.width, copy.height)));
        }
        Some(texture)
    }

    /// Copy imported GPU buffer `id`, whole, into `part`'s texture: the texture.
    ///
    /// The copy is submitted before the frame composition submission. Queue
    /// ordering therefore guarantees that the snapshot is complete before it
    /// is sampled, while the frame's GPU completion callback still covers
    /// both operations before the Floor releases the client buffer.
    fn snapshot_part(&mut self, window: WindowId, part: SurfacePartId, id: u64) -> Option<Texture> {
        let (device, queue) = self.gpu.clone()?;
        let imported = self.imported.get(&id)?;
        let (source, opaque) = (imported.texture.clone(), imported.opaque);
        let layer = imported.layer_source()?;
        let size = (source.width(), source.height());
        let (format, usage) = match layer {
            LayerSource::Nv12 { .. } => (
                wgpu::TextureFormat::Bgra8Unorm,
                ExternalSampledUse::Fragment,
            ),
            LayerSource::Rgb(_) => (source.format(), ExternalSampledUse::Transfer),
        };
        let (mut snapshot, _) = self.part_texture((window, part), size, format)?;
        let acquire = match acquire_sampled(&device, &source, usage) {
            Ok(command) => command,
            Err(error) => {
                self.sync_blocked.insert(id);
                tracing::error!(id, %error, "cannot acquire imported DMA-BUF for snapshot");
                return None;
            }
        };
        queue.submit([acquire]);
        if matches!(layer, LayerSource::Nv12 { .. }) {
            let whole = GpuLayer {
                source: layer,
                rect: WHOLE,
                uv: WHOLE,
                opaque: true,
            };
            if let Some(composer) = &mut self.composer {
                composer.render(&device, &queue, &snapshot.texture, &[whole]);
            }
        } else {
            let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("surface DMA-BUF snapshot"),
            });
            encoder.copy_texture_to_texture(
                source.as_image_copy(),
                snapshot.texture.as_image_copy(),
                source.size(),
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
        self.add_gpu_snapshot_bytes(rgba_bytes(size));
        snapshot.opaque = opaque;
        Some(snapshot)
    }

    /// Take `part`'s content into its texture, if it brings any, and note how it
    /// is shown now. One whose content cannot be taken is dropped, and no other:
    /// what Live had of it is older than what the Floor gave.
    fn take_part(&mut self, window: WindowId, part: &SurfacePart) -> Result<(), CompositionError> {
        let taken = self.take_content(window, part);
        if taken.is_err() {
            self.parts.remove(&(window, part.id));
        }
        taken
    }

    /// The content of the parts that `frame` sets aside, if it brings any. One
    /// that cannot be taken is no matter of what the window shows now: the Floor
    /// is asked for it once it is shown.
    pub(super) fn take_aside(&mut self, window: WindowId, frame: &SurfaceFrame) {
        for part in &frame.aside {
            let brings = !matches!(part.content, SurfaceContent::Keep);
            if brings && let Err(error) = self.take_part(window, part) {
                self.log_composition_failure(window, frame.generation, error);
            }
        }
    }

    /// The one place a crop meets content, of either kind.
    fn take_content(
        &mut self,
        window: WindowId,
        part: &SurfacePart,
    ) -> Result<(), CompositionError> {
        let key = (window, part.id);
        let texture = match &part.content {
            SurfaceContent::Picture(picture) => {
                let texture = self.upload_part(window, part.id, picture);
                let mut texture = texture.ok_or(CompositionError::UploadUnavailable)?;
                texture.opaque = part.layout.opaque;
                texture
            }
            SurfaceContent::Buffer(buffer) => {
                let id = self
                    .ensure_imported(window, buffer)
                    .ok_or(CompositionError::ImportUnavailable)?;
                self.snapshot_part(window, part.id, id)
                    .ok_or(CompositionError::SnapshotUnavailable)?
            }
            SurfaceContent::Keep => {
                let kept = self.parts.get_mut(&key);
                let kept = kept.ok_or(CompositionError::MissingPart)?;
                kept.shown = kept.shown.with(kept.texture.size, part.layout);
                return Ok(());
            }
        };
        let shown = Shown::new(texture.size, part.layout);
        self.parts.insert(key, KeptPart { texture, shown });
        Ok(())
    }

    /// Make `window`'s texture what `frame` shows, from its parts' textures:
    /// whether that took a composition. A window that is one surface needs none:
    /// it is drawn from its part's texture, cut as it is shown.
    ///
    /// Every part's content is taken, also when another part fails: the Floor
    /// has the frame back then, and does not send what changed again.
    pub(super) fn compose_gpu_frame(
        &mut self,
        window: WindowId,
        frame: &SurfaceFrame,
    ) -> Result<bool, CompositionError> {
        if self.gpu.is_none() {
            return Err(CompositionError::MissingGpu);
        }
        if frame.parts.len() > composer::MAX_LAYERS {
            return Err(CompositionError::InvalidFrame);
        }
        let mut taken = Ok(());
        for part in &frame.parts {
            let took = self.take_part(window, part);
            if part.id == frame.root && took.is_ok() {
                self.follow_part(window, part);
            }
            taken = taken.and(took);
        }
        self.take_aside(window, frame);
        taken?;
        let root = self.parts.get(&(window, frame.root));
        let root = root.ok_or(CompositionError::InvalidFrame)?.clone();
        let layout = frame.parts.iter().find(|part| part.id == frame.root);
        let layout = layout.ok_or(CompositionError::InvalidFrame)?.layout;
        let composed = !frame.is_root_only();
        let drawn = if composed {
            let texture = self.compose_layers(window, frame, &root)?;
            Drawn {
                size: texture.size,
                crop: Area::whole(texture.size.0, texture.size.1),
                source: Source::Composed(texture),
                layout,
            }
        } else {
            root.drawn(layout)
        };
        self.drawn.insert(window, drawn);
        self.parts.retain(|(kept_window, id), _| {
            *kept_window != window || frame.all_parts().any(|part| part.id == *id)
        });
        self.prune_forgotten_imports();
        Ok(composed)
    }

    /// A window drawn from its `root`'s texture has the root's new content now,
    /// so it is cut as that is, also when the rest of the frame fails.
    fn follow_part(&mut self, window: WindowId, root: &SurfacePart) {
        if let Some(drawn) = self.drawn.get_mut(&window)
            && matches!(drawn.source, Source::Part(_))
            && let Some(kept) = self.parts.get(&(window, root.id))
        {
            *drawn = kept.clone().drawn(root.layout);
        }
    }

    /// Draw `frame`'s parts over each other into `window`'s own texture, at the
    /// resolution of its `root`: the texture.
    fn compose_layers(
        &mut self,
        window: WindowId,
        frame: &SurfaceFrame,
        root: &KeptPart,
    ) -> Result<Texture, CompositionError> {
        let (device, queue) = self.gpu.clone().ok_or(CompositionError::MissingGpu)?;
        let Shown { crop, logical } = root.shown;
        let target_size = (crop.width, crop.height);
        let mut layers = Vec::with_capacity(frame.parts.len());
        for part in &frame.parts {
            let kept = self.parts.get(&(window, part.id));
            let KeptPart { texture, shown } = kept.ok_or(CompositionError::MissingPart)?;
            let x = f64::from(part.offset.0) * f64::from(target_size.0) / f64::from(logical.0);
            let y = f64::from(part.offset.1) * f64::from(target_size.1) / f64::from(logical.1);
            let (width, height) = composed_size(shown.logical, target_size, logical);
            layers.push(GpuLayer {
                source: LayerSource::Rgb(texture.view.clone()),
                rect: [
                    x as f32 / target_size.0 as f32,
                    y as f32 / target_size.1 as f32,
                    width as f32 / target_size.0 as f32,
                    height as f32 / target_size.1 as f32,
                ],
                uv: uv_of(shown.crop, texture.size),
                opaque: texture.opaque,
            });
        }
        let (mut target, _) = self
            .window_texture(window, target_size, wgpu::TextureFormat::Bgra8Unorm)
            .ok_or(CompositionError::TargetUnavailable)?;
        target.opaque = root.texture.opaque;
        let composer = self
            .composer
            .as_mut()
            .ok_or(CompositionError::ComposerUnavailable)?;
        let gpu_time = composer.render(&device, &queue, &target.texture, &layers);
        if let Some(gpu_time) = gpu_time {
            let mut store = self.store.borrow_mut();
            store.counts.gpu_composition_gpu_ns = store
                .counts
                .gpu_composition_gpu_ns
                .saturating_add(duration_nanos(gpu_time));
        }
        Ok(target)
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
            if !showing.contains(&id) && !held.contains(&id) && !waiting {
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
            .drawn
            .values()
            .filter_map(|drawn| drawn.source.own())
            .chain(self.parts.values().map(|kept| &kept.texture))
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

/// All of a texture or target, as a layer's rectangles say it.
pub(super) const WHOLE: [f32; 4] = [0.0, 0.0, 1.0, 1.0];

/// `crop` of a `size` texture in texture coordinates.
pub(super) fn uv_of(crop: Area, size: (u32, u32)) -> [f32; 4] {
    [
        crop.x as f32 / size.0 as f32,
        crop.y as f32 / size.1 as f32,
        crop.width as f32 / size.0 as f32,
        crop.height as f32 / size.1 as f32,
    ]
}

impl Shown {
    /// New content of `size` pixels, shown as `layout` says.
    pub(super) fn new(size: (u32, u32), layout: SurfaceLayout) -> Self {
        let whole = Self {
            crop: Area::whole(size.0, size.1),
            logical: size,
        };
        whole.with(size, layout)
    }

    /// The same content shown as `layout` says; as it was when that is nothing
    /// of it.
    pub(super) fn with(self, size: (u32, u32), layout: SurfaceLayout) -> Self {
        let SurfaceLayout { crop, logical, .. } = layout;
        if crop_is_within(crop, size) && logical.0 != 0 && logical.1 != 0 {
            Self { crop, logical }
        } else {
            self
        }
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

    /// Write this part of `pixels` (a picture `width` pixels wide, four
    /// bytes each) into `texture`.
    pub(super) fn write(
        &self,
        queue: &wgpu::Queue,
        texture: &wgpu::Texture,
        pixels: &[u8],
        width: u32,
    ) {
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture,
                mip_level: 0,
                origin: wgpu::Origin3d {
                    x: self.x,
                    y: self.y,
                    z: 0,
                },
                aspect: wgpu::TextureAspect::All,
            },
            pixels,
            wgpu::TexelCopyBufferLayout {
                offset: self.offset,
                bytes_per_row: Some(width * 4),
                rows_per_image: Some(self.height),
            },
            wgpu::Extent3d {
                width: self.width,
                height: self.height,
                depth_or_array_layers: 1,
            },
        );
    }
}
