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
            known: HashSet::new(),
            generations: HashMap::new(),
            gone: Vec::new(),
            sizes: HashMap::new(),
            surfaces: HashMap::new(),
            frames: HashMap::new(),
            tree_windows: HashSet::new(),
            frame_parts: HashMap::new(),
            frame_layouts: HashMap::new(),
            composed: HashMap::new(),
            report: crate::mode::HostReport::default(),
            planes: HashMap::new(),
            forgotten_planes: HashSet::new(),
            showing: HashMap::new(),
            contents: HashMap::new(),
            queue: None,
            completion_poll: None,
            forgotten: Vec::new(),
            start: None,
        }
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

    /// The GPU buffer of the root-only frame waiting for `window`, if one
    /// does: the window shows it alone.
    pub(crate) fn pending_root_buffer(&self, window: WindowId) -> Option<&GpuBuffer> {
        match &self.frames.get(&window)?.alone()?.content {
            SurfaceContent::Buffer(buffer) => Some(buffer),
            _ => None,
        }
    }

    /// Take the GPU buffer of the root-only frame waiting for `window`,
    /// and the frame, with `Keep` in its place, to give back once shown.
    pub(crate) fn take_root_buffer(
        &mut self,
        window: WindowId,
    ) -> Option<(GpuBuffer, SurfaceFrame)> {
        self.pending_root_buffer(window)?;
        let mut frame = self.frames.remove(&window)?;
        let part = frame.parts.first_mut()?;
        match std::mem::replace(&mut part.content, SurfaceContent::Keep) {
            SurfaceContent::Buffer(buffer) => Some((buffer, frame)),
            _ => None,
        }
    }

    /// Give `frame`, which Live will not show, back to the Floor with its
    /// leases. A GPU root shown alone, and any buffer the window shows as
    /// it is, goes back through [`Store::let_go`] (a showing of the same
    /// buffer holds it, others are released in GPU order); the frame
    /// carries `Keep` in its place, so the Floor never releases a buffer
    /// Live still samples.
    pub(crate) fn give_back(&mut self, window: WindowId, mut frame: SurfaceFrame) {
        let shown = self.showing.get(&window).map(|&(id, _)| id);
        let alone = frame.is_root_only();
        for part in &mut frame.parts {
            let SurfaceContent::Buffer(buffer) = &part.content else {
                continue;
            };
            if !alone && Some(buffer.id) != shown {
                continue;
            }
            if let SurfaceContent::Buffer(buffer) =
                std::mem::replace(&mut part.content, SurfaceContent::Keep)
            {
                self.let_go(window, &buffer);
            }
        }
        self.send(ToFloor::SurfaceFrameDone { window, frame });
    }

    /// The number of the GPU buffer waiting for `window`, if one is.
    #[must_use]
    pub fn gpu_waiting(&self, window: WindowId) -> Option<u64> {
        self.pending_root_buffer(window).map(|b| b.id)
    }

    /// The GPU buffer `window` shows as it is, if it does (not a copy).
    #[must_use]
    pub fn shows_gpu(&self, window: WindowId) -> Option<u64> {
        self.showing.get(&window).map(|&(id, _)| id)
    }

    /// Take the plane of GPU buffer `id`, to import it.
    pub(crate) fn take_planes(&mut self, id: u64) -> Option<Vec<DmabufPlane>> {
        self.forgotten_planes.remove(&id);
        self.planes.remove(&id)
    }

    /// Keep `planes` of GPU buffer `id` again, for its next commit: the GPU
    /// refused to import it (D109). They go with the buffer, as planes not
    /// taken yet do.
    pub(crate) fn keep_planes(&mut self, id: u64, planes: Vec<DmabufPlane>) {
        self.planes.insert(id, planes);
    }

    /// The client destroyed GPU buffer `id`. Wayland lets it destroy a
    /// buffer it committed: a frame waiting that names it is still shown,
    /// so its planes stay until no waiting frame does
    /// ([`Store::prune_forgotten_planes`]).
    pub(crate) fn forget(&mut self, id: u64) {
        if self.names_buffer(id) {
            self.forgotten_planes.insert(id);
        } else {
            self.planes.remove(&id);
        }
        self.forgotten.push(id);
    }

    /// Whether a frame waiting names GPU buffer `id`.
    #[must_use]
    pub(crate) fn names_buffer(&self, id: u64) -> bool {
        self.frames.values().any(|frame| {
            frame
                .parts
                .iter()
                .any(|part| matches!(&part.content, SurfaceContent::Buffer(b) if b.id == id))
        })
    }

    /// Drop the planes kept for destroyed buffers no waiting frame names
    /// any more (it was shown, imported, or given back).
    pub(crate) fn prune_forgotten_planes(&mut self) {
        if self.forgotten_planes.is_empty() {
            return;
        }
        let kept: Vec<u64> = self.forgotten_planes.iter().copied().collect();
        for id in kept {
            if !self.names_buffer(id) {
                self.forgotten_planes.remove(&id);
                self.planes.remove(&id);
            }
        }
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
    /// reported that it is unavailable, and from then on follow its
    /// display: the launcher hands out the newest (none while XWayland is
    /// down, A78). The result is deliberately optional: Wayland-only
    /// clients should still start when XWayland is not installed or
    /// cannot acquire a display.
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

    /// Start launches that waited too long for XWayland (see the gate).
    pub(crate) fn release_overdue_launches(&self, now: std::time::Instant) {
        if let Some(gate) = &self.ready_gate {
            gate.release_overdue(now);
        }
    }

    /// XWayland is starting again: launches wait for its new display.
    pub(crate) fn xwayland_restarting(&mut self) {
        if let Some(gate) = &self.ready_gate {
            gate.unresolve();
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
        let (floor, released) = (self.floor.clone(), self.released.clone());
        self.after_gpu(move || {
            released.fetch_add(1, Ordering::Relaxed);
            floor.send(message);
        });
    }

    /// Run `then` once the GPU work submitted so far is done (at once
    /// without a GPU). The one place the Store waits for the GPU: the
    /// callback runs only when the device is polled, and nothing else may
    /// come to poll it (a screen showing an app's buffer as it is submits
    /// no work), so the host's poll is asked for every time.
    fn after_gpu(&self, then: impl FnOnce() + Send + 'static) {
        let Some(queue) = &self.queue else {
            then();
            return;
        };
        queue.on_submitted_work_done(then);
        if let Some(poll) = &self.completion_poll {
            (poll.0)();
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

    /// Keep `frame` for `window`, of any shape: at most one frame waits
    /// per window. A frame it supersedes goes back at once with its
    /// leases ([`Store::give_back`]), except the content a `Keep` part of
    /// the newer frame still needs, which moves into it. Returns whether
    /// the window's logical size changed.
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
        self.known.insert(window);
        self.generations.insert(window, frame.generation);
        if frame.is_root_only() {
            self.tree_windows.remove(&window);
            self.frame_parts.remove(&window);
            self.frame_layouts.remove(&window);
        } else {
            self.tree_windows.insert(window);
        }
        let logical = match frame.parts.iter().find(|part| part.id == frame.root) {
            Some(part) => match &part.content {
                SurfaceContent::Picture(picture) => {
                    self.counts.pictures += u64::from(frame.is_root_only());
                    Some(picture.logical)
                }
                SurfaceContent::Buffer(buffer) => {
                    self.counts.gpu_buffers += u64::from(frame.is_root_only());
                    Some(buffer.logical)
                }
                SurfaceContent::Keep => Some(part.layout.logical),
            },
            None => None,
        };
        self.stash_frame_planes(&mut frame);
        let keeps_root = frame
            .alone()
            .is_some_and(|root| matches!(root.content, SurfaceContent::Keep));
        if let Some(mut previous) = self.frames.remove(&window) {
            carry_root_damage(&previous, &mut frame);
            preserve_frame_dependencies(&mut previous, &mut frame);
            // Its generation never reaches a draw: its feedback ends now.
            if let Some(content) = superseded_content(window, &previous, &frame) {
                self.send(ToFloor::PresentationDiscarded {
                    content,
                    reason: PresentationDiscardReason::Replaced,
                });
            }
            self.give_back(window, previous);
        }
        if keeps_root && let Some(part) = frame.alone_mut() {
            // A root-only frame that kept content from the one it replaced
            // shows it with its own, newer layout.
            apply_layout(part);
        }
        self.frames.insert(window, frame);
        logical.is_some_and(|logical| self.sizes.insert(window, logical) != Some(logical))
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

    /// Record what this composition holds (where each part was placed
    /// and its layout) for the Debug mode, reusing the window's list. At
    /// debug level, log the parts when their set changed (a menu opening
    /// or closing): once per change, so the log stays small.
    pub(super) fn record_composed(&mut self, window: WindowId, frame: &SurfaceFrame) {
        let composed = self.composed.entry(window).or_default();
        let changed = composed.len() != frame.parts.len()
            || composed.iter().zip(&frame.parts).any(|(c, p)| c.id != p.id);
        composed.clear();
        composed.extend(frame.parts.iter().map(|part| ComposedPart {
            id: part.id,
            offset: part.offset,
            layout: part.layout,
        }));
        if !changed || !tracing::enabled!(tracing::Level::DEBUG) {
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
    }

    pub(crate) fn remove(&mut self, window: WindowId) {
        self.composed.remove(&window);
        self.sizes.remove(&window);
        self.generations.remove(&window);
        self.surfaces.remove(&window);
        self.frame_parts.remove(&window);
        self.frame_layouts.remove(&window);
        self.tree_windows.remove(&window);
        self.contents.remove(&window);
        self.return_pending_frame(window);
        if self.known.remove(&window) {
            self.gone.push(window);
        }
    }

    /// `window` says it shows `kind` now (the Floor tells only open
    /// windows, and only changes); kept until it closes.
    pub(crate) fn set_content(&mut self, window: WindowId, kind: ContentKind) {
        if kind == ContentKind::None {
            self.contents.remove(&window);
        } else {
            self.contents.insert(window, kind);
        }
    }

    /// What `window` says it shows (`wp_content_type_v1`); nothing, once
    /// it closed.
    #[must_use]
    pub fn content(&self, window: WindowId) -> ContentKind {
        self.contents.get(&window).copied().unwrap_or_default()
    }

    /// The size of the picture waiting for `window`, if one is.
    #[must_use]
    pub fn waiting(&self, window: WindowId) -> Option<(u32, u32)> {
        match &self.frames.get(&window)?.alone()?.content {
            SurfaceContent::Picture(picture) => Some((picture.width, picture.height)),
            _ => None,
        }
    }

    /// Whether `window` has had a picture and is not gone.
    #[must_use]
    pub fn has(&self, window: WindowId) -> bool {
        self.known.contains(&window)
    }

    /// What a host without a compositor does each frame (the nested tests'
    /// stand-in): the frame waiting for `window` is shown and given back,
    /// then a refresh shows the window ([`ToFloor::Presented`]). Returns
    /// whether a frame was waiting.
    pub fn show_pending(&mut self, window: WindowId) -> bool {
        let waiting = self.frames.remove(&window);
        let shown = waiting.is_some();
        if let Some(frame) = waiting {
            self.give_back(window, frame);
        }
        if let Some(&generation) = self.generations.get(&window) {
            self.send(ToFloor::Presented {
                windows: vec![livspeil_floor::server::PresentedWindow {
                    window,
                    generation,
                    zero_copy: false,
                }],
                time: None,
                sequence: 0,
                refresh_mhz: 0,
            });
        }
        shown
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
            || self
                .frames
                .get(&window)
                .is_some_and(|frame| frame.alone().is_none())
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
        let floor = self.floor.clone();
        self.after_gpu(move || floor.send(message));
    }

    /// Ask the Floor for the pictures of every window that has none
    /// waiting (the textures were lost).
    pub(crate) fn resend_all(&self) {
        for &window in &self.known {
            if !self.frames.contains_key(&window) {
                self.floor.send(ToFloor::Resend(window));
            }
        }
    }

    pub(super) fn return_pending_frame(&mut self, window: WindowId) {
        if let Some(frame) = self.frames.remove(&window) {
            self.give_back(window, frame);
        }
    }

    pub(crate) fn take_gone(&mut self) -> Vec<WindowId> {
        std::mem::take(&mut self.gone)
    }
}

/// The content identity of `previous` when `newer` replaces it before any
/// draw took it: the Floor then ends that generation's presentation
/// feedback at once. A resend under the same generation supersedes nothing.
pub(super) fn superseded_content(
    window: WindowId,
    previous: &SurfaceFrame,
    newer: &SurfaceFrame,
) -> Option<PresentedWindow> {
    (previous.generation != newer.generation).then_some(PresentedWindow {
        window,
        generation: previous.generation,
        zero_copy: false,
    })
}

/// A root picture replaced before it was drawn: what it changed is still
/// to upload, so the newer picture carries that damage too.
fn carry_root_damage(previous: &SurfaceFrame, next: &mut SurfaceFrame) {
    let (Some(previous), Some(next)) = (previous.alone(), next.alone_mut()) else {
        return;
    };
    if let (SurfaceContent::Picture(older), SurfaceContent::Picture(newer)) =
        (&previous.content, &mut next.content)
    {
        newer.changed = newer.changed.union(older.changed);
    }
}

/// Show a root part's content with the part's layout (a `Keep` frame's
/// newer layout applied to the content it kept).
fn apply_layout(part: &mut SurfacePart) {
    let layout = part.layout;
    match &mut part.content {
        SurfaceContent::Picture(picture) => {
            picture.logical = layout.logical;
            picture.opaque = layout.opaque;
        }
        SurfaceContent::Buffer(buffer) => {
            buffer.crop = layout.crop;
            buffer.logical = layout.logical;
            buffer.opaque = layout.opaque;
        }
        SurfaceContent::Keep => {}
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
