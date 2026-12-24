// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! DMA-BUF admission and the GPU hold ledger.

use super::*;

/// Why a GPU buffer's commit is not taken.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum NotTaken {
    /// Not a buffer Live imports.
    Unsupported,
    /// The budget has no room for it.
    NoRoom(NoRoom),
}

impl ServerState {
    /// Whether an imported DMA-BUF matches the layouts Live advertised and
    /// the resource limits enforced by the protocol boundary.
    pub(super) fn accepts_dmabuf(&self, dmabuf: &Dmabuf) -> bool {
        let format = dmabuf.format();
        let size = dmabuf.size();
        dmabuf_layout_admitted(
            &self.layouts,
            dmabuf.num_planes(),
            format.code as u32,
            u64::from(format.modifier),
            size.w,
            size.h,
        )
    }

    /// Return a DMA-BUF only after applying the same capability boundary used
    /// by the `linux-dmabuf-v1` importer. Commit paths must not infer support
    /// from the presence of a Smithay DMA-BUF object: an object can still be
    /// observed after a client sent an unsupported layout or plane count.
    pub(super) fn admitted_dmabuf(&self, buffer: &WlBuffer) -> Option<Dmabuf> {
        let dmabuf = get_dmabuf(buffer).ok()?.clone();
        self.accepts_dmabuf(&dmabuf).then_some(dmabuf)
    }

    /// A conservative byte estimate of one imported DMA-BUF object. Multi-
    /// plane layouts use the full luma height for every stride, intentionally
    /// overestimating chroma storage so admission cannot undercharge a client.
    pub(super) fn dmabuf_bytes(buffer: &WlBuffer) -> Option<usize> {
        let dmabuf = get_dmabuf(buffer).ok()?;
        let height = usize::try_from(dmabuf.size().h).ok()?;
        let mut total = 0usize;
        for stride in dmabuf.strides() {
            total = total.checked_add(usize::try_from(stride).ok()?.checked_mul(height)?)?;
        }
        (total != 0).then_some(total)
    }

    /// A new commit of GPU `buffer`: its number (given the first time)
    /// and the commit's. A new buffer is admitted only when its conservative
    /// byte estimate fits the budget, in all and for `payer`.
    pub(super) fn next_commit(
        &mut self,
        buffer: &WlBuffer,
        payer: Payer,
    ) -> Result<(u64, u64), NotTaken> {
        self.admitted_dmabuf(buffer).ok_or(NotTaken::Unsupported)?;
        if let Some(&id) = self.gpu_ids.get(&buffer.id()) {
            let gpu = self.gpu.get_mut(&id).ok_or(NotTaken::Unsupported)?;
            gpu.commits += 1;
            gpu.released = false;
            return Ok((id, gpu.commits));
        }

        let bytes = Self::dmabuf_bytes(buffer).ok_or(NotTaken::Unsupported)?;
        let client = buffer.client().and_then(|client| Self::key_of(&client));
        let client = client.ok_or(NotTaken::Unsupported)?;
        let charge = self
            .gpu_budget
            .charge(payer, bytes)
            .map_err(NotTaken::NoRoom)?;
        self.next_gpu += 1;
        let id = self.next_gpu;
        self.gpu_ids.insert(buffer.id(), id);
        self.gpu.insert(
            id,
            GpuState {
                buffer: buffer.clone(),
                client,
                _charge: charge,
                commits: 1,
                held: Vec::new(),
                released: false,
            },
        );
        Ok((id, 1))
    }

    /// Whether the budget has room for GPU `buffer` as `payer`'s: one
    /// already charged needs none.
    pub(super) fn has_room_for_gpu(&self, buffer: &WlBuffer, payer: Payer) -> bool {
        self.gpu_ids.contains_key(&buffer.id())
            || Self::dmabuf_bytes(buffer)
                .is_some_and(|bytes| self.gpu_budget.fits(payer, bytes, None).is_ok())
    }

    /// Send Live commit `commit` of GPU `buffer` (number `id`), committed
    /// on `surface` by `window`: its numbers, its plane the first time,
    /// and how it is shown. It is not released: Live says when it is
    /// done with it. Returns whether it was sent.
    pub(super) fn show_gpu(
        &mut self,
        surface: &WlSurface,
        window: WindowId,
        buffer: &WlBuffer,
        id: u64,
        commit: u64,
        generation: u64,
    ) -> bool {
        let Some((gpu, offset)) = self.gpu_buffer(surface, buffer, id, commit) else {
            return false;
        };
        let Some(index) = self.windows.iter().position(|w| w.id == window) else {
            return false;
        };
        self.windows[index].offset = offset;
        let layout = layout_of(&self.windows[index].content);
        let root = self.surface_part_id(surface);
        self.send_root_frame(
            window,
            root,
            generation,
            layout,
            SurfaceContent::Buffer(gpu),
        );
        let presentation = self.take_presentation_callbacks(&[(surface.clone(), (0, 0))]);
        self.queue_presentation_callbacks(window, generation, presentation);
        true
    }

    /// Describe a DMA-BUF commit for a surface-tree frame. Plane transfer is
    /// centralized here so root and child parts share the same import ledger.
    pub(super) fn gpu_buffer(
        &mut self,
        surface: &WlSurface,
        buffer: &WlBuffer,
        id: u64,
        commit: u64,
    ) -> Option<(GpuBuffer, (i32, i32))> {
        let dmabuf = self.admitted_dmabuf(buffer)?;
        let size = dmabuf.size();
        let format = dmabuf.format();
        let opaque = matches!(format.code, Fourcc::Xrgb8888 | Fourcc::Xbgr8888);
        let view = view_at(surface, (size.w, size.h), opaque)?;
        let planes = if self.gpu_sent.contains(&id) {
            None
        } else {
            let handles: Vec<_> = dmabuf.handles().collect();
            let offsets: Vec<_> = dmabuf.offsets().collect();
            let strides: Vec<_> = dmabuf.strides().collect();
            if handles.len() != dmabuf.num_planes()
                || offsets.len() != handles.len()
                || strides.len() != handles.len()
            {
                return None;
            }
            let planes: Option<Vec<_>> = handles
                .iter()
                .zip(offsets.iter().zip(strides.iter()))
                .map(|(fd, (&offset, &stride))| {
                    Some(DmabufPlane {
                        fd: fd.try_clone_to_owned().ok()?,
                        format: format.code as u32,
                        modifier: u64::from(format.modifier),
                        offset,
                        stride,
                    })
                })
                .collect();
            let planes = planes?;
            self.gpu_sent.insert(id);
            Some(planes)
        };
        let crop = view.crop;
        Some((
            GpuBuffer {
                id,
                commit,
                planes,
                size: (size.w.max(0).unsigned_abs(), size.h.max(0).unsigned_abs()),
                crop: Area {
                    x: crop.x,
                    y: crop.y,
                    width: crop.width,
                    height: crop.height,
                },
                logical: view.logical,
                opaque,
            },
            view.offset,
        ))
    }

    /// Hold GPU buffer `id` for commit `commit` of `window`, sent to
    /// Live, with its `release` point, until Live gives it back.
    pub(super) fn hold(
        &mut self,
        id: u64,
        commit: u64,
        window: WindowId,
        release: Option<Release>,
    ) {
        let Some(g) = self.gpu.get_mut(&id) else {
            return;
        };
        g.held.push(Held {
            commit,
            window,
            _release: release,
        });
        if g.held.len() > MAX_HELD {
            tracing::error!(
                id,
                commit,
                held = g.held.len(),
                "floor: GPU hold admission invariant violated"
            );
        }
    }

    /// Give back a commit that never reached Live: signal its
    /// release point and release the buffer, unless Live still holds an
    /// earlier commit of it (that hold's return releases it), `kept` is
    /// the same buffer committed again, or another commit of it is unsent
    /// ([`PartState::has_unsent`]).
    pub(super) fn drop_unsent(&mut self, unsent: Option<Unsent>, kept: Option<&WlBuffer>) {
        let Some(Unsent { buffer, release }) = unsent else {
            return;
        };
        drop(release);
        if kept.is_some_and(|kept| kept.id() == buffer.id()) || self.has_unsent(&buffer) {
            return;
        }
        let ledger = self
            .gpu_ids
            .get(&buffer.id())
            .copied()
            .and_then(|id| self.gpu.get_mut(&id));
        match ledger {
            Some(g) if !g.held.is_empty() || g.released => {}
            Some(g) => {
                g.released = true;
                g.buffer.release();
            }
            None => buffer.release(),
        }
    }

    /// Give back every commit of `unsent`: what unmapping gave up.
    /// A buffer committed on more than one surface goes back once.
    pub(super) fn give_back_unsent(&mut self, unsent: impl IntoIterator<Item = Unsent>) {
        let mut seen = HashSet::new();
        for unsent in unsent {
            let buffer = unsent.buffer.clone();
            let again = !seen.insert(buffer.id());
            self.drop_unsent(Some(unsent), again.then_some(&buffer));
        }
    }

    /// GPU buffer `id` is gone, with its client or by its request: its
    /// commits' release points are signalled, it is charged no longer, and
    /// Live forgets it.
    pub(super) fn forget_gpu(&mut self, id: u64) {
        if let Some(gpu) = self.gpu.remove(&id) {
            self.gpu_ids.remove(&gpu.buffer.id());
        }
        self.gpu_sent.remove(&id);
        self.out.send(FromFloor::Forget(id));
    }

    /// Live is done with commit `upto` of GPU buffer `id` and the earlier
    /// ones of the same window: signal their release points, and tell
    /// the client once no commit holds the buffer.
    pub(super) fn release_gpu(&mut self, id: u64, upto: u64) {
        self.release_gpu_for(id, upto, None);
    }

    /// Release commits returned inside a complete surface frame. Unlike the
    /// standalone Live release message, this path is scoped to the window
    /// whose frame carried the buffer, so a stale or malformed frame cannot
    /// release another window's in-flight commit.
    pub(super) fn release_gpu_for(&mut self, id: u64, upto: u64, window: Option<WindowId>) {
        let Some(g) = self.gpu.get_mut(&id) else {
            return;
        };
        let Some(target_window) = g
            .held
            .iter()
            .find(|h| h.commit == upto && window.is_none_or(|window| h.window == window))
            .map(|h| h.window)
        else {
            return;
        };
        g.held
            .retain(|h| h.window != target_window || h.commit > upto);
        if g.held.is_empty() && !g.released {
            self.release_unless_used(id);
        }
        if self.window_needs_gpu_retry(target_window) {
            self.pending_surface_frames.insert(target_window);
        }
    }

    /// Tell the client that GPU buffer `id`, which Live holds no more, is its
    /// own again, unless a surface has a commit of it Live has not received:
    /// the client drawing in it would change what that commit shows. It
    /// goes back after that commit, or with it.
    ///
    /// No test has such a commit wait for room: a buffer is both known to
    /// Live and refused only if it is committed on windows of two payers,
    /// as X11 apps that share a pixmap could.
    fn release_unless_used(&mut self, id: u64) {
        let Some(buffer) = self.gpu.get(&id).map(|g| g.buffer.clone()) else {
            return;
        };
        if self.has_unsent(&buffer) {
            return;
        }
        if let Some(g) = self.gpu.get_mut(&id) {
            g.released = true;
            g.buffer.release();
        }
    }

    /// Whether some surface has a commit of `buffer` Live has not received.
    fn has_unsent(&self, buffer: &WlBuffer) -> bool {
        let mut parts = self.windows.iter().flat_map(Window::parts);
        parts.any(|part| part.has_unsent(buffer))
    }

    /// Whether a window has content deferred because its GPU hold budget was
    /// full. Releases wake the normal frame flush path instead of bypassing
    /// the complete-frame ownership protocol.
    pub(super) fn window_needs_gpu_retry(&self, window: WindowId) -> bool {
        let Some(index) = self.windows.iter().position(|w| w.id == window) else {
            return false;
        };
        let root = &self.windows[index].content;
        (root.dirty && root.gpu.is_some())
            || self.windows[index]
                .child_content
                .values()
                .any(|content| content.dirty && content.gpu.is_some())
    }

    pub(super) fn can_hold(&self, id: u64, additional: usize) -> bool {
        self.gpu
            .get(&id)
            .is_some_and(|gpu| gpu.held.len().saturating_add(additional) <= MAX_HELD)
    }

    /// Follow the GPU's `memory` (A77): the DMA-BUF budget's limits from
    /// now on ([`DmabufLimits::for_memory`]).
    fn limit_dmabufs(&mut self, memory: Option<u64>) {
        let limits = DmabufLimits::for_memory(memory);
        self.gpu_budget.set_limits(limits.total, limits.per_app);
        tracing::info!(
            memory,
            total_mib = limits.total >> 20,
            per_app_mib = limits.per_app >> 20,
            "floor: DMA-BUF budget"
        );
    }

    /// Offer `linux-dmabuf-v1` with `layouts` on `render_node` (the
    /// first time; later only the planes are sent again, Live's device
    /// having been made again).
    pub(super) fn offer_dmabuf(
        &mut self,
        render_node: u64,
        layouts: Vec<DmabufLayout>,
        memory: Option<u64>,
    ) {
        self.gpu_sent.clear();
        self.limit_dmabufs(memory);
        if self.dmabuf_global.is_some() {
            return;
        }
        let layouts: Vec<DmabufLayout> = layouts
            .into_iter()
            .filter(|layout| layout.max_width != 0 && layout.max_height != 0)
            .collect();
        let formats: Vec<DrmFormat> = layouts
            .iter()
            .filter_map(|layout| {
                Some(DrmFormat {
                    code: Fourcc::try_from(layout.format).ok()?,
                    modifier: Modifier::from(layout.modifier),
                })
            })
            .collect();
        match DmabufFeedbackBuilder::new(render_node, formats).build() {
            Ok(feedback) => {
                let global = self
                    .dmabuf
                    .create_global_with_default_feedback::<ServerState>(&self.dh, &feedback);
                self.dmabuf_global = Some(global);
                self.layouts = layouts
                    .into_iter()
                    .map(|layout| {
                        (
                            (layout.format, layout.modifier),
                            (layout.plane_count, layout.max_width, layout.max_height),
                        )
                    })
                    .collect();
                self.offer_syncobj(render_node);
            }
            Err(e) => tracing::warn!("floor server: no dmabuf feedback: {e}"),
        }
    }
}

/// The buffer a surface's last commit attached, taken so it is handled
/// once, and the damage of the commits since, in buffer pixels (all of
/// the buffer when the client gave none, or gave it in surface pixels
/// through a viewport). The damage is taken every time: it piles up
/// otherwise.
pub(super) fn take_commit(surface: &WlSurface) -> (Option<BufferAssignment>, Area) {
    with_states(surface, commit_of)
}

/// [`take_commit`], from a surface's states.
pub(super) fn commit_of(states: &SurfaceData) -> (Option<BufferAssignment>, Area) {
    {
        let viewport = states
            .cached_state
            .get::<ViewportCachedState>()
            .current()
            .size()
            .is_some();
        let mut attributes = states.cached_state.get::<SurfaceAttributes>();
        let current = attributes.current();
        // Keep the frame callbacks bounded.
        let extra = current.frame_callbacks.len().saturating_sub(MAX_CALLBACKS);
        for callback in current.frame_callbacks.drain(..extra) {
            callback.done(0);
        }
        let scale = i64::from(current.buffer_scale.clamp(1, 8));
        let damage = std::mem::take(&mut current.damage);
        let all = Area::whole(u32::MAX, u32::MAX);
        let area = if damage.is_empty() {
            all
        } else {
            damage.iter().fold(Area::EMPTY, |area, d| {
                let (x, y, w, h) = match d {
                    Damage::Buffer(r) => (
                        i64::from(r.loc.x),
                        i64::from(r.loc.y),
                        i64::from(r.size.w),
                        i64::from(r.size.h),
                    ),
                    Damage::Surface(_) if viewport => return all,
                    Damage::Surface(r) => (
                        i64::from(r.loc.x) * scale,
                        i64::from(r.loc.y) * scale,
                        i64::from(r.size.w) * scale,
                        i64::from(r.size.h) * scale,
                    ),
                };
                area.union(Area::clipped(x, y, w, h, u32::MAX, u32::MAX))
            })
        };
        (current.buffer.take(), area)
    }
}

/// Apply the capability and resource part of the DMA-BUF admission policy
/// without needing a protocol object. Keeping this predicate pure makes the
/// untrusted boundary easy to exercise with malformed plane counts, layouts
/// and dimensions.
pub(super) fn dmabuf_layout_admitted(
    layouts: &HashMap<(u32, u64), (u8, u32, u32)>,
    planes: usize,
    format: u32,
    modifier: u64,
    width: i32,
    height: i32,
) -> bool {
    layouts
        .get(&(format, modifier))
        .is_some_and(|&(plane_count, max_width, max_height)| {
            let layout = DmabufLayout {
                format,
                modifier,
                plane_count,
                max_width,
                max_height,
            };
            layout.supports_planes(planes) && layout.supports_size(width, height)
        })
        && (1..=super::super::MAX_SIDE).contains(&width)
        && (1..=super::super::MAX_SIDE).contains(&height)
}

#[cfg(test)]
mod admission_tests {
    use super::{Fourcc, dmabuf_layout_admitted};
    use crate::server::MAX_SIDE;
    use std::collections::HashMap;

    #[test]
    fn admission_rejects_unadvertised_planes_layouts_and_dimensions() {
        let layouts = HashMap::from([((Fourcc::Xrgb8888 as u32, 0), (1, 1920, 1080))]);
        assert!(dmabuf_layout_admitted(
            &layouts,
            1,
            Fourcc::Xrgb8888 as u32,
            0,
            640,
            480
        ));
        assert!(!dmabuf_layout_admitted(
            &layouts,
            2,
            Fourcc::Xrgb8888 as u32,
            0,
            640,
            480
        ));

        let multiplane = HashMap::from([((Fourcc::Nv12 as u32, 0), (2, 1920, 1080))]);
        assert!(dmabuf_layout_admitted(
            &multiplane,
            2,
            Fourcc::Nv12 as u32,
            0,
            640,
            480
        ));
        assert!(!dmabuf_layout_admitted(
            &multiplane,
            1,
            Fourcc::Nv12 as u32,
            0,
            640,
            480
        ));
        assert!(!dmabuf_layout_admitted(
            &layouts,
            1,
            Fourcc::Argb8888 as u32,
            0,
            640,
            480
        ));
        assert!(!dmabuf_layout_admitted(
            &layouts,
            1,
            Fourcc::Xrgb8888 as u32,
            0,
            0,
            480
        ));
        assert!(!dmabuf_layout_admitted(
            &layouts,
            1,
            Fourcc::Xrgb8888 as u32,
            0,
            -1,
            480
        ));
        assert!(!dmabuf_layout_admitted(
            &layouts,
            1,
            Fourcc::Xrgb8888 as u32,
            0,
            1921,
            1080
        ));
        assert!(!dmabuf_layout_admitted(
            &layouts,
            1,
            Fourcc::Xrgb8888 as u32,
            0,
            1920,
            1081
        ));
        assert!(!dmabuf_layout_admitted(
            &layouts,
            1,
            Fourcc::Xrgb8888 as u32,
            0,
            MAX_SIDE.saturating_add(1),
            480
        ));
    }
}
