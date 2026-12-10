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
        if let Some(mut picture) = self.windows[index].content.picture.take() {
            picture.changed = picture.whole();
            self.next_lend += 1;
            picture.lend = self.next_lend;
            self.windows[index].content.lent = Some(picture.lend);
            let client = self.windows[index].client;
            let generation = self.windows[index].content.generation;
            let part = self.windows[index]
                .surface
                .as_ref()
                .and_then(|surface| self.surface_parts.get(&surface.id()).copied());
            if let Some(part) = part {
                self.remember_lent_picture(
                    picture.lend,
                    client,
                    window,
                    part,
                    picture.pixels.len(),
                );
                let generation = if generation == 0 {
                    self.next_content_generation()
                } else {
                    generation
                };
                let layout = layout_of(&self.windows[index].content);
                self.send_root_frame(
                    window,
                    part,
                    generation,
                    layout,
                    SurfaceContent::Picture(picture),
                );
            }
        }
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
        let window = self.windows[index].id;
        let part = self.surface_part_id(&surface);
        let w = &mut self.windows[index];
        let (width, height) = (view.crop.width, view.crop.height);
        let whole = std::mem::take(&mut w.content.whole);
        let (kept, discarded) = match w.content.picture.take() {
            Some(picture) if picture.width == width && picture.height == height && !whole => {
                (Some(picture), 0)
            }
            Some(picture) => (None, picture.pixels.len()),
            None => (None, 0),
        };
        if discarded != 0 {
            self.release_picture(client, discarded);
        }
        let (mut picture, area) = match kept {
            Some(p) => (p, view.crop.damage(damage)),
            None => {
                let Some(p) = self.allocate_picture(client, width, height) else {
                    tracing::warn!(
                        ?client,
                        width,
                        height,
                        "floor: shared-memory picture budget exhausted"
                    );
                    buffer.post_error(2u32, "shared-memory picture budget exhausted");
                    return;
                };
                let all = p.whole();
                (p, all)
            }
        };
        match shm::read_into(buffer, view.crop, area, &mut picture, &mut self.scratch) {
            Ok(()) => {}
            Err(ReadError::Foreign) => {
                self.release_picture(client, picture.pixels.len());
                return;
            }
            Err(ReadError::Io(e)) => {
                self.release_picture(client, picture.pixels.len());
                tracing::info!("floor server: unreadable buffer ({e}): client disconnected");
                buffer.post_error(2u32, format!("the buffer cannot be read: {e}"));
                return;
            }
        }
        picture.opaque = view.opaque;
        picture.logical = view.logical;
        picture.changed = picture.changed.union(area);
        let w = &mut self.windows[index];
        w.offset = view.offset;
        w.content.offset = view.offset;
        w.content.view = Some(view);
        let id = w.id;
        let was_mapped = w.mapped;
        if !was_mapped {
            self.activate_layer(index);
            self.windows[index].mapped = true;
            self.tell_opened(index, view.logical);
        }
        self.next_lend += 1;
        picture.lend = self.next_lend;
        self.windows[index].content.lent = Some(picture.lend);
        self.windows[index].content.dirty = true;
        // A window with children or popups shows its root in a tree frame:
        // a root-only frame would tell Live the window is one surface, and
        // the next tree's kept children would name parts Live dropped.
        if self.surface_tree_signature(index).len() > 1 {
            self.pending_surface_frames.insert(id);
        }
        if self.pending_surface_frames.contains(&id) {
            self.windows[index].content.picture = Some(picture);
            self.windows[index].content.lent = None;
        } else {
            self.remember_lent_picture(picture.lend, client, window, part, picture.pixels.len());
            let generation = self.next_content_generation();
            self.windows[index].content.generation = generation;
            let presentation = self.take_presentation_callbacks(&[(surface.clone(), (0, 0))]);
            self.queue_presentation_callbacks(id, generation, presentation);
            let layout = layout_of(&self.windows[index].content);
            self.send_root_frame(
                id,
                part,
                generation,
                layout,
                SurfaceContent::Picture(picture),
            );
        }
    }

    /// Apply one child commit to its persistent part ledger. This is called
    /// from the surface's own commit callback; traversing the whole tree here
    /// would re-enter Smithay's surface-tree lock.
    pub(super) fn collect_child(&mut self, index: usize, surface: &WlSurface) {
        let part = self.ensure_child_part(index, surface);
        let (assignment, damage) = take_commit(surface);
        let release = with_states(surface, release_of);
        match assignment {
            Some(BufferAssignment::NewBuffer(buffer))
                if self.admitted_dmabuf(&buffer).is_some() =>
            {
                self.set_popup_mapped(surface, true);
                let client = self.windows[index].client;
                let Some((_id, commit)) = self.next_commit(&buffer, client) else {
                    signal(release);
                    buffer.release();
                    return;
                };
                let view = self
                    .admitted_dmabuf(&buffer)
                    .and_then(|dmabuf| view_at(surface, (dmabuf.size().w, dmabuf.size().h), false));
                let offset = view.map_or((0, 0), |view| view.offset);
                let bytes = self.windows[index]
                    .child_content
                    .get_mut(&part)
                    .and_then(|content| content.picture.take())
                    .map_or(0, |picture| picture.pixels.len());
                if bytes != 0 {
                    self.release_picture(client, bytes);
                }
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
                let client = self.windows[index].client;
                let dropped = self.windows[index]
                    .child_content
                    .get_mut(&part)
                    .map(PartState::unmap)
                    .unwrap_or_default();
                self.settle_dropped(client, dropped);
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
        let (kept, discarded) = {
            let Some(content) = self.windows[index].child_content.get_mut(&part) else {
                tracing::error!(?part, "floor: child SHM ledger disappeared before read");
                return;
            };
            let whole = std::mem::take(&mut content.whole);
            match content.picture.take() {
                Some(picture)
                    if picture.width == view.crop.width
                        && picture.height == view.crop.height
                        && !whole =>
                {
                    (Some(picture), 0)
                }
                Some(picture) => (None, picture.pixels.len()),
                None => (None, 0),
            }
        };
        if discarded != 0 {
            self.release_picture(client, discarded);
        }
        let (mut picture, area) = match kept {
            Some(picture) => (picture, view.crop.damage(damage)),
            None => {
                let Some(picture) =
                    self.allocate_picture(client, view.crop.width, view.crop.height)
                else {
                    tracing::warn!(
                        ?client,
                        width = view.crop.width,
                        height = view.crop.height,
                        "floor: shared-memory picture budget exhausted"
                    );
                    buffer.post_error(2u32, "shared-memory picture budget exhausted");
                    return;
                };
                let all = picture.whole();
                (picture, all)
            }
        };
        match shm::read_into(buffer, view.crop, area, &mut picture, &mut self.scratch) {
            Ok(()) => {}
            Err(ReadError::Foreign) => {
                self.release_picture(client, picture.pixels.len());
                return;
            }
            Err(ReadError::Io(e)) => {
                self.release_picture(client, picture.pixels.len());
                tracing::info!("floor server: unreadable child buffer ({e}); client disconnected");
                buffer.post_error(2u32, format!("the buffer cannot be read: {e}"));
                return;
            }
        }
        picture.opaque = view.opaque;
        picture.logical = view.logical;
        picture.changed = picture.changed.union(area);
        let Some(content) = self.windows[index].child_content.get_mut(&part) else {
            tracing::error!(?part, "floor: child SHM ledger disappeared after read");
            self.release_picture(client, picture.pixels.len());
            return;
        };
        content.picture = Some(picture);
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
                    signal(release);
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

impl ShmBudget {
    pub(super) fn reserve(&mut self, client: ClientKey, bytes: usize) -> bool {
        let client_total = self.by_client.get(&client).copied().unwrap_or(0);
        let fits = bytes <= MAX_SHM_BYTES.saturating_sub(self.total)
            && bytes <= MAX_SHM_BYTES_PER_CLIENT.saturating_sub(client_total);
        if !fits {
            return false;
        }
        self.total += bytes;
        self.by_client.insert(client, client_total + bytes);
        true
    }

    pub(super) fn release(&mut self, client: ClientKey, bytes: usize) {
        self.total = self.total.saturating_sub(bytes);
        let Some(client_total) = self.by_client.get_mut(&client) else {
            return;
        };
        *client_total = client_total.saturating_sub(bytes);
        if *client_total == 0 {
            self.by_client.remove(&client);
        }
    }
}

#[cfg(test)]
mod shm_budget_tests {
    use super::{ClientKey, MAX_SHM_BYTES_PER_CLIENT, ShmBudget};

    #[test]
    fn storage_is_bounded_fairly_and_reusable() {
        let first = ClientKey(1);
        let second = ClientKey(2);
        let mut budget = ShmBudget::default();

        assert!(budget.reserve(first, MAX_SHM_BYTES_PER_CLIENT));
        assert!(!budget.reserve(first, 1), "one client cannot monopolize it");
        assert!(budget.reserve(second, MAX_SHM_BYTES_PER_CLIENT));
        assert!(!budget.reserve(ClientKey(3), 1), "global cap is enforced");

        budget.release(first, MAX_SHM_BYTES_PER_CLIENT);
        assert!(budget.reserve(ClientKey(3), 1));
        assert_eq!(budget.total, MAX_SHM_BYTES_PER_CLIENT + 1);
    }
}
