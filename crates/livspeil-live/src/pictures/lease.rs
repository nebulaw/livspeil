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
    pub(super) fn retire_standalone(&mut self, window: WindowId) {
        let shown = self.store.borrow_mut().showing.remove(&window);
        if let Some((id, commit)) = shown {
            self.release_after_gpu(id, commit);
        }
    }

    /// A frame kept a part Live does not hold: ask the Floor once for the
    /// window's parts again rather than failing every frame.
    pub(super) fn request_resend(&mut self, window: WindowId) {
        if self.resend_pending.insert(window) {
            self.ask_again(window);
        }
    }

    /// Ask the Floor for what Live does not have of `window`.
    fn ask_again(&self, window: WindowId) {
        let parts = self.parts.keys().filter(|(of, _)| *of == window);
        let has = parts.map(|&(_, id)| id).collect();
        self.store.borrow().send(ToFloor::Resend { window, has });
    }

    /// Show GPU `buffer`, the root of `frame`, alone, and give the frame back:
    /// whether the window shows it. It replaces the parts of a tree; the Floor
    /// sends the root again with the next one.
    pub(super) fn show_alone(
        &mut self,
        window: WindowId,
        buffer: &GpuBuffer,
        frame: SurfaceFrame,
    ) -> bool {
        self.keep_aside(window, &frame);
        let shown = self.show_gpu(window, buffer);
        // Not before: a buffer destroyed after this commit is only named here.
        self.prune_forgotten_imports();
        self.store.borrow_mut().read_frame(window, frame);
        shown
    }

    /// Keep what `frame` brings of the parts set aside, and of `window`'s parts
    /// only those: the frame's root is shown alone, as it is. It lacks no part,
    /// so the next one that does is asked for.
    pub(super) fn keep_aside(&mut self, window: WindowId, frame: &SurfaceFrame) {
        self.take_aside(window, frame);
        self.parts.retain(|(kept, id), _| {
            *kept != window || frame.aside.iter().any(|part| part.id == *id)
        });
        self.resend_pending.remove(&window);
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
        if self.forgotten.contains(&id) && !self.store.borrow().names_buffer(id) {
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
            self.ask_again(window);
            return None;
        };
        // The Floor sends a buffer's planes with its first commit only: kept
        // here, they let its next commit be imported if the GPU refuses
        // this one (a swapchain commits the same buffer again).
        let kept = copy_planes(&planes);
        let format = planes.first().map(|plane| plane.format);
        let request = match (format, planes.len()) {
            (Some(NV12), 2) => {
                let uv = planes.pop().expect("plane count checked");
                let y = planes.pop().expect("plane count checked");
                if uv.format != NV12 || uv.modifier != y.modifier {
                    let why = "inconsistent NV12 plane metadata";
                    self.refuse_import(window, id, buffer.commit, Some(&why));
                    return None;
                }
                Ok(ImportRequest::Nv12(Nv12Dmabuf {
                    y_fd: y.fd,
                    uv_fd: uv.fd,
                    modifier: y.modifier,
                    width: buffer.size.0,
                    height: buffer.size.1,
                    y_offset: y.offset,
                    y_stride: y.stride,
                    uv_offset: uv.offset,
                    uv_stride: uv.stride,
                }))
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
                Ok(ImportRequest::Rgb(
                    Dmabuf {
                        fd: plane.fd,
                        format: plane.format,
                        modifier: plane.modifier,
                        width: buffer.size.0,
                        height: buffer.size.1,
                        offset: plane.offset,
                        stride: plane.stride,
                    },
                    scan,
                ))
            }
            _ => Err(livspeil_gpu_interop::ImportError::Planes),
        };
        // The driver refusing the import is the GPU refusing memory for
        // the window (`vkAllocateMemory`); the other errors are the buffer's.
        let imported = match request {
            Ok(request) => self.client_gpu(&device, window, || match request.import(&device) {
                Err(ImportError::Driver(why)) => Err(Refused::Rejected(bounded_log_text(&why))),
                other => Ok(other),
            }),
            Err(error) => Ok(Err(error)),
        };
        match imported {
            Ok(Ok(imported)) => {
                self.imported.insert(id, imported);
                Some(id)
            }
            Ok(Err(error)) => {
                self.refuse_import(window, id, buffer.commit, Some(&error));
                None
            }
            Err(_) => {
                // Said by the window's memory episode (`client_gpu`). The
                // buffer goes back, so the Floor will not send it again: the
                // client's next commit heals the window, from the planes
                // kept for it.
                if let Some(kept) = kept {
                    self.store.borrow_mut().keep_planes(id, kept);
                }
                self.refuse_import(window, id, buffer.commit, None);
                self.memory.settled(window);
                None
            }
        }
    }

    /// GPU buffer `id` could not be imported: counted, its commit given back
    /// at once, and `why` said at a bounded rate for the window (1, 2, 3, 4,
    /// 8, ... refusals).
    fn refuse_import(
        &mut self,
        window: WindowId,
        id: u64,
        commit: u64,
        why: Option<&dyn std::fmt::Display>,
    ) {
        self.store.borrow_mut().counts.refused += 1;
        if let Some(why) = why {
            let count = self.import_warning_counts.entry(window).or_default();
            *count = count.saturating_add(1);
            if should_log_composition_failure(*count) {
                tracing::warn!(window = window.0, id, count = *count, error = %why, "GPU buffer import refused");
            }
        }
        self.release_now(id, commit);
    }

    /// Show GPU `buffer` in `window`: import it the first time, then draw the
    /// window from it, cut as its layout says, or from a texture it is converted
    /// into when the renderer cannot draw its format. What the window showed
    /// before goes back to its client.
    pub(super) fn show_gpu(&mut self, window: WindowId, buffer: &GpuBuffer) -> bool {
        if self.gpu.is_none() {
            self.release_now(buffer.id, buffer.commit);
            return false;
        }
        let (id, commit) = (buffer.id, buffer.commit);
        if self.ensure_imported(window, buffer).is_none() {
            return false;
        }
        let is_rgb = |imported: &Imported| imported.format == ImportedFormat::Rgb;
        let source = if self.imported.get(&id).is_some_and(is_rgb) {
            self.hold(window, (id, commit));
            Source::Buffer(id)
        } else {
            match self.convert(window, id) {
                Ok(Some(texture)) => {
                    self.retire_standalone(window);
                    self.release_after_gpu(id, commit);
                    Source::Converted(texture)
                }
                not_made => {
                    // No texture for it (D109), or no access to it: the window
                    // keeps what it showed, and this buffer goes back, unless
                    // that is what it shows.
                    if let Err(error) = not_made {
                        self.sync_blocked.insert(id);
                        tracing::error!(id, %error, "cannot synchronize converted DMA-BUF");
                    }
                    if self.store.borrow().shows_gpu(window) == Some(id) {
                        self.hold(window, (id, commit));
                    } else {
                        self.release_after_gpu(id, commit);
                    }
                    return false;
                }
            }
        };
        self.memory.settled(window);
        let layout = SurfaceLayout {
            crop: buffer.crop,
            logical: buffer.logical,
            opaque: buffer.opaque,
        };
        let drawn = Drawn::content(source, buffer.size, layout);
        self.drawn.insert(window, drawn);
        true
    }

    /// `window` is drawn from `new`, a commit of a GPU buffer, held from now on;
    /// the one it was drawn from goes back. An earlier commit of the same buffer
    /// goes back at once, also from the screen: the buffer stays held by the new
    /// one, and the Floor lets Live hold only so many commits of it.
    fn hold(&mut self, window: WindowId, new: (u64, u64)) {
        let before = self.store.borrow_mut().showing.insert(window, new);
        match before {
            Some((id, commit)) if id != new.0 => self.release_after_gpu(id, commit),
            Some((id, commit)) if commit < new.1 => self.release_now(id, commit),
            _ => {}
        }
    }

    /// Draw imported buffer `id`, whole, into `window`'s own texture: the
    /// texture, or `None` when the GPU made none for it (D109), and then the
    /// window's texture is what it was.
    fn convert(&mut self, window: WindowId, id: u64) -> Result<Option<Texture>, SyncError> {
        let Some((device, queue)) = self.gpu.clone() else {
            return Ok(None);
        };
        let Some(imported) = self.imported.get(&id) else {
            return Ok(None);
        };
        let (buffer, opaque) = (imported.texture.clone(), imported.opaque);
        let source = imported.layer_source().ok_or(SyncError::Unsupported)?;
        let size = (buffer.width(), buffer.height());
        let Some((mut target, _)) =
            self.window_texture(window, size, wgpu::TextureFormat::Bgra8Unorm)
        else {
            return Ok(None);
        };
        target.opaque = opaque;
        let acquire = acquire_sampled(&device, &buffer, ExternalSampledUse::Fragment)?;
        queue.submit([acquire]);
        let whole = GpuLayer {
            source,
            rect: compose::WHOLE,
            uv: compose::WHOLE,
            opaque: true,
        };
        if let Some(composer) = &mut self.composer {
            composer.render(&device, &queue, &target.texture, &[whole]);
        }
        let release = release_sampled(&device, &buffer, ExternalSampledUse::Fragment)?;
        queue.submit([release]);
        Ok(Some(target))
    }
}

/// A GPU buffer's planes, checked, to import.
enum ImportRequest {
    Nv12(Nv12Dmabuf),
    /// One plane, and a copy of it to show on the screen as it is.
    Rgb(Dmabuf, Option<(DmabufPlane, (u32, u32))>),
}

impl ImportRequest {
    /// The buffer imported into `device`, with its views.
    fn import(self, device: &wgpu::Device) -> Result<Imported, livspeil_gpu_interop::ImportError> {
        let (imported, scan) = match self {
            ImportRequest::Nv12(dmabuf) => (import_nv12(device, dmabuf)?, None),
            ImportRequest::Rgb(dmabuf, scan) => (import(device, dmabuf)?, scan),
        };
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
        Ok(Imported {
            texture: imported.texture,
            view,
            chroma,
            opaque: imported.opaque,
            scan,
            format: imported.format,
        })
    }
}

/// A copy of `planes` (their files duplicated), or `None` if a file could
/// not be.
fn copy_planes(planes: &[DmabufPlane]) -> Option<Vec<DmabufPlane>> {
    planes
        .iter()
        .map(|plane| {
            Some(DmabufPlane {
                fd: plane.fd.try_clone().ok()?,
                format: plane.format,
                modifier: plane.modifier,
                offset: plane.offset,
                stride: plane.stride,
            })
        })
        .collect()
}
