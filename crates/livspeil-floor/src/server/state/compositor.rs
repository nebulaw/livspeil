// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The compositor protocol: commits and surface destruction.

use super::*;

impl CompositorHandler for ServerState {
    fn compositor_state(&mut self) -> &mut CompositorState {
        &mut self.compositor
    }

    fn client_compositor_state<'a>(&self, client: &'a Client) -> &'a CompositorClientState {
        if let Some(data) = client.get_data::<ClientState>() {
            return &data.compositor;
        }
        match client.get_data::<smithay::xwayland::XWaylandClientData>() {
            Some(data) => &data.compositor_state,
            // Every other client is inserted with a ClientState.
            None => {
                static FALLBACK: std::sync::OnceLock<CompositorClientState> =
                    std::sync::OnceLock::new();
                FALLBACK.get_or_init(CompositorClientState::default)
            }
        }
    }

    fn new_surface(&mut self, surface: &WlSurface) {
        self.surface_part_id(surface);
        self.surfaces.insert(surface.id(), surface.clone());
        // A GPU buffer is used once the client's GPU finished drawing it;
        // until then the commit waits. With explicit sync the commit's
        // acquire point says when (it is signalled); without, its file
        // polls readable then (implicit sync).
        // A commit waiting on a point never comes once its surface is
        // gone: its source goes, and its release point is signalled.
        add_destruction_hook::<Self, _>(surface, |state, surface| {
            let object = surface.id();
            state.surfaces.remove(&object);
            if let Some(part_id) = state.surface_parts.remove(&object) {
                let mut changed_window = None;
                let mut destroyed_window = None;
                let mut destroyed_dnd_icon = None;
                let mut released = Vec::new();
                for window in &mut state.windows {
                    if window
                        .surface
                        .as_ref()
                        .is_some_and(|root| root.id() == object)
                    {
                        destroyed_window = Some(window.id);
                        if matches!(&window.shell, Shell::DndIcon(_)) {
                            destroyed_dnd_icon = Some((window.id, window.client, window.mapped));
                        }
                        let mut dropped = window.content.unmap();
                        for (_, mut part) in window.child_content.drain() {
                            dropped.add(part.unmap());
                        }
                        released.push((window.client, dropped));
                    } else if let Some(mut part) = window.child_content.remove(&part_id) {
                        released.push((window.client, part.unmap()));
                        changed_window = Some(window.id);
                    }
                    if let Some(popup_index) = window
                        .popups
                        .iter()
                        .position(|popup| popup.surface.wl_surface().id() == object)
                    {
                        let parents = popup_parents(window.surface.as_ref(), &window.popups);
                        let old = std::mem::take(&mut window.popups);
                        let mut retained = Vec::with_capacity(old.len());
                        let mut removed = 0usize;
                        for (index, popup) in old.into_iter().enumerate() {
                            let in_subtree = index == popup_index
                                || popup_descends_from(&parents, index, popup_index)
                                    .is_some_and(|descendant| descendant);
                            if in_subtree {
                                removed += 1;
                            } else {
                                retained.push(popup);
                            }
                        }
                        window.popups = retained;
                        changed_window = Some(window.id);
                        tracing::debug!(window = ?window.id, removed, "floor server: popup destroyed");
                        if removed > 1 {
                            tracing::debug!(
                                window = ?window.id,
                                removed,
                                "floor: removed popup subtree after parent destruction"
                            );
                        }
                    }
                }
                for (client, dropped) in released {
                    state.settle_dropped(client, dropped);
                }
                if let Some(window) = destroyed_window {
                    state.forget_surface_frame_state(window);
                }
                if let Some((window, client, mapped)) = destroyed_dnd_icon {
                    if let Some(index) = state
                        .windows
                        .iter()
                        .position(|candidate| candidate.id == window)
                    {
                        let window = state.windows.remove(index);
                        if let Some(surface) = window.surface.as_ref() {
                            state.output.leave(surface);
                        }
                    }
                    state.forget_surface_frame_state(window);
                    if mapped {
                        state.out.send(FromFloor::Closed(window));
                    }
                    tracing::debug!(?window, ?client, "floor: drag icon surface destroyed");
                }
                if let Some(window) = changed_window {
                    state.pending_surface_frames.insert(window);
                }
            }
            let id = surface.id();
            if state.popup_grab.as_ref().is_some_and(PopupGrab::has_ended) {
                state.popup_grab = None;
            }
            state.drop_waits(|w| w.surface == id);
            if let Some(kept) = state.unpaired.remove(&id) {
                kept.drop_now();
            }
        });
        add_pre_commit_hook::<Self, _>(surface, |state, _dh, surface| {
            let (dmabuf, acquire, release, unsynced) = with_states(surface, |states| {
                let mut attributes = states.cached_state.get::<SurfaceAttributes>();
                let buffer = match attributes.pending().buffer.as_ref() {
                    Some(BufferAssignment::NewBuffer(buffer)) => Some(buffer.clone()),
                    _ => None,
                };
                let dmabuf = buffer.as_ref().and_then(|b| get_dmabuf(b).cloned().ok());
                let mut points = states.cached_state.get::<DrmSyncobjCachedState>();
                let pending = points.pending();
                let acquire = pending.acquire_point.clone();
                let release = pending.release_point.clone();
                let no_points = acquire.is_none() && release.is_none();
                // A surface with explicit sync must have both points with
                // every buffer (Smithay checks the other cases).
                let unsynced = if buffer.is_some() && no_points {
                    states
                        .data_map
                        .get::<RefCell<Option<WpLinuxDrmSyncobjSurfaceV1>>>()
                        .and_then(|cell| cell.try_borrow().ok().and_then(|s| s.clone()))
                } else {
                    None
                };
                (dmabuf, acquire, release, unsynced)
            });
            if let Some(syncobj) = unsynced {
                syncobj.post_error(
                    SyncobjError::NoAcquirePoint,
                    "a buffer without an acquire point",
                );
                return;
            }
            let Some(dmabuf) = dmabuf else {
                return;
            };
            if let Some(acquire) = acquire
                && state.wait_for_point(surface, &acquire, release)
            {
                return;
            }
            let Ok((blocker, source)) = dmabuf.generate_blocker(Interest::READ) else {
                // Already done.
                return;
            };
            let Some(client) = surface.client() else {
                return;
            };
            let inserted = state.handle.insert_source(source, move |(), _, data| {
                let dh = data.state.dh.clone();
                data.state
                    .client_compositor_state(&client)
                    .blocker_cleared(&mut data.state, &dh);
                Ok(())
            });
            if inserted.is_ok() {
                add_blocker(surface, blocker);
            }
        });
    }

    fn commit(&mut self, surface: &WlSurface) {
        if self.commit_refused(surface) {
            return;
        }
        self.popup_manager.commit(surface);
        let Some(root) = self.commit_root(surface) else {
            return;
        };
        let Some(index) = self.index_of(&root) else {
            self.commit_without_window(surface, &root);
            return;
        };
        if surface == &root && !self.layer_ready(index, &root) {
            return;
        }
        if surface == &root {
            self.commit_window_root(index, &root);
        } else {
            self.commit_child(index, surface);
        }
    }
}

impl ServerState {
    /// Whether nothing of this commit is shown: the client was cut off by a
    /// protocol error in it (Smithay applies it all the same), or it asks
    /// for a buffer transform, which is refused with a protocol error.
    fn commit_refused(&mut self, surface: &WlSurface) -> bool {
        if self.cut_off(surface) {
            return true;
        }
        let transform = with_states(surface, |states| {
            states
                .cached_state
                .get::<SurfaceAttributes>()
                .current()
                .buffer_transform
        });
        if transform != wl_output::Transform::Normal {
            surface.post_error(
                wl_surface::Error::InvalidTransform,
                "buffer transforms are not supported",
            );
            return true;
        }
        false
    }

    /// The root surface of the window `surface` belongs to. A popup is a
    /// surface tree like a window (GTK and Firefox draw a menu's content in
    /// a subsurface of the popup surface): the subsurface parent chain is
    /// followed to the top of the tree, and a tree topped by an XDG popup (a
    /// shell child, not a compositor-tree child) belongs to the popup's
    /// toplevel. A chain past the work limit is a protocol error.
    fn commit_root(&self, surface: &WlSurface) -> Option<WlSurface> {
        let Some(top) = root_of(surface) else {
            tracing::warn!(
                limit = MAX_SURFACE_TREE_NODES,
                "floor: rejecting surface request with an over-deep parent chain"
            );
            surface.post_error(
                wl_surface::Error::InvalidSize,
                "surface tree exceeds the compositor work limit",
            );
            return None;
        };
        let popup_root = self
            .windows
            .iter()
            .find(|window| {
                window
                    .popups
                    .iter()
                    .any(|popup| popup.surface.wl_surface() == &top)
            })
            .and_then(|window| window.surface.clone());
        Some(popup_root.unwrap_or(top))
    }

    /// A commit to a surface tree that is no window (yet): its buffers go
    /// back, except an X11 window's surface not paired yet, which keeps its
    /// buffer for when it is.
    fn commit_without_window(&mut self, surface: &WlSurface, root: &WlSurface) {
        Self::release_children(root);
        if surface == root && self.keep_unpaired(root) {
            return;
        }
        // A popup or a surface with no role: its picture is not shown.
        signal(with_states(root, release_of));
        if let (Some(BufferAssignment::NewBuffer(buffer)), _) = take_commit(root) {
            buffer.release();
        }
    }

    /// Whether a root commit of window `index` may be shown: a layer
    /// surface waits for its first configure and its ack, and its commit
    /// arranges the layers again.
    fn layer_ready(&mut self, index: usize, root: &WlSurface) -> bool {
        if self.windows[index].layer.is_none() {
            return true;
        }
        let layer = match &self.windows[index].shell {
            Shell::Layer(layer) => layer.clone(),
            Shell::Xdg(_) | Shell::X11(_) | Shell::InputMethod(_) | Shell::DndIcon(_) => {
                return false;
            }
        };
        if !Self::layer_initial_configure_sent(root) {
            self.arrange_layers();
            return false;
        }
        if !Self::layer_configured(root) {
            layer.ensure_configured();
            return false;
        }
        self.arrange_layers();
        true
    }

    /// A commit to a subsurface or popup of window `index`. A synchronized
    /// subsurface waits for its parent's commit; a desynchronized one, or a
    /// popup, is shown on its own commit: a tree frame is published even
    /// when the root is idle, or the child's update would wait for an
    /// unrelated parent commit.
    fn commit_child(&mut self, index: usize, surface: &WlSurface) {
        if surface_parent_chain_exceeds_depth(surface) {
            tracing::warn!(
                limit = MAX_SURFACE_TREE_DEPTH,
                "floor: rejecting surface commit with an over-deep parent chain"
            );
            // wl_surface has no dedicated tree-depth error. InvalidSize is
            // the closest standard resource-state error and, more
            // importantly, terminates the untrusted client before Smithay's
            // recursive effective-sync helper is entered.
            surface.post_error(
                wl_surface::Error::InvalidSize,
                "surface tree exceeds the compositor depth limit",
            );
            return;
        }
        if is_sync_subsurface(surface) {
            return;
        }
        self.set_popup_mapped(surface, true);
        self.collect_child(index, surface);
        // Its synchronized subsurfaces apply with it (a popup's, as a
        // window root's do).
        for child in subtree_below(surface) {
            self.collect_child(index, &child);
        }
        self.pending_surface_frames.insert(self.windows[index].id);
    }

    /// A commit to window `index`'s root surface: the synchronized children
    /// it applies, the first configure and a configure it acknowledges, and
    /// its own content.
    fn commit_window_root(&mut self, index: usize, root: &WlSurface) {
        // Its synchronized children apply with it: the root's own subtree
        // (bounded), not every surface of every client.
        let children = subtree_below(root);
        if !children.is_empty() {
            self.pending_surface_frames.insert(self.windows[index].id);
        }
        for child in children {
            self.collect_child(index, &child);
        }
        if let Some(toplevel) = self.windows[index].toplevel()
            && !toplevel.is_initial_configure_sent()
        {
            // The client chooses its first size; Live sizes it once open.
            toplevel.send_configure();
        }
        // A commit after acking the configure sent answers it: what waited
        // goes now.
        let w = &mut self.windows[index];
        if let (Some((sent, _)), Some(acked)) = (w.configured, w.acked)
            && acked.is_no_older_than(&sent)
        {
            w.configured = None;
            if w.waiting {
                self.send_configure(index);
            }
        }
        let (assignment, damage) = take_commit(root);
        // A callback-only commit has no new content: a keep-only frame
        // carries its callbacks, while a first buffer commit continues
        // through the picture or GPU buffer path.
        let callback_only = assignment.is_none()
            && with_states(root, |states| {
                let mut attributes = states.cached_state.get::<SurfaceAttributes>();
                !attributes.current().frame_callbacks.is_empty()
            });
        if callback_only {
            self.pending_surface_frames.insert(self.windows[index].id);
        }
        // Kept with a GPU buffer Live was sent; any other is signalled
        // at once (the buffer is read or let go now).
        let release = with_states(root, release_of);
        self.apply(index, root, assignment, damage, release);
        if self.windows[index].mapped && matches!(self.windows[index].shell, Shell::DndIcon(_)) {
            self.tell_dnd_icon(index, (1, 1));
        }
    }
}

impl ServerState {
    /// Carry out what window `index`'s surface `root` committed: its
    /// buffer (`assignment`, with `damage` and the commit's `release`
    /// point).
    pub(super) fn apply(
        &mut self,
        index: usize,
        root: &WlSurface,
        assignment: Option<BufferAssignment>,
        damage: Area,
        release: Option<DrmSyncPoint>,
    ) {
        if matches!(self.windows[index].shell, Shell::DndIcon(_)) {
            self.windows[index].dnd_offset = dnd_buffer_offset(root);
            if let Some(position) =
                dnd_icon_position(self.pointer_position, self.windows[index].dnd_offset)
            {
                self.windows[index].position = position;
            } else {
                tracing::warn!(
                    window = ?self.windows[index].id,
                    pointer = ?self.pointer_position,
                    offset = ?self.windows[index].dnd_offset,
                    "floor: rejected overflowing drag-icon position"
                );
            }
        }
        match assignment {
            Some(BufferAssignment::NewBuffer(buffer))
                if self.admitted_dmabuf(&buffer).is_some() =>
            {
                let window = self.windows[index].id;
                let tree_frame = self.surface_tree_signature(index).len() > 1;
                if !tree_frame {
                    self.pending_surface_frames.remove(&window);
                }
                let client = self.windows[index].client;
                let Some((number, commit)) = self.next_commit(&buffer, client) else {
                    signal(release);
                    buffer.release();
                    return;
                };
                let bytes = self.windows[index]
                    .content
                    .picture
                    .take()
                    .map_or(0, |picture| picture.pixels.len());
                if bytes != 0 {
                    self.release_picture(client, bytes);
                }
                let view = self
                    .admitted_dmabuf(&buffer)
                    .map(|d| d.size())
                    .and_then(|size| view_at(root, (size.w, size.h), false));
                let Some(view) = view else {
                    self.drop_unsent_gpu(Some(UnsentGpu { buffer, release }), None);
                    return;
                };
                if !self.windows[index].mapped {
                    self.activate_layer(index);
                    self.windows[index].mapped = true;
                    self.tell_opened(index, view.logical);
                }
                self.windows[index].offset = view.offset;
                self.windows[index].content.offset = view.offset;
                self.windows[index].content.view = Some(view);
                let replaced = self.windows[index]
                    .content
                    .set_gpu(buffer.clone(), commit, release);
                self.drop_unsent_gpu(replaced, Some(&buffer));
                if tree_frame {
                    return;
                }
                if !self.can_hold(number, 1) {
                    self.pending_surface_frames.insert(window);
                    return;
                }
                let generation = self.next_content_generation();
                self.windows[index].content.generation = generation;
                if self.show_gpu(root, window, &buffer, number, commit, generation) {
                    let release = self.windows[index].content.gpu_release.take();
                    self.hold(number, commit, window, release);
                    self.windows[index].content.gpu_sent();
                } else {
                    let unsent = self.windows[index].content.clear_gpu();
                    self.drop_unsent_gpu(unsent, None);
                }
            }
            Some(BufferAssignment::NewBuffer(buffer)) if get_dmabuf(&buffer).is_ok() => {
                tracing::warn!(
                    window = ?self.windows[index].id,
                    "floor: rejected unsupported root DMA-BUF commit"
                );
                signal(release);
                buffer.release();
            }
            Some(BufferAssignment::NewBuffer(buffer)) => {
                signal(release);
                let unsent = self.windows[index].content.clear_gpu();
                self.drop_unsent_gpu(unsent, None);
                let w = &mut self.windows[index];
                if w.content.lent.is_some() {
                    // Live has the picture: this buffer waits, the one it
                    // replaces is let go, and what both changed is read.
                    let damage = match w.content.held.take() {
                        Some((older, before)) => {
                            older.release();
                            before.union(damage)
                        }
                        None => damage,
                    };
                    w.content.held = Some((buffer, damage));
                    return;
                }
                self.show(index, &buffer, damage);
                buffer.release();
            }
            Some(BufferAssignment::Removed) => {
                signal(release);
                let window = self.windows[index].id;
                let client = self.windows[index].client;
                let is_layer = self.windows[index].layer.is_some();
                let (told, dropped) = self.windows[index].unmap();
                self.settle_dropped(client, dropped);
                if is_layer {
                    if let Some(layer) = self.windows[index].layer.as_mut() {
                        layer.active = false;
                    }
                    if self.desired_keyboard_focus == Some(window) {
                        self.desired_keyboard_focus = None;
                    }
                    self.arrange_layers();
                }
                if told {
                    self.forget_surface_frame_state(window);
                    self.out.send(FromFloor::Closed(window));
                }
                if told && !is_layer && self.desired_keyboard_focus == Some(window) {
                    self.desired_keyboard_focus = None;
                    self.update_keyboard_focus();
                }
            }
            None => {
                signal(release);
                let offset = geometry_offset(root);
                let previous = self.windows[index].content.view;
                let refreshed =
                    previous.and_then(|view| view_at(root, view.buffer_size, view.opaque));
                let changed = refreshed.map(View::layout) != previous.map(View::layout);
                self.windows[index].offset = offset;
                self.windows[index].content.offset = offset;
                self.windows[index].content.view = refreshed;
                if changed {
                    self.pending_surface_frames.insert(self.windows[index].id);
                }
            }
        }
    }
}

/// The surfaces below `parent` in its subsurface tree (bounded), whose
/// synchronized state applies with `parent`'s commit.
fn subtree_below(parent: &WlSurface) -> Vec<WlSurface> {
    let mut children = Vec::new();
    if !walk_surface_tree_bounded(parent, |surface| {
        if surface != parent {
            children.push(surface.clone());
        }
    }) {
        tracing::warn!(
            limit = MAX_SURFACE_TREE_NODES,
            "floor: synchronized subsurface walk truncated"
        );
    }
    children
}
