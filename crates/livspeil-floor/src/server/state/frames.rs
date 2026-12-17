// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Complete surface frames, frame callbacks and presentation feedback.

use super::*;

impl ServerState {
    /// Discard only the queued physical-presentation callbacks for the exact
    /// generation Live terminated. Unknown and stale identities are harmless;
    /// later generations remain queued. The callback ledger stays bounded by
    /// the existing per-window batch and callback limits.
    pub(super) fn discard_presentation(
        &mut self,
        content: PresentedWindow,
        reason: PresentationDiscardReason,
    ) {
        if self._presentation.is_none() {
            return;
        }
        let Some(batches) = self.presentation_callbacks.get_mut(&content.window) else {
            return;
        };
        if let Some(callbacks) = discard_presentation_batch(batches, content.generation) {
            for callback in callbacks {
                callback.discarded();
            }
        }
        if batches.is_empty() {
            self.presentation_callbacks.remove(&content.window);
        }
        tracing::debug!(
            window = content.window.0,
            generation = content.generation,
            ?reason,
            "floor: discarded terminal presentation feedback"
        );
    }

    /// A refresh showed `window` (Live's [`ToFloor::Presented`]), or no
    /// refresh did for a while ([`ServerState::answer_unrefreshed`]): every
    /// frame callback of its surfaces is answered, those filed with a frame
    /// sent to Live and those still on the surfaces, and its FIFO barriers
    /// are signalled. Nothing else answers a frame callback
    /// (`specs/floor.md`, part 6, invariant 1).
    pub(super) fn refreshed(&mut self, window: WindowId) {
        let Some(index) = self
            .windows
            .iter()
            .position(|candidate| candidate.id == window && candidate.mapped)
        else {
            return;
        };
        let Some(root) = self.windows[index].surface.clone() else {
            return;
        };
        let time = self.time();
        let filed: Vec<(WindowId, u64)> = self
            .surface_frame_callbacks
            .range((window, 0)..=(window, u64::MAX))
            .map(|(&key, _)| key)
            .collect();
        for key in filed {
            for callback in self
                .surface_frame_callbacks
                .remove(&key)
                .unwrap_or_default()
            {
                callback.done(time);
            }
        }
        let mut tree = Vec::new();
        collect_surface_tree(&root, (0, 0), &mut tree);
        collect_popups(&self.windows[index], &self.surface_parts, &mut tree);
        for (surface, _) in &tree {
            with_states(surface, |states| {
                let mut attributes = states.cached_state.get::<SurfaceAttributes>();
                for callback in attributes.current().frame_callbacks.drain(..) {
                    callback.done(time);
                }
            });
        }
        self.signal_fifo_tree(index);
        self.refreshed_since_tick.insert(window);
    }

    /// The hidden windows' refresh, once a `ServerOptions::unrefreshed_answer`
    /// (a second by default): every mapped window that no refresh showed
    /// since the last tick (on another workspace, minimized, covered) is
    /// answered, so its client goes on at a slow pace instead of stopping.
    /// Its callbacks may be filed with a frame or still on its surfaces
    /// (a frame of it Live has not taken yet), so every such window is.
    pub(super) fn answer_unrefreshed(&mut self) {
        let waiting: Vec<WindowId> = self
            .windows
            .iter()
            .filter(|window| window.mapped && !self.refreshed_since_tick.contains(&window.id))
            .map(|window| window.id)
            .collect();
        for window in waiting {
            self.refreshed(window);
        }
        self.refreshed_since_tick.clear();
    }

    /// Take back a returned frame's root picture (a buffer kept meanwhile
    /// is read and sent). A picture of an older lending (the window was
    /// unmapped since) is dropped.
    pub(super) fn take_back_root_picture(&mut self, window: WindowId, picture: Option<Picture>) {
        let Some(index) = self.windows.iter().position(|w| w.id == window) else {
            return;
        };
        let root_part = self.windows[index]
            .surface
            .as_ref()
            .and_then(|surface| self.surface_parts.get(&surface.id()).copied());
        let mut held = None;
        if let Some(mut picture) = picture {
            if let Some(part) =
                root_part.filter(|_| self.windows[index].content.lent == Some(picture.lend))
            {
                self.accept_lent_picture(picture.lend, window, part);
                picture.changed = Area::EMPTY;
                let content = &mut self.windows[index].content;
                content.lent = None;
                content.picture = Some(picture);
                content.dirty = false;
                held = content.held.take();
            } else if let Some(part) = root_part {
                self.release_lent_picture(picture.lend, window, part);
            } else {
                self.release_lent_picture_for_window(picture.lend, window);
            }
        }
        if let Some((buffer, damage)) = held {
            self.show(index, &buffer, damage);
            buffer.release();
        }
    }

    /// Emit tree snapshots after client dispatch has released Smithay's
    /// surface-tree locks. The commit callback only records content and
    /// schedules this work; it must not traverse the tree itself.
    pub(super) fn flush_surface_frames(&mut self) {
        for index in 0..self.windows.len() {
            if !self.windows[index].mapped {
                continue;
            }
            let window = self.windows[index].id;
            let signature = self.surface_tree_signature(index);
            match self
                .surface_tree_signatures
                .insert(window, signature.clone())
            {
                Some(previous) if previous != signature => {
                    self.pending_surface_frames.insert(window);
                }
                Some(_) | None => {}
            }
        }
        let pending = std::mem::take(&mut self.pending_surface_frames);
        for window in pending {
            if self.surface_frame_waits_on_child(window) {
                self.pending_surface_frames.insert(window);
                continue;
            }
            self.emit_surface_frame(window);
        }
    }

    /// A child has a newer SHM commit waiting for the frame that still owns
    /// its previous picture. Do not publish a duplicate snapshot until the
    /// older lending is returned and the replacement can be included.
    pub(super) fn surface_frame_waits_on_child(&self, window: WindowId) -> bool {
        self.windows
            .iter()
            .find(|candidate| candidate.id == window)
            .is_some_and(|candidate| {
                candidate
                    .child_content
                    .values()
                    .any(|content| content.held.is_some())
            })
    }

    /// Move callbacks that existed when a tree snapshot is built into that
    /// snapshot's generation. Callbacks added after this point remain on the
    /// surface and cannot be answered by an earlier frame.
    pub(super) fn take_surface_frame_callbacks(
        &mut self,
        tree: &[(WlSurface, (i32, i32))],
    ) -> Vec<WlCallback> {
        let mut callbacks = Vec::new();
        for (surface, _) in tree {
            let remaining = MAX_SURFACE_FRAME_CALLBACKS.saturating_sub(callbacks.len());
            if remaining == 0 {
                break;
            }
            with_states(surface, |states| {
                let mut attributes = states.cached_state.get::<SurfaceAttributes>();
                let count = attributes.current().frame_callbacks.len().min(remaining);
                callbacks.extend(attributes.current().frame_callbacks.drain(..count));
            });
        }
        if callbacks.len() == MAX_SURFACE_FRAME_CALLBACKS {
            tracing::warn!(
                limit = MAX_SURFACE_FRAME_CALLBACKS,
                "floor: surface frame callback snapshot truncated"
            );
        }
        callbacks
    }

    /// Return the currently visible part order and offsets without touching
    /// content ownership. Called only after dispatch has released Smithay's
    /// surface-tree locks.
    pub(super) fn surface_tree_signature(&self, index: usize) -> SurfaceTreeSignature {
        let Some(root) = self.windows[index].surface.as_ref() else {
            return Vec::new();
        };
        let mut tree = Vec::new();
        collect_surface_tree(root, (0, 0), &mut tree);
        collect_popups(&self.windows[index], &self.surface_parts, &mut tree);
        let root_offset = self.windows[index].content.offset;
        tree.into_iter()
            .filter_map(|(surface, offset)| {
                let part = self.surface_parts.get(&surface.id()).copied()?;
                let visible = surface == *root
                    || self.windows[index]
                        .child_content
                        .get(&part)
                        .is_some_and(|content| {
                            content.presented
                                || content.picture.is_some()
                                || content.gpu.is_some()
                                || content.dirty
                        });
                if !visible {
                    return None;
                }
                let content_offset = if surface == *root {
                    root_offset
                } else {
                    self.windows[index]
                        .child_content
                        .get(&part)
                        .map_or((0, 0), |content| content.offset)
                };
                let normalized = if surface == *root {
                    (0, 0)
                } else {
                    (
                        offset
                            .0
                            .saturating_add(content_offset.0)
                            .saturating_sub(root_offset.0),
                        offset
                            .1
                            .saturating_add(content_offset.1)
                            .saturating_sub(root_offset.1),
                    )
                };
                Some((part, normalized))
            })
            .collect()
    }

    /// Send `window`'s surface tree as one frame: every part's new content
    /// lent to Live, or `Keep` where Live's copy is current. A root whose
    /// content cannot be sent yet leaves the frame pending.
    pub(super) fn emit_surface_frame(&mut self, window: WindowId) {
        let Some(index) = self.windows.iter().position(|w| w.id == window) else {
            return;
        };
        let Some(root) = self.windows[index].surface.clone() else {
            return;
        };
        let mut tree = Vec::new();
        collect_surface_tree(&root, (0, 0), &mut tree);
        collect_popups(&self.windows[index], &self.surface_parts, &mut tree);
        if !self.surface_frame_has_capacity(index, &tree) {
            self.pending_surface_frames.insert(window);
            return;
        }
        let root_id = self.surface_part_id(&root);
        let root_keep = self.windows[index].content.keeps(tree.len() == 1, true);
        let root_content = if root_keep {
            SurfaceContent::Keep
        } else {
            match self.lend_part_content(index, PartOf::Root, root_id, &root) {
                Lent::Content(content) => content,
                Lent::Unsendable { presented } => {
                    // Live keeps its previous root, if any, until the next
                    // commit; a tree it shows is sent again then.
                    if presented {
                        self.pending_surface_frames.insert(window);
                    }
                    return;
                }
                Lent::Empty => {
                    // The root may still be lent as a root-only frame while
                    // a child commit schedules the first tree frame: wait
                    // for it to come back, or the child's update is lost.
                    self.pending_surface_frames.insert(window);
                    return;
                }
            }
        };
        let mut parts = Vec::with_capacity(tree.len());
        parts.push(SurfacePart {
            id: root_id,
            offset: (0, 0),
            layout: layout_of(&self.windows[index].content),
            content: root_content,
        });
        let root_offset = self.windows[index].content.offset;
        for (surface, surface_offset) in tree.iter().filter(|(surface, _)| *surface != root) {
            if let Some(part) = self.child_part(index, surface, *surface_offset, root_offset) {
                parts.push(part);
            }
        }
        let order: HashMap<SurfacePartId, usize> = tree
            .iter()
            .enumerate()
            .map(|(index, (surface, _))| (self.surface_part_id(surface), index))
            .collect();
        parts.sort_by_key(|part| order.get(&part.id).copied().unwrap_or(usize::MAX));
        // A root-only frame that kept the root leaves Live's tree copy of it
        // current; one with new root content makes the next tree carry it.
        let content = &mut self.windows[index].content;
        content.tree_presented = parts.len() > 1 || (root_keep && content.tree_presented);
        let generation = self.next_content_generation();
        let callbacks = self.take_surface_frame_callbacks(&tree);
        let presentation = self.take_presentation_callbacks(&tree);
        self.surface_frame_callbacks
            .insert((window, generation), callbacks);
        self.queue_presentation_callbacks(window, generation, presentation);
        self.out.send(FromFloor::Frame {
            window,
            frame: SurfaceFrame {
                generation,
                root: root_id,
                parts,
            },
        });
    }

    /// A child's part of a tree frame, placed in the root's visible
    /// coordinates: `Keep` where Live's copy is current, its new content
    /// lent, or nothing when it has none and Live shows none.
    fn child_part(
        &mut self,
        index: usize,
        surface: &WlSurface,
        surface_offset: (i32, i32),
        root_offset: (i32, i32),
    ) -> Option<SurfacePart> {
        let part = self.surface_part_id(surface);
        let child = self.windows[index].child_content.get(&part);
        let content_offset = child.map_or((0, 0), |content| content.offset);
        let layout = child.map_or_else(fallback_layout, layout_of);
        let keep = child.is_some_and(|content| content.keeps(false, false));
        let offset = (
            surface_offset
                .0
                .saturating_add(content_offset.0)
                .saturating_sub(root_offset.0),
            surface_offset
                .1
                .saturating_add(content_offset.1)
                .saturating_sub(root_offset.1),
        );
        let content = if keep {
            SurfaceContent::Keep
        } else {
            match self.lend_part_content(index, PartOf::Child(part), part, surface) {
                Lent::Content(content) => content,
                // What Live already shows of the part stays.
                Lent::Unsendable { presented: true } => SurfaceContent::Keep,
                Lent::Unsendable { presented: false } | Lent::Empty => return None,
            }
        };
        Some(SurfacePart {
            id: part,
            offset,
            layout,
            content,
        })
    }

    /// The content record of part `of` of window `index`.
    fn part_state_mut(&mut self, index: usize, of: PartOf) -> Option<&mut PartState> {
        let window = &mut self.windows[index];
        match of {
            PartOf::Root => Some(&mut window.content),
            PartOf::Child(part) => window.child_content.get_mut(&part),
        }
    }

    /// Lend part `id`'s new content to Live, the same way for a root and a
    /// child: its GPU commit (held until Live releases it) or its picture.
    /// A part has one or the other: a commit of either kind frees the
    /// other.
    fn lend_part_content(
        &mut self,
        index: usize,
        of: PartOf,
        id: SurfacePartId,
        surface: &WlSurface,
    ) -> Lent {
        let window = self.windows[index].id;
        let client = self.windows[index].client;
        let Some(gpu) = self
            .part_state_mut(index, of)
            .map(|state| state.gpu.clone())
        else {
            return Lent::Empty;
        };
        if let Some((buffer, commit)) = gpu {
            let described = self.gpu_ids.get(&buffer.id()).copied().and_then(|number| {
                Some((number, self.gpu_buffer(surface, &buffer, number, commit)?.0))
            });
            let Some(state) = self.part_state_mut(index, of) else {
                return Lent::Empty;
            };
            let Some((number, described)) = described else {
                // The commit cannot be described to Live (its buffer is gone
                // or its view is invalid): give it back once.
                let unsent = state.clear_gpu();
                state.dirty = false;
                let presented = state.presented;
                self.drop_unsent_gpu(unsent, None);
                return Lent::Unsendable { presented };
            };
            let release = state.gpu_release.take();
            state.gpu_sent();
            self.hold(number, commit, window, release);
            return Lent::Content(SurfaceContent::Buffer(described));
        }
        let Some(mut picture) = self
            .part_state_mut(index, of)
            .and_then(|state| state.picture.take())
        else {
            return Lent::Empty;
        };
        self.next_lend = self.next_lend.saturating_add(1).max(1);
        picture.lend = self.next_lend;
        if let Some(state) = self.part_state_mut(index, of) {
            state.lent = Some(picture.lend);
            state.dirty = false;
            state.presented = true;
        }
        self.remember_lent_picture(picture.lend, client, window, id, picture.pixels.len());
        Lent::Content(SurfaceContent::Picture(picture))
    }

    /// Send the content of a window that is one surface: a root-only
    /// complete frame, the one content message Live receives.
    pub(super) fn send_root_frame(
        &mut self,
        window: WindowId,
        root: SurfacePartId,
        generation: u64,
        layout: SurfaceLayout,
        content: SurfaceContent,
    ) {
        if !matches!(content, SurfaceContent::Keep)
            && let Some(w) = self.windows.iter_mut().find(|w| w.id == window)
        {
            // Live's tree copy of the root is older than this content.
            w.content.tree_presented = false;
        }
        // A root frame owns the callbacks committed with it, as a tree's
        // does; a resend under the same generation adds to them. Live gives
        // a GPU root's frame back (as `Keep`) once it shows the buffer.
        if !matches!(content, SurfaceContent::Keep)
            && let Some(surface) = self
                .windows
                .iter()
                .find(|w| w.id == window)
                .and_then(|w| w.surface.clone())
        {
            let callbacks = self.take_surface_frame_callbacks(&[(surface, (0, 0))]);
            self.surface_frame_callbacks
                .entry((window, generation))
                .or_default()
                .extend(callbacks);
        }
        self.out.send(FromFloor::Frame {
            window,
            frame: SurfaceFrame {
                generation,
                root,
                parts: vec![SurfacePart {
                    id: root,
                    offset: (0, 0),
                    layout,
                    content,
                }],
            },
        });
    }

    /// Allocate one identity for every content snapshot crossing the
    /// Floor-to-Live boundary. The counter is shared by legacy pictures,
    /// DMA-BUF commits and complete surface-tree frames so a delayed output
    /// report can never collide with a newer content submission.
    pub(super) fn next_content_generation(&mut self) -> u64 {
        let generation = self.next_surface_frame;
        self.next_surface_frame = self.next_surface_frame.saturating_add(1).max(1);
        generation
    }

    /// Check admission for every GPU commit that a complete frame would
    /// transfer to Live. The check is done before taking any picture or
    /// signaling any release, so a saturated buffer leaves the whole frame
    /// pending rather than producing a partially-owned snapshot.
    pub(super) fn surface_frame_has_capacity(
        &self,
        index: usize,
        tree: &[(WlSurface, (i32, i32))],
    ) -> bool {
        let mut needed = HashMap::<u64, usize>::new();
        let Some(root) = self.windows[index].surface.as_ref() else {
            return false;
        };
        let root_keep = self.windows[index].content.keeps(tree.len() == 1, true);
        // A buffer without a ledger needs no hold: emitting the frame gives
        // it back, so it is not counted.
        if !root_keep
            && let Some((buffer, _)) = self.windows[index].content.gpu.as_ref()
            && let Some(id) = self.gpu_ids.get(&buffer.id()).copied()
        {
            *needed.entry(id).or_default() += 1;
        }
        for (surface, _) in tree.iter().filter(|(surface, _)| surface.id() != root.id()) {
            let Some(part) = self.surface_parts.get(&surface.id()).copied() else {
                continue;
            };
            let keep = self.windows[index]
                .child_content
                .get(&part)
                .is_some_and(|content| content.keeps(false, false));
            if keep {
                continue;
            }
            let Some((buffer, _)) = self.windows[index]
                .child_content
                .get(&part)
                .and_then(|content| content.gpu.as_ref())
            else {
                continue;
            };
            let Some(id) = self.gpu_ids.get(&buffer.id()).copied() else {
                continue;
            };
            *needed.entry(id).or_default() += 1;
        }
        needed.into_iter().all(|(id, count)| {
            self.gpu
                .get(&id)
                .is_some_and(|gpu| gpu.held.len().saturating_add(count) <= MAX_HELD)
        })
    }

    /// Return a complete surface-tree frame. Each picture is accepted only
    /// by the part whose lending number produced it; DMA-BUF ownership goes
    /// through the existing commit-number release ledger. Validation is
    /// advisory here: even a malformed frame must still return any content
    /// it carries, or a client-side bug could strand server-owned buffers.
    pub(super) fn frame_done_surface(&mut self, window: WindowId, frame: SurfaceFrame) {
        // A returned frame gives content back; it answers no callback and
        // signals no barrier: the refresh does ([`ServerState::refreshed`]).
        if frame.validate().is_err() {
            tracing::warn!(window = ?window, "floor: ignoring invalid returned surface frame");
        }
        let Some(index) = self.windows.iter().position(|w| w.id == window) else {
            for part in frame.parts {
                match part.content {
                    SurfaceContent::Picture(picture) => {
                        self.release_lent_picture_for_window(picture.lend, window);
                    }
                    SurfaceContent::Buffer(buffer) => {
                        self.release_gpu_for(buffer.id, buffer.commit, Some(window));
                    }
                    SurfaceContent::Keep => {}
                }
            }
            return;
        };
        let root = self.windows[index]
            .surface
            .as_ref()
            .and_then(|surface| self.surface_parts.get(&surface.id()).copied());
        let mut root_picture = None;
        for part in frame.parts {
            match part.content {
                SurfaceContent::Picture(picture) => {
                    let owner = self.lent_picture_part(index, picture.lend);
                    if owner == root && root_picture.is_none() {
                        root_picture = Some(picture);
                    } else if let Some(owner) = owner {
                        self.return_child_picture(index, owner, picture);
                    }
                }
                SurfaceContent::Buffer(buffer) => {
                    self.release_gpu_for(buffer.id, buffer.commit, Some(window));
                }
                SurfaceContent::Keep => {}
            }
        }
        self.take_back_root_picture(window, root_picture);
    }

    /// Capture presentation callbacks at the same ownership boundary as the
    /// content sent to Live. They are completed only after the session host
    /// reports the corresponding physical vblank.
    pub(super) fn take_presentation_callbacks(
        &self,
        tree: &[(WlSurface, (i32, i32))],
    ) -> Vec<PresentationFeedbackCallback> {
        if self._presentation.is_none() {
            return Vec::new();
        }
        let mut callbacks = Vec::new();
        for (surface, _) in tree {
            let remaining = MAX_SURFACE_FRAME_CALLBACKS.saturating_sub(callbacks.len());
            if remaining == 0 {
                break;
            }
            with_states(surface, |states| {
                let mut feedback = states.cached_state.get::<PresentationFeedbackCachedState>();
                let cached = feedback.current();
                callbacks.extend(drain_up_to(&mut cached.callbacks, remaining));
                for callback in cached.callbacks.drain(..) {
                    callback.discarded();
                }
            });
        }
        if callbacks.len() == MAX_SURFACE_FRAME_CALLBACKS {
            tracing::warn!(
                limit = MAX_SURFACE_FRAME_CALLBACKS,
                "floor: presentation feedback snapshot truncated"
            );
        }
        callbacks
    }

    pub(super) fn queue_presentation_callbacks(
        &mut self,
        window: WindowId,
        generation: u64,
        callbacks: Vec<PresentationFeedbackCallback>,
    ) {
        if callbacks.is_empty() {
            return;
        }
        let batches = self.presentation_callbacks.entry(window).or_default();
        if let Some(discarded) =
            insert_presentation_batch(batches, generation, callbacks, MAX_PRESENTATION_BATCHES)
        {
            for callback in discarded {
                callback.discarded();
            }
            tracing::warn!(
                ?window,
                generation,
                limit = MAX_PRESENTATION_BATCHES,
                "floor: presentation feedback queue truncated"
            );
        }
    }

    /// Complete the exact callback batch for every window in a physically
    /// presented frame. Older generations were superseded before reaching
    /// the output and are discarded according to `wp_presentation_time`;
    /// future generations remain queued for their own output report.
    pub(super) fn presented(
        &mut self,
        windows: Vec<PresentedWindow>,
        time: Option<Duration>,
        sequence: u64,
        refresh_mhz: u32,
    ) {
        let refresh = (refresh_mhz != 0).then(|| {
            Refresh::fixed(Duration::from_nanos(
                1_000_000_000_000u64 / u64::from(refresh_mhz),
            ))
        });
        let output = self.output.clone();
        // Without both a monotonic vblank time and a refresh interval there
        // is no presentation claim to make.
        let timing = time.zip(refresh);
        let shown: Vec<WindowId> = windows.iter().map(|w| w.window).collect();
        for PresentedWindow {
            window,
            generation,
            zero_copy,
        } in windows
        {
            let Some(batches) = self.presentation_callbacks.get_mut(&window) else {
                continue;
            };
            let older = superseded_presentation_generations(batches, generation);
            let Some(latest) = batches.remove(&generation) else {
                for old_generation in older {
                    if let Some(callbacks) = batches.remove(&old_generation) {
                        for callback in callbacks {
                            callback.discarded();
                        }
                    }
                }
                continue;
            };
            for old_generation in older {
                if old_generation == generation {
                    continue;
                }
                if let Some(callbacks) = batches.remove(&old_generation) {
                    for callback in callbacks {
                        callback.discarded();
                    }
                }
            }
            let Some((time, refresh)) = timing else {
                for callback in latest {
                    callback.discarded();
                }
                tracing::debug!(
                    ?window,
                    sequence,
                    "floor: discarded presentation feedback without monotonic vblank timing"
                );
                continue;
            };
            let flags = if zero_copy {
                smithay::reexports::wayland_protocols::wp::presentation_time::server::wp_presentation_feedback::Kind::Vsync
                    | smithay::reexports::wayland_protocols::wp::presentation_time::server::wp_presentation_feedback::Kind::ZeroCopy
            } else {
                smithay::reexports::wayland_protocols::wp::presentation_time::server::wp_presentation_feedback::Kind::Vsync
            };
            for callback in latest {
                callback.presented(&output, time, refresh, sequence, flags);
            }
        }
        for window in shown {
            self.refreshed(window);
        }
    }

    /// Release FIFO barriers only after Live has consumed the complete frame
    /// that contains the corresponding surface. A barrier is not a substitute
    /// for display presentation: the nested/session host owns that later
    /// output boundary, while Floor owns client commit ordering.
    pub(super) fn signal_fifo(&mut self, surface: &WlSurface) {
        let released = with_states(surface, |states| {
            let Some(barrier) = states
                .cached_state
                .get::<FifoBarrierCachedState>()
                .current()
                .barrier
                .as_ref()
                .cloned()
            else {
                return false;
            };
            if barrier.is_signaled() {
                return false;
            }
            barrier.signal();
            true
        });
        if !released {
            return;
        }
        let Some(client) = surface.client() else {
            return;
        };
        let dh = self.dh.clone();
        self.client_compositor_state(&client)
            .blocker_cleared(self, &dh);
    }

    pub(super) fn signal_fifo_tree(&mut self, index: usize) {
        let Some(window) = self.windows.get(index) else {
            return;
        };
        let Some(root) = window.surface.as_ref() else {
            return;
        };
        let mut tree = Vec::new();
        collect_surface_tree(root, (0, 0), &mut tree);
        collect_popups(window, &self.surface_parts, &mut tree);
        for (surface, _) in tree {
            self.signal_fifo(&surface);
        }
    }

    /// Find the actual surface part that owns a returned SHM picture. The
    /// part id in a client-returned frame is untrusted; the lend number is
    /// the ownership capability issued by this server.
    pub(super) fn lent_picture_part(&self, index: usize, lend: u64) -> Option<SurfacePartId> {
        let window = self.windows.get(index)?;
        let root = window
            .surface
            .as_ref()
            .and_then(|surface| self.surface_parts.get(&surface.id()).copied());
        if root.is_some() && window.content.lent == Some(lend) {
            return root;
        }
        window
            .child_content
            .iter()
            .find_map(|(&part, content)| (content.lent == Some(lend)).then_some(part))
    }

    pub(super) fn return_child_picture(
        &mut self,
        index: usize,
        part: SurfacePartId,
        mut picture: Picture,
    ) {
        let window = self.windows[index].id;
        let Some(surface) = self.surfaces.iter().find_map(|(object, surface)| {
            (self.surface_parts.get(object) == Some(&part)).then(|| surface.clone())
        }) else {
            self.release_lent_picture(picture.lend, window, part);
            return;
        };
        let matches = self.windows[index]
            .child_content
            .get(&part)
            .is_some_and(|content| content.lent == Some(picture.lend));
        if !matches {
            self.release_lent_picture(picture.lend, window, part);
            return;
        }
        self.accept_lent_picture(picture.lend, window, part);
        let held = {
            let Some(content) = self.windows[index].child_content.get_mut(&part) else {
                return;
            };
            content.lent = None;
            picture.changed = Area::EMPTY;
            content.picture = Some(picture);
            content.dirty = false;
            content.held.take()
        };
        if let Some((buffer, damage)) = held {
            self.show_child(index, part, &surface, &buffer, damage);
            buffer.release();
        }
    }
}

/// Snapshot the current painter-order tree and accumulate each surface's
/// location in root-surface logical coordinates. Called only outside commit
/// callbacks, after dispatch has released Smithay's tree locks. Smithay's
/// ordered traversal includes the parent sentinel, so children placed below
/// the parent remain below it in the detached frame.
pub(super) fn tree_exceeds_snapshot_budget(surface: &WlSurface) -> Option<(usize, usize)> {
    // `with_surface_tree_upward` preserves the parent sentinel's stacking
    // position, but its implementation recursively descends the client tree.
    // Walk the public child lists iteratively first so an untrusted client
    // cannot turn that convenience helper into a stack overflow.
    let mut pending = vec![(surface.clone(), 0usize)];
    let mut seen = 0usize;
    while let Some((surface, depth)) = pending.pop() {
        if seen >= MAX_SURFACE_TREE_NODES {
            return Some((seen.saturating_add(1), depth));
        }
        if depth > MAX_SURFACE_TREE_DEPTH {
            return Some((seen, depth));
        }
        seen += 1;
        let children = get_children(&surface);
        if depth == MAX_SURFACE_TREE_DEPTH && !children.is_empty() {
            return Some((seen, depth.saturating_add(1)));
        }
        if seen
            .saturating_add(pending.len())
            .saturating_add(children.len())
            > MAX_SURFACE_TREE_NODES
        {
            return Some((
                seen.saturating_add(pending.len())
                    .saturating_add(children.len()),
                depth,
            ));
        }
        pending.extend(children.into_iter().rev().map(|child| (child, depth + 1)));
    }
    None
}

/// Visit a surface tree without entering Smithay's recursive traversal
/// helpers. The return value is false when the bounded walk could not visit
/// the whole tree.
pub(super) fn walk_surface_tree_bounded(
    root: &WlSurface,
    mut visit: impl FnMut(&WlSurface),
) -> bool {
    let mut pending = vec![root.clone()];
    let mut seen = 0usize;
    while let Some(surface) = pending.pop() {
        if seen >= MAX_SURFACE_TREE_NODES {
            return false;
        }
        seen += 1;
        visit(&surface);
        let children = get_children(&surface);
        if seen
            .saturating_add(pending.len())
            .saturating_add(children.len())
            > MAX_SURFACE_TREE_NODES
        {
            return false;
        }
        pending.extend(children.into_iter().rev());
    }
    true
}

/// Return whether Smithay's recursive effective-sync lookup would exceed the
/// safe parent-chain depth. Keep this check separate from the snapshot walk:
/// commits consult effective sync before a frame can be scheduled.
pub(super) fn surface_parent_chain_exceeds_depth(surface: &WlSurface) -> bool {
    let mut current = surface.clone();
    let mut depth = 0usize;
    while let Some(parent) = get_parent(&current) {
        depth += 1;
        if depth > MAX_SURFACE_TREE_DEPTH {
            return true;
        }
        current = parent;
    }
    false
}

pub(super) fn collect_surface_tree(
    surface: &WlSurface,
    offset: (i32, i32),
    tree: &mut Vec<(WlSurface, (i32, i32))>,
) {
    if let Some((nodes, depth)) = tree_exceeds_snapshot_budget(surface) {
        tracing::warn!(
            limit = MAX_SURFACE_TREE_NODES,
            depth_limit = MAX_SURFACE_TREE_DEPTH,
            observed_nodes = nodes,
            observed_depth = depth,
            "floor: surface tree snapshot rejected before recursive traversal"
        );
        // Keep the root visible and preserve the root's ownership path. The
        // oversized descendants remain client-owned and are not lent into an
        // incomplete frame.
        tree.push((surface.clone(), offset));
        return;
    }
    let mut ordered = Vec::new();
    let seen = std::cell::Cell::new(0usize);
    let truncated = std::cell::Cell::new(false);
    with_surface_tree_upward(
        surface,
        (),
        |_surface, _states, _| {
            if seen.get() >= MAX_SURFACE_TREE_NODES {
                truncated.set(true);
                TraversalAction::Break
            } else {
                TraversalAction::DoChildren(())
            }
        },
        |surface, _states, _| {
            if seen.get() < MAX_SURFACE_TREE_NODES {
                ordered.push(surface.clone());
                seen.set(seen.get() + 1);
            } else {
                truncated.set(true);
            }
        },
        |_surface, _states, _| true,
    );
    let root_id = surface.id();
    let mut offset_chain_truncated = false;
    for surface in ordered {
        // Painter order is not topology order: a child placed below its
        // parent may be visited first. Resolve coordinates from the parent
        // chain instead of relying on an earlier traversal callback having
        // populated a cache entry for the parent.
        let mut chain = Vec::new();
        let mut current = surface.clone();
        let mut depth = 0;
        while current.id() != root_id && depth < MAX_SURFACE_TREE_NODES {
            let Some(parent) = get_parent(&current) else {
                break;
            };
            let location = with_states(&current, |states| {
                states
                    .cached_state
                    .get::<SubsurfaceCachedState>()
                    .current()
                    .location
            });
            chain.push(location);
            current = parent;
            depth += 1;
        }
        if current.id() != root_id && depth == MAX_SURFACE_TREE_NODES {
            offset_chain_truncated = true;
        }
        let at = chain.iter().rev().fold(offset, |at, location| {
            (
                at.0.saturating_add(location.x),
                at.1.saturating_add(location.y),
            )
        });
        tree.push((surface, at));
    }
    if truncated.get() {
        tracing::warn!(
            limit = MAX_SURFACE_TREE_NODES,
            "floor: surface tree snapshot truncated"
        );
    }
    if offset_chain_truncated {
        tracing::warn!(
            limit = MAX_SURFACE_TREE_NODES,
            "floor: surface offset chain truncated"
        );
    }
}

/// Add the XDG popups owned by a toplevel to its frame snapshot, each with
/// its own subsurface tree. Popups are separate shell roles rather than
/// subsurfaces, so the walk of the root's tree does not visit them.
///
/// Offsets are surface origins in root-surface coordinates, like the
/// subsurface walk's: a popup's is its visible surface origin
/// ([`popup_surface_origin`]) plus the root's own geometry offset.
pub(super) fn collect_popups(
    window: &Window,
    parts: &HashMap<ObjectId, SurfacePartId>,
    tree: &mut Vec<(WlSurface, (i32, i32))>,
) {
    let mapped = window
        .popups
        .iter()
        .filter(|popup| popup.surface.alive() && popup.committed);
    for popup in mapped {
        let room = MAX_SURFACE_TREE_NODES.saturating_sub(tree.len());
        let Some(origin) = popup_surface_origin(window, parts, popup)
            .and_then(|origin| checked_point_add(origin, window.content.offset))
        else {
            continue;
        };
        // A popup is a surface tree: its subsurfaces (where GTK and Firefox
        // draw a menu's content) are placed from its origin, in its painter
        // order.
        let mut popup_tree = Vec::new();
        collect_surface_tree(popup.surface.wl_surface(), origin, &mut popup_tree);
        if popup_tree.len() > room {
            tree.extend(popup_tree.into_iter().take(room));
            tracing::warn!(
                limit = MAX_SURFACE_TREE_NODES,
                "floor: popup snapshot truncated"
            );
            return;
        }
        tree.extend(popup_tree);
    }
}

/// Return callback generations that cannot still be presented once an output
/// reports `shown`. A report for generation B supersedes A, but never a
/// generation queued after B; this is the ordering rule that prevents a
/// delayed A/B submission from acknowledging B for A.
pub(super) fn superseded_presentation_generations<T>(
    batches: &BTreeMap<u64, T>,
    shown: u64,
) -> Vec<u64> {
    batches
        .range(..=shown)
        .map(|(&generation, _)| generation)
        .collect()
}

/// Remove one exact callback generation, leaving both older and future
/// generations untouched. Repeated or unknown generations return `None`.
fn discard_presentation_batch<T>(
    batches: &mut BTreeMap<u64, Vec<T>>,
    generation: u64,
) -> Option<Vec<T>> {
    batches.remove(&generation)
}

/// Add callbacks to a content generation without losing callbacks already
/// captured for a resend of that generation. Returns the batch evicted by the
/// bounded ledger, if any.
pub(super) fn insert_presentation_batch<T>(
    batches: &mut BTreeMap<u64, Vec<T>>,
    generation: u64,
    callbacks: Vec<T>,
    limit: usize,
) -> Option<Vec<T>> {
    if limit == 0 {
        return Some(callbacks);
    }
    if let Some(existing) = batches.get_mut(&generation) {
        existing.extend(callbacks);
        return None;
    }
    let evicted = (batches.len() >= limit)
        .then(|| batches.pop_first().map(|(_, callbacks)| callbacks))
        .flatten();
    batches.insert(generation, callbacks);
    evicted
}

#[cfg(test)]
mod presentation_callback_drain_tests {
    use std::collections::BTreeMap;

    use super::{
        discard_presentation_batch, drain_up_to, insert_presentation_batch,
        superseded_presentation_generations,
    };

    #[test]
    fn terminal_discard_removes_only_exact_generation_once() {
        let mut batches = BTreeMap::new();
        batches.insert(4, vec![4]);
        batches.insert(8, vec![8]);

        assert_eq!(discard_presentation_batch(&mut batches, 4), Some(vec![4]));
        assert_eq!(discard_presentation_batch(&mut batches, 4), None);
        assert_eq!(discard_presentation_batch(&mut batches, 99), None);
        assert_eq!(batches, BTreeMap::from([(8, vec![8])]));
    }

    #[test]
    fn draining_empty_callbacks_with_full_limit_is_safe() {
        let mut callbacks: Vec<()> = Vec::new();

        assert!(drain_up_to(&mut callbacks, 256).next().is_none());
        assert!(callbacks.is_empty());
    }

    #[test]
    fn draining_short_list_with_full_limit_drains_only_available_items() {
        let mut callbacks = vec![1, 2];

        assert_eq!(drain_up_to(&mut callbacks, 256).collect::<Vec<_>>(), [1, 2]);
        assert!(callbacks.is_empty());
    }

    #[test]
    fn draining_up_to_limit_preserves_the_remainder() {
        let mut callbacks = vec![1, 2, 3, 4];

        assert_eq!(drain_up_to(&mut callbacks, 2).collect::<Vec<_>>(), [1, 2]);
        assert_eq!(callbacks, [3, 4]);
    }

    #[test]
    fn presentation_generation_order_never_selects_a_future_commit() {
        let mut batches = BTreeMap::new();
        batches.insert(10, ());
        batches.insert(11, ());

        assert_eq!(superseded_presentation_generations(&batches, 10), [10]);
        assert_eq!(superseded_presentation_generations(&batches, 11), [10, 11]);
        assert_eq!(superseded_presentation_generations(&batches, 9), []);
    }

    #[test]
    fn same_generation_callbacks_are_merged_for_a_resend() {
        let mut batches = BTreeMap::new();
        assert_eq!(
            insert_presentation_batch(&mut batches, 7, vec![1, 2], 2),
            None
        );
        assert_eq!(insert_presentation_batch(&mut batches, 7, vec![3], 2), None);
        assert_eq!(batches.get(&7), Some(&vec![1, 2, 3]));
    }

    #[test]
    fn new_generations_evict_only_the_oldest_bounded_batch() {
        let mut batches = BTreeMap::new();
        insert_presentation_batch(&mut batches, 7, vec![7], 2);
        insert_presentation_batch(&mut batches, 9, vec![9], 2);
        assert_eq!(
            insert_presentation_batch(&mut batches, 11, vec![11], 2),
            Some(vec![7])
        );
        assert_eq!(batches.keys().copied().collect::<Vec<_>>(), [9, 11]);
    }

    #[test]
    fn zero_limit_discards_without_growing_the_ledger() {
        let mut batches = BTreeMap::new();
        assert_eq!(
            insert_presentation_batch(&mut batches, 7, vec![1, 2], 0),
            Some(vec![1, 2])
        );
        assert!(batches.is_empty());
    }
}

/// Which content record of a window a part's state is.
#[derive(Clone, Copy, Debug)]
enum PartOf {
    Root,
    Child(SurfacePartId),
}

/// What a part's new content became for a frame.
#[derive(Debug)]
enum Lent {
    /// Its picture or GPU commit, lent to Live.
    Content(SurfaceContent),
    /// Its GPU commit could not be described to Live and went back to the
    /// client; `presented`: Live shows earlier content of the part.
    Unsendable { presented: bool },
    /// It has no content to send.
    Empty,
}
