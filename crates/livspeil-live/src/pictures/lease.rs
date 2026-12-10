// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! GPU buffers: import, sampling, showing and giving them back.

use super::*;

impl Pictures {
    /// Acquire an imported image before a host render or compositor pass
    /// samples it. The image remains acquired until [`Self::end_frame`].
    pub(super) fn prepare_sampled(&mut self, id: u64) -> bool {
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
    pub(super) fn release_sampled_frame(&mut self) {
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
    /// Stop treating a standalone root buffer as the displayed source when a
    /// complete tree takes ownership of the window's scene. The session may
    /// still hold the same buffer for scanout; `release_after_gpu` preserves
    /// that lease until the session explicitly lets it go.
    /// A frame kept a part Live does not hold: ask the Floor once for the
    /// window's parts again rather than failing every frame.
    pub(super) fn request_resend(&mut self, window: WindowId) {
        if self.resend_pending.insert(window) {
            self.store.borrow().send(ToFloor::Resend(window));
        }
    }

    pub(super) fn retire_standalone(&mut self, window: WindowId) {
        let shown = self.store.borrow_mut().showing.remove(&window);
        if let Some((id, commit)) = shown {
            self.release_after_gpu(id, commit);
        }
    }

    /// Drop retained per-part textures: new root content shown alone
    /// replaced them.
    pub(super) fn clear_surface_cache(&mut self, window: WindowId) {
        self.cached_parts
            .retain(|(cached_window, _), _| *cached_window != window);
        self.part_textures
            .retain(|(cached_window, _), _| *cached_window != window);
        self.prune_forgotten_imports();
    }

    pub(super) fn has_cached_parts(&self, window: WindowId) -> bool {
        self.cached_parts
            .keys()
            .any(|(cached_window, _)| *cached_window == window)
    }

    /// Give commit `upto` of GPU buffer `id` back: nothing read it.
    pub(super) fn release_now(&self, id: u64, upto: u64) {
        self.store.borrow().release(id, upto);
    }

    /// Give commit `upto` of GPU buffer `id` (and the window's earlier
    /// ones) back once the GPU work submitted so far (every frame that
    /// drew it, a copy from it) is done; let go of its texture if its
    /// client destroyed it.
    pub(super) fn release_after_gpu(&mut self, id: u64, upto: u64) {
        if self.sync_blocked.contains(&id) {
            return;
        }
        if self.screen.keep(id, upto) {
            // The screen shows it as it is: once it lets go.
            return;
        }
        self.store.borrow().release(id, upto);
        if self.forgotten.contains(&id)
            && !self.cached_gpu_part(id)
            && !self.store.borrow().names_buffer(id)
        {
            self.forgotten.remove(&id);
            self.imported.remove(&id);
        }
    }

    /// Import a DMA-BUF once and retain its sampled texture by stable buffer
    /// identity. Plane transfer, refusal accounting, and device-loss resend
    /// behavior are shared by root and future surface-part paths.
    pub(super) fn ensure_imported(&mut self, window: WindowId, buffer: &GpuBuffer) -> Option<u64> {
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
    pub(super) fn refresh_showing_gpu_layout(
        &mut self,
        window: WindowId,
        layout: SurfaceLayout,
    ) -> bool {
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
    pub(super) fn show_gpu(&mut self, window: WindowId, buffer: &GpuBuffer) -> bool {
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
    pub(super) fn copy(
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
