// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! DMA-BUF admission, the GPU hold ledger and explicit sync.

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
                charge,
                commits: 1,
                held: Vec::new(),
                released: false,
            },
        );
        Ok((id, 1))
    }

    /// Whether the budget has room for GPU `buffer` as `payer`'s: one
    /// already charged needs none.
    pub(super) fn has_room(&self, buffer: &WlBuffer, payer: Payer) -> bool {
        self.gpu_ids.contains_key(&buffer.id())
            || Self::dmabuf_bytes(buffer).is_some_and(|bytes| self.gpu_budget.fits(payer, bytes))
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

    /// The render node opening now (0 without explicit sync).
    pub(super) fn generation(&self) -> u64 {
        self.syncobj.as_ref().map_or(0, |s| s.generation)
    }

    /// Take the release point of the commit `surface` last applied (see
    /// [`release_of`]), made under the render node opening of now, or of
    /// when the commit began to wait.
    pub(super) fn take_release(&self, surface: &WlSurface) -> Option<Release> {
        let now = self.generation();
        let generation = self.applying.map_or(now, |g| g.min(now));
        let point = with_states(surface, release_of)?;
        Some(Release { point, generation })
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
            signal(release);
            return;
        };
        g.held.push(Held {
            commit,
            window,
            release,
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

    /// Give back a DMA-BUF commit that never reached Live: signal its
    /// release point and release the buffer, unless Live still holds an
    /// earlier commit of it (that hold's return releases it), `kept` is
    /// the same buffer committed again, or another commit of it is unsent
    /// ([`PartState::has_unsent`]).
    pub(super) fn drop_unsent_gpu(&mut self, unsent: Option<UnsentGpu>, kept: Option<&WlBuffer>) {
        let Some(UnsentGpu { buffer, release }) = unsent else {
            return;
        };
        signal(release);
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

    /// Give back every DMA-BUF commit of `unsent`: what unmapping gave up.
    /// A buffer committed on more than one surface goes back once.
    pub(super) fn give_back_unsent(&mut self, unsent: impl IntoIterator<Item = UnsentGpu>) {
        let mut seen = HashSet::new();
        for unsent in unsent {
            let buffer = unsent.buffer.clone();
            let again = !seen.insert(buffer.id());
            self.drop_unsent_gpu(Some(unsent), again.then_some(&buffer));
        }
    }

    /// GPU buffer `id` is gone, with its client or by its request: its
    /// commits' release points are signalled, it is charged no longer, and
    /// Live forgets it.
    pub(super) fn forget_gpu(&mut self, id: u64) {
        if let Some(gpu) = self.gpu.remove(&id) {
            self.gpu_ids.remove(&gpu.buffer.id());
            for held in gpu.held {
                signal(held.release);
            }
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
        let (done, held): (Vec<Held>, Vec<Held>) = std::mem::take(&mut g.held)
            .into_iter()
            .partition(|h| h.window == target_window && h.commit <= upto);
        g.held = held;
        for h in done {
            signal(h.release);
        }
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

    /// Drop the waits `which` picks: their sources go and their release
    /// points are signalled (the commits will never be applied).
    pub(super) fn drop_waits(&mut self, which: impl Fn(&Wait) -> bool) {
        let numbers: Vec<u64> = self
            .waits
            .iter()
            .filter(|(_, w)| which(w))
            .map(|(&n, _)| n)
            .collect();
        for n in numbers {
            if let Some(wait) = self.waits.remove(&n) {
                self.handle.remove(wait.token);
                signal(wait.release);
            }
        }
    }

    /// Open the render node again if it is due (see [`Syncobj`]), or set
    /// a timer when the last opening was too recent.
    pub(super) fn reopen_if_due(&mut self) {
        let Some(syncobj) = self.syncobj.as_mut() else {
            return;
        };
        if !syncobj.due {
            return;
        }
        let since = syncobj.opened.elapsed();
        if since < REOPEN_GAP {
            if !syncobj.timer {
                syncobj.timer = true;
                let timer = Timer::from_duration(REOPEN_GAP - since);
                let set = self.handle.insert_source(timer, |_, (), data| {
                    if let Some(syncobj) = data.state.syncobj.as_mut() {
                        syncobj.timer = false;
                    }
                    data.state.reopen_if_due();
                    TimeoutAction::Drop
                });
                if set.is_err()
                    && let Some(syncobj) = self.syncobj.as_mut()
                {
                    syncobj.timer = false;
                }
            }
            return;
        }
        syncobj.due = false;
        syncobj.imports = 0;
        syncobj.opened = Instant::now();
        let file = match open_device(syncobj.dev) {
            Ok(file) => file,
            Err(e) => {
                tracing::debug!("floor server: render node not opened again: {e}");
                return;
            }
        };
        let device = DrmDeviceFd::new(DeviceFd::from(OwnedFd::from(file)));
        syncobj.state.update_device(device.clone());
        let old = std::mem::replace(&mut syncobj.device, device);
        syncobj.old.push((syncobj.generation, old));
        syncobj.generation += 1;
        self.prune_devices();
    }

    /// Every release point the Floor keeps to signal later, of commits that
    /// are applied. One not applied yet is counted by its [`Wait`], but only
    /// until its acquire point fires: a commit that waits for more than
    /// that (a synchronized subsurface, a FIFO barrier) is not (board row
    /// A95).
    fn releases(&self) -> impl Iterator<Item = &Release> {
        let held = self.gpu.values().flat_map(|gpu| &gpu.held);
        let parts = self.windows.iter().flat_map(Window::parts);
        held.filter_map(|held| held.release.as_ref())
            .chain(parts.flat_map(PartState::releases))
            .chain(self.unpaired.values().filter_map(Unpaired::release))
    }

    /// Close the earlier openings of the render node no waiting commit was
    /// made under and no release point needs.
    pub(super) fn prune_devices(&mut self) {
        if self.syncobj.as_ref().is_none_or(|s| s.old.is_empty()) {
            return;
        }
        let waits = self.waits.values().map(|wait| wait.generation);
        let releases = self.releases().map(|release| release.generation);
        let oldest = waits.chain(releases).min();
        if let Some(syncobj) = self.syncobj.as_mut() {
            syncobj
                .old
                .retain(|(generation, _)| oldest.is_some_and(|o| o <= *generation));
        }
    }

    /// Offer `linux-drm-syncobj-v1` on render node `dev` (a `dev_t`), if
    /// its device can wait on a point with an eventfd; otherwise clients
    /// keep implicit sync.
    pub(super) fn offer_syncobj(&mut self, dev: u64) {
        if std::mem::replace(&mut self.syncobj_tried, true) {
            return;
        }
        let file = match open_device(dev) {
            Ok(file) => file,
            Err(e) => {
                tracing::info!("floor server: no explicit sync (render node: {e})");
                return;
            }
        };
        let device = DrmDeviceFd::new(DeviceFd::from(OwnedFd::from(file)));
        if !supports_syncobj_eventfd(&device) {
            tracing::info!("floor server: no explicit sync (no syncobj eventfd)");
            return;
        }
        let state = DrmSyncobjState::new::<ServerState>(&self.dh, device.clone());
        self.syncobj = Some(Syncobj {
            state,
            device,
            dev,
            generation: 0,
            old: Vec::new(),
            imports: 0,
            any: false,
            users: HashSet::new(),
            due: false,
            opened: Instant::now(),
            timer: false,
        });
    }

    /// Block the commit pending on `surface` until `point` is signalled;
    /// `release` is signalled if the commit is dropped. False when it
    /// cannot wait on it. A client with [`MAX_WAITS`] commits waiting
    /// already is cut off instead.
    pub(super) fn wait_for_point(
        &mut self,
        surface: &WlSurface,
        point: &DrmSyncPoint,
        release: Option<DrmSyncPoint>,
    ) -> bool {
        let generation = self.generation();
        let release = release.map(|point| Release { point, generation });
        let (Some(client), Some(key)) = (surface.client(), self.client_key(surface)) else {
            return false;
        };
        if self.waits.values().filter(|w| w.client == key).count() >= MAX_WAITS {
            tracing::info!("floor server: too many commits waiting: client cut off");
            client.kill(
                &self.dh,
                ProtocolError {
                    code: 2,
                    object_id: 1,
                    object_interface: "wl_display".to_owned(),
                    message: format!("more than {MAX_WAITS} commits wait on acquire points"),
                },
            );
            signal(release);
            return true;
        }
        let (blocker, source) = match point.generate_blocker() {
            Ok(made) => made,
            Err(e) => {
                tracing::debug!("floor server: cannot wait on an acquire point: {e}");
                return false;
            }
        };
        self.next_wait += 1;
        let n = self.next_wait;
        let inserted = self.handle.insert_source(source, move |(), _, data| {
            let wait = data.state.waits.remove(&n);
            data.state.applying = wait.map(|w| w.generation);
            let dh = data.state.dh.clone();
            data.state
                .client_compositor_state(&client)
                .blocker_cleared(&mut data.state, &dh);
            data.state.applying = None;
            Ok(())
        });
        match inserted {
            Ok(token) => {
                self.waits.insert(
                    n,
                    Wait {
                        client: key,
                        surface: surface.id(),
                        token,
                        release,
                        generation,
                    },
                );
                add_blocker(surface, blocker);
                true
            }
            Err(_) => false,
        }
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

/// The release point of the commit a surface's states last applied,
/// taken so it is handled once (and so Smithay does not signal it when
/// the next commit with points is applied, or the surface is destroyed).
pub(super) fn release_of(states: &SurfaceData) -> Option<DrmSyncPoint> {
    let mut cached = states.cached_state.get::<DrmSyncobjCachedState>();
    let current = cached.current();
    current.acquire_point = None;
    current.release_point.take()
}

/// Signal a commit's `release` point: the client may use its buffer again.
pub(super) fn signal(release: Option<Release>) {
    signal_point(release.map(|release| release.point));
}

/// As [`signal`], for a point never kept.
pub(super) fn signal_point(point: Option<DrmSyncPoint>) {
    if let Some(point) = point
        && let Err(e) = point.signal()
    {
        tracing::debug!("floor server: cannot signal a release point: {e}");
    }
}

/// Open the device file of `dev` (a `dev_t`) in `/dev/dri` to read and
/// write.
pub(super) fn open_device(dev: u64) -> std::io::Result<File> {
    for entry in std::fs::read_dir("/dev/dri")? {
        let Ok(entry) = entry else {
            continue;
        };
        let path = entry.path();
        let Ok(meta) = std::fs::metadata(&path) else {
            continue;
        };
        if !meta.file_type().is_char_device() || meta.rdev() != dev {
            continue;
        }
        let file = OpenOptions::new().read(true).write(true).open(&path)?;
        // The same device still (not replaced since it was looked at).
        let meta = file.metadata()?;
        if meta.file_type().is_char_device() && meta.rdev() == dev {
            return Ok(file);
        }
    }
    Err(std::io::Error::new(
        std::io::ErrorKind::NotFound,
        "no device in /dev/dri has that number",
    ))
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
