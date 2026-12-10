// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! What the Floor's messages fill, and the CPU compositor for hosts without a GPU.

use super::*;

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
    pub(super) fn let_go(&mut self, window: WindowId, buffer: &GpuBuffer) {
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

    pub(super) fn take_forgotten(&mut self) -> Vec<u64> {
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
    pub(super) fn send(&self, message: ToFloor) {
        self.floor.send(message);
    }

    /// Give commit `upto` of GPU buffer `id` (and the earlier ones of
    /// the same window) back to its client, once the GPU work submitted
    /// so far is done (at once without a GPU). Releases go in the order
    /// asked, so one cannot overtake an earlier one still waiting for
    /// the GPU.
    pub(super) fn release(&self, id: u64, upto: u64) {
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

    pub(super) fn stash_frame_planes(&mut self, frame: &mut SurfaceFrame) {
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
    pub(super) fn compose_shm_frame(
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

    pub(super) fn return_pending_frame(&mut self, window: WindowId) {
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
pub(super) fn preserve_frame_dependencies(previous: &mut SurfaceFrame, next: &mut SurfaceFrame) {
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

/// Alpha-composite one premultiplied BGRA picture into `destination`.
/// Coordinates outside the destination are clipped without indexing before
/// bounds are checked; subsurfaces may legitimately have negative offsets.
pub(super) fn layout_area(layout: PartLayout, width: u32, height: u32) -> Area {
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
pub(super) fn composed_size(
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

pub(super) fn blend_picture_scaled(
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
