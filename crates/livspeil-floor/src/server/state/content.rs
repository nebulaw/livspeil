// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Window and child content: showing, resending and views.

use super::*;

impl ServerState {
    /// Live lost `window`'s picture (its textures were made again): send
    /// it whole, if the server has it.
    pub(super) fn resend(&mut self, window: WindowId) {
        let Some(index) = self.windows.iter().position(|w| w.id == window) else {
            return;
        };
        if !self.windows[index].mapped {
            return;
        }
        if !self.windows[index].child_content.is_empty() || !self.windows[index].popups.is_empty() {
            // A tree frame kept a part Live does not hold: send every part
            // whose content the Floor can still lend again. A GPU commit
            // Live already gave back is the client's, so that part heals
            // with the client's next commit instead.
            let resendable = |content: &PartState| {
                (content.lent.is_none() && content.picture.is_some())
                    || content.gpu.as_ref().is_some_and(|(buffer, _)| {
                        buffer.is_alive()
                            && self
                                .gpu_ids
                                .get(&buffer.id())
                                .and_then(|id| self.gpu.get(id))
                                .is_some_and(|ledger| !ledger.released)
                    })
            };
            let root = resendable(&self.windows[index].content);
            let children: Vec<SurfacePartId> = self.windows[index]
                .child_content
                .iter()
                .filter(|(_, content)| resendable(content))
                .map(|(part, _)| *part)
                .collect();
            let w = &mut self.windows[index];
            if root {
                w.content.tree_presented = false;
            }
            for part in children {
                if let Some(content) = w.child_content.get_mut(&part) {
                    content.presented = false;
                }
            }
            self.pending_surface_frames.insert(window);
            return;
        }
        if let Some((buffer, commit)) = self.windows[index].content.gpu.clone() {
            // A buffer Live gave back is the client's again (it may be
            // drawing into it): the window waits for its next commit.
            let id = self.gpu_ids.get(&buffer.id()).copied();
            let held = id.is_some_and(|id| self.gpu.get(&id).is_some_and(|g| !g.released));
            let generation = self.windows[index].content.generation;
            let surface = self.windows[index].surface.clone();
            if buffer.is_alive()
                && held
                && let Some(id) = id
                && let Some(surface) = surface
            {
                self.gpu_sent.remove(&id);
                self.show_gpu(&surface, window, &buffer, id, commit, generation);
            }
            return;
        }
        if self.windows[index].content.lent.is_some() {
            return;
        }
        let Some(surface) = self.windows[index].surface.clone() else {
            return;
        };
        if let Some(mut stored) = self.windows[index].content.picture.take() {
            stored.picture.changed = stored.picture.whole();
            let generation = match self.windows[index].content.generation {
                0 => self.next_content_generation(),
                generation => generation,
            };
            self.lend_root(index, &surface, generation, stored);
        }
    }

    /// Lend Live `stored`, the content of window `index` shown as one
    /// surface, its root `surface`.
    fn lend_root(
        &mut self,
        index: usize,
        surface: &WlSurface,
        generation: u64,
        stored: StoredPicture,
    ) {
        let window = self.windows[index].id;
        let picture = self.lendings.lend(window, surface.id(), stored);
        let content = &mut self.windows[index].content;
        content.lent = Some(picture.lend);
        let layout = layout_of(content);
        let part = self.surface_part_id(surface);
        self.send_root_frame(
            window,
            part,
            generation,
            layout,
            SurfaceContent::Picture(picture),
        );
    }
}

impl ServerState {
    /// Read what changed of `buffer` (`damage`, buffer pixels) into window
    /// `index`'s picture and lend it to Live (telling Live the window is
    /// open the first time). A buffer that cannot be read disconnects its
    /// client.
    pub(super) fn show(&mut self, index: usize, buffer: &WlBuffer, damage: Area) {
        let Some(surface) = self.windows[index].surface.clone() else {
            return;
        };
        let Some(view) = view_of(&surface, buffer) else {
            return;
        };
        let client = self.windows[index].client;
        let kept = self.windows[index].content.take_kept(view);
        let Some(stored) = self.read_picture(client, kept, view, buffer, damage) else {
            return;
        };
        let w = &mut self.windows[index];
        w.offset = view.offset;
        w.content.offset = view.offset;
        w.content.view = Some(view);
        let id = w.id;
        if !w.mapped {
            self.map_window(index, view.logical);
        }
        self.windows[index].content.dirty = true;
        if self.root_waits_for_tree(index) || self.pending_surface_frames.contains(&id) {
            self.windows[index].content.picture = Some(stored);
        } else {
            let generation = self.next_content_generation();
            self.windows[index].content.generation = generation;
            let presentation = self.take_presentation_callbacks(&[(surface.clone(), (0, 0))]);
            self.queue_presentation_callbacks(id, generation, presentation);
            self.lend_root(index, &surface, generation, stored);
        }
    }

    /// Whether window `index`'s new root content, of either kind, goes in a
    /// tree frame, which is then due. A window with children or menus shows
    /// its root in one: a root-only frame would tell Live the window is one
    /// surface, and the next tree's kept children would name parts Live
    /// dropped.
    pub(super) fn root_waits_for_tree(&mut self, index: usize) -> bool {
        let tree = self.surface_tree_signature(index).len() > 1;
        if tree {
            self.pending_surface_frames.insert(self.windows[index].id);
        }
        tree
    }

    /// Apply one child commit to its persistent part ledger; a tree frame is
    /// due for it. This is called from the surface's own commit callback;
    /// traversing the whole tree here would re-enter Smithay's surface-tree
    /// lock.
    pub(super) fn collect_child(&mut self, index: usize, surface: &WlSurface) {
        self.pending_surface_frames.insert(self.windows[index].id);
        let part = self.ensure_child_part(index, surface);
        let (assignment, damage) = take_commit(surface);
        let release = self.take_release(surface);
        if let Some(assignment) = &assignment {
            self.supersede_waiting(index, PartOf::Child(part), assignment);
        }
        match assignment {
            Some(BufferAssignment::NewBuffer(buffer))
                if self.admitted_dmabuf(&buffer).is_some() =>
            {
                self.set_popup_mapped(surface, true);
                self.keep_child_gpu(index, part, surface, buffer, release);
            }
            Some(BufferAssignment::NewBuffer(buffer)) if get_dmabuf(&buffer).is_ok() => {
                tracing::warn!(?part, "floor: rejected unsupported child DMA-BUF commit");
                signal(release);
                buffer.release();
            }
            Some(BufferAssignment::NewBuffer(buffer)) => {
                self.set_popup_mapped(surface, true);
                let unsent = self.windows[index]
                    .child_content
                    .get_mut(&part)
                    .and_then(PartState::clear_gpu);
                self.drop_unsent_gpu(unsent, None);
                let waiting = self.windows[index]
                    .child_content
                    .get(&part)
                    .is_some_and(|content| content.lent.is_some());
                if waiting {
                    let Some(content) = self.windows[index].child_content.get_mut(&part) else {
                        tracing::error!(?part, "floor: child SHM ledger disappeared while lent");
                        signal(release);
                        buffer.release();
                        return;
                    };
                    if let Some((older, previous_damage)) = content.held.take() {
                        older.release();
                        content.held = Some((buffer, previous_damage.union(damage)));
                    } else {
                        content.held = Some((buffer, damage));
                    }
                } else {
                    self.show_child(index, part, surface, &buffer, damage);
                    buffer.release();
                }
                signal(release);
            }
            Some(BufferAssignment::Removed) => {
                self.set_popup_mapped(surface, false);
                signal(release);
                let unsent = self.windows[index]
                    .child_content
                    .get_mut(&part)
                    .map(PartState::unmap);
                self.give_back_unsent(unsent.into_iter().flatten());
            }
            None => {
                signal(release);
                if let Some(content) = self.windows[index].child_content.get_mut(&part) {
                    let previous = content.view;
                    let refreshed =
                        previous.and_then(|view| view_at(surface, view.buffer_size, view.opaque));
                    content.view = refreshed;
                    content.offset = geometry_offset(surface);
                }
            }
        }
    }

    /// Keep GPU `buffer`, committed on child `surface` (`part` of window
    /// `index`) with the commit's `release` point, for the next tree frame.
    pub(super) fn keep_child_gpu(
        &mut self,
        index: usize,
        part: SurfacePartId,
        surface: &WlSurface,
        buffer: WlBuffer,
        release: Option<Release>,
    ) {
        let payer = self.payer(index);
        let commit = match self.next_commit(&buffer, payer) {
            Ok((_id, commit)) => commit,
            Err(NotTaken::NoRoom(why)) => {
                let unsent = UnsentGpu { buffer, release };
                return self.wait_for_room(index, PartOf::Child(part), surface, unsent, why);
            }
            Err(NotTaken::Unsupported) => {
                signal(release);
                buffer.release();
                return;
            }
        };
        let view = self
            .admitted_dmabuf(&buffer)
            .and_then(|dmabuf| view_at(surface, (dmabuf.size().w, dmabuf.size().h), false));
        let offset = view.map_or((0, 0), |view| view.offset);
        let Some(content) = self.windows[index].child_content.get_mut(&part) else {
            tracing::error!(
                ?part,
                "floor: child DMA-BUF ledger disappeared during commit"
            );
            self.drop_unsent_gpu(Some(UnsentGpu { buffer, release }), None);
            return;
        };
        let replaced = content.set_gpu(buffer.clone(), commit, release);
        content.offset = offset;
        content.view = view;
        self.drop_unsent_gpu(replaced, Some(&buffer));
    }

    /// Read one child surface's SHM buffer into its persistent part ledger.
    /// The picture is not lent yet; the frame builder will transfer it when
    /// a complete snapshot is ready.
    pub(super) fn show_child(
        &mut self,
        index: usize,
        part: SurfacePartId,
        surface: &WlSurface,
        buffer: &WlBuffer,
        damage: Area,
    ) {
        let Some(view) = view_of(surface, buffer) else {
            return;
        };
        let client = self.windows[index].client;
        let Some(content) = self.windows[index].child_content.get_mut(&part) else {
            tracing::error!(?part, "floor: child SHM ledger disappeared before read");
            return;
        };
        let kept = content.take_kept(view);
        let Some(stored) = self.read_picture(client, kept, view, buffer, damage) else {
            return;
        };
        let Some(content) = self.windows[index].child_content.get_mut(&part) else {
            tracing::error!(?part, "floor: child SHM ledger disappeared after read");
            return;
        };
        content.picture = Some(stored);
        content.offset = view.offset;
        content.view = Some(view);
        content.dirty = true;
    }

    /// Release every buffer a subsurface or popup of this tree attached:
    /// their pictures are not shown yet.
    pub(super) fn release_children(root: &WlSurface) {
        if !walk_surface_tree_bounded(root, |surface| {
            if surface != root {
                with_states(surface, |states| {
                    let release = release_of(states);
                    if let (Some(BufferAssignment::NewBuffer(buffer)), _) = commit_of(states) {
                        buffer.release();
                    }
                    signal_point(release);
                });
            }
        }) {
            tracing::warn!(
                limit = MAX_SURFACE_TREE_NODES,
                "floor: child release walk truncated"
            );
        }
    }
}

impl View {
    pub(super) fn layout(self) -> SurfaceLayout {
        SurfaceLayout {
            crop: Area {
                x: self.crop.x,
                y: self.crop.y,
                width: self.crop.width,
                height: self.crop.height,
            },
            logical: self.logical,
            opaque: self.opaque,
        }
    }
}

pub(super) fn fallback_layout() -> SurfaceLayout {
    SurfaceLayout {
        crop: Area::EMPTY,
        logical: (1, 1),
        opaque: false,
    }
}

pub(super) fn layout_of(content: &PartState) -> SurfaceLayout {
    content.view.map_or_else(fallback_layout, View::layout)
}

/// How `buffer`, committed on `surface`, is shown: its buffer scale and
/// viewport (`wp_viewporter`: a source rectangle, a destination size) make
/// the surface's logical size; the window geometry, in logical pixels,
/// is the part shown.
pub(super) fn view_of(surface: &WlSurface, buffer: &WlBuffer) -> Option<View> {
    let layout = shm::layout(buffer)?;
    view_at(surface, (layout.width, layout.height), layout.opaque())
}

/// How a `size` buffer committed on `surface` is shown (see [`view_of`]).
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
pub(super) fn view_at(surface: &WlSurface, size: (i32, i32), opaque: bool) -> Option<View> {
    let (geometry, scale, viewport) = with_states(surface, |states| {
        let geometry = states
            .cached_state
            .get::<SurfaceCachedState>()
            .current()
            .geometry;
        let scale = states
            .cached_state
            .get::<SurfaceAttributes>()
            .current()
            .buffer_scale;
        let viewport = *states.cached_state.get::<ViewportCachedState>().current();
        (geometry, scale.clamp(1, 8), viewport)
    });
    let s = f64::from(scale);
    let (bw, bh) = (f64::from(size.0), f64::from(size.1));
    // The source, in buffer pixels.
    let (sx, sy, sw, sh) = match viewport.src {
        Some(r) => (r.loc.x * s, r.loc.y * s, r.size.w * s, r.size.h * s),
        None => (0.0, 0.0, bw, bh),
    };
    // The surface, in logical pixels.
    let (lw, lh) = match (viewport.dst, viewport.src) {
        (Some(d), _) => (f64::from(d.w), f64::from(d.h)),
        (None, Some(r)) => (r.size.w, r.size.h),
        (None, None) => (bw / s, bh / s),
    };
    let ok = |v: f64| v.is_finite() && v > 0.0;
    if !(ok(lw) && ok(lh) && ok(sw) && ok(sh)) {
        return None;
    }
    // Buffer pixels per logical pixel.
    let (rx, ry) = (sw / lw, sh / lh);
    let (gx, gy, gw, gh) = match geometry {
        Some(g) => (
            f64::from(g.loc.x),
            f64::from(g.loc.y),
            f64::from(g.size.w),
            f64::from(g.size.h),
        ),
        None => (0.0, 0.0, lw, lh),
    };
    let px = |v: f64| v.round().clamp(-1e9, 1e9) as i32;
    let crop = crop_of(
        size,
        Some((px(sx + gx * rx), px(sy + gy * ry), px(gw * rx), px(gh * ry))),
    )?;
    let logical = |v: u32, r: f64| ((f64::from(v) / r).round() as u32).max(1);
    Some(View {
        crop,
        logical: (logical(crop.width, rx), logical(crop.height, ry)),
        offset: (px(gx), px(gy)),
        opaque,
        buffer_size: size,
    })
}

pub(super) fn set(
    states: &mut smithay::wayland::shell::xdg::ToplevelStateSet,
    s: ToplevelState,
    on: bool,
) {
    if on {
        states.set(s);
    } else {
        states.unset(s);
    }
}

pub(super) fn clamp_size(v: u32) -> i32 {
    i32::try_from(v.clamp(1, 32_768)).unwrap_or(1)
}
