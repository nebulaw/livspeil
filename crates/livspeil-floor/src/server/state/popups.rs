// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Popup placement, constraint and tracking.

use super::*;

impl ServerState {
    /// Find a popup parent's origin on the output in logical coordinates.
    pub(super) fn popup_parent_origin(
        &self,
        index: usize,
        parent: &WlSurface,
    ) -> Option<(i32, i32)> {
        let window = self.windows.get(index)?;
        let root = window.surface.as_ref()?;
        if root == parent {
            return Some(window.position);
        }
        let popup = window
            .popups
            .iter()
            .find(|popup| popup.surface.wl_surface() == parent)?;
        Some((
            window.position.0.saturating_add(popup.offset.0),
            window.position.1.saturating_add(popup.offset.1),
        ))
    }

    /// The output rectangle in a popup parent's logical coordinate space.
    pub(super) fn popup_constraint_target(
        &self,
        index: usize,
        parent: &WlSurface,
    ) -> Option<Rectangle<i32, Logical>> {
        let origin = self.popup_parent_origin(index, parent)?;
        Some(Rectangle::new(
            (origin.0.saturating_neg(), origin.1.saturating_neg()).into(),
            self.output_size.into(),
        ))
    }

    pub(super) fn popup_geometry(
        &self,
        index: usize,
        parent: &WlSurface,
        positioner: PositionerState,
    ) -> Option<Rectangle<i32, Logical>> {
        let target = self.popup_constraint_target(index, parent)?;
        constrained_popup_geometry(positioner, target)
    }

    /// Read the positioner captured by Smithay for a popup created through
    /// `zwlr_layer_surface_v1.get_popup`. That request reaches the layer
    /// handler directly, so it does not pass through the xdg-shell handler's
    /// `new_popup(surface, positioner)` callback.
    pub(super) fn popup_positioner(surface: &PopupSurface) -> Option<PositionerState> {
        with_states(surface.wl_surface(), |states| {
            let data = states.data_map.get::<XdgPopupSurfaceData>()?;
            let attributes = data.lock().ok()?;
            attributes
                .server_pending
                .as_ref()
                .or(attributes.last_acked.as_ref())
                .or(Some(&attributes.current))
                .map(|state| state.positioner)
        })
    }

    /// Admit and configure one xdg popup, whether its parent is an XDG
    /// toplevel or a layer-shell surface. Keeping this path shared prevents
    /// layer popups from bypassing the bounded parent, geometry, ownership,
    /// and popup-manager checks used by ordinary desktop menus.
    pub(super) fn track_popup(
        &mut self,
        index: usize,
        surface: PopupSurface,
        positioner: PositionerState,
    ) -> bool {
        let Some(root) = self.windows[index].surface.clone() else {
            surface.send_popup_done();
            return false;
        };
        let Some(parent) = surface.get_parent_surface() else {
            tracing::warn!("floor server: popup without a parent was dismissed");
            surface.send_popup_done();
            return false;
        };
        let parent_is_known = parent == root
            || self.windows[index]
                .popups
                .iter()
                .any(|popup| popup.surface.wl_surface() == &parent);
        if !parent_is_known {
            tracing::warn!("floor: popup parent is not a tracked surface");
            surface.send_popup_done();
            return false;
        }
        if self.windows[index].popups.len() >= MAX_SURFACE_TREE_NODES {
            tracing::warn!(
                window = ?self.windows[index].id,
                limit = MAX_SURFACE_TREE_NODES,
                "floor: popup admission limit reached"
            );
            surface.send_popup_done();
            return false;
        }
        let Some(geometry) = self.popup_geometry(index, &parent, positioner) else {
            tracing::warn!("floor server: rejected overflowing popup positioner");
            surface.send_popup_done();
            return false;
        };
        if let Err(error) = self
            .popup_manager
            .track_popup(PopupKind::Xdg(surface.clone()))
        {
            tracing::warn!(error = %error, "floor server: popup manager rejected popup");
            surface.send_popup_done();
            return false;
        }
        surface.with_pending_state(|state| {
            state.geometry = geometry;
            state.positioner = positioner;
        });
        self.windows[index].popups.push(Popup {
            surface: surface.clone(),
            positioner,
            relative: (geometry.loc.x, geometry.loc.y),
            offset: (0, 0),
            size: (geometry.size.w, geometry.size.h),
            committed: false,
            mapped: false,
        });
        self.recompute_popup_offsets(index);
        if let Err(error) = surface.send_configure() {
            tracing::warn!(error = %error, "floor server: popup configure failed");
            self.windows[index]
                .popups
                .retain(|popup| popup.surface != surface);
            surface.send_popup_done();
            return false;
        }
        self.pending_surface_frames.insert(self.windows[index].id);
        tracing::debug!(
            window = ?self.windows[index].id,
            layer = self.windows[index].layer.is_some(),
            geometry = ?(geometry.loc.x, geometry.loc.y, geometry.size.w, geometry.size.h),
            "floor server: popup tracked"
        );
        true
    }

    /// The menu on `surface` is gone, with its role or with the surface
    /// itself: it and the menus opened from it leave their window's tree and
    /// the output, and the window is drawn without them. What each menu's own
    /// surface showed is dropped; a subsurface of it keeps its part until it
    /// is destroyed itself, undrawn while its menu is in no tree. The entry
    /// goes at once: the surface may become another menu, which must not be
    /// taken for this one.
    pub(super) fn remove_popup(&mut self, surface: &WlSurface) {
        let Some((index, closed)) = self.windows.iter().enumerate().find_map(|(index, window)| {
            let closed = window
                .popups
                .iter()
                .position(|popup| popup.surface.wl_surface() == surface)?;
            Some((index, closed))
        }) else {
            return;
        };
        let window = &mut self.windows[index];
        let (id, client) = (window.id, window.client);
        let parents = popup_parents(window.surface.as_ref(), &window.popups);
        let mut gone = Vec::new();
        for (at, popup) in std::mem::take(&mut window.popups).into_iter().enumerate() {
            if popup_descends_from(&parents, at, closed) == Some(true) {
                gone.push(popup);
            } else {
                window.popups.push(popup);
            }
        }
        let mut dropped = Dropped::default();
        for popup in &gone {
            let surface = popup.surface.wl_surface();
            self.output.leave(surface);
            if let Some(part) = self.surface_parts.get(&surface.id())
                && let Some(mut content) = window.child_content.remove(part)
            {
                dropped.add(content.unmap());
            }
        }
        self.settle_dropped(client, dropped);
        self.pending_surface_frames.insert(id);
        tracing::debug!(window = ?id, removed = gone.len(), "floor server: popup closed");
    }

    /// Recompute popup placement after the parent window or output moved.
    /// Geometry is updated in creation order so nested popups constrain
    /// against the already-updated origin of their parent.
    pub(super) fn reconstrain_popups(&mut self, index: usize) {
        let Some(window) = self.windows.get(index) else {
            return;
        };
        let updates: Vec<(usize, WlSurface, PositionerState)> = window
            .popups
            .iter()
            .enumerate()
            .filter_map(|(popup_index, popup)| {
                Some((
                    popup_index,
                    popup.surface.get_parent_surface()?,
                    popup.positioner,
                ))
            })
            .collect();
        for (popup_index, parent, positioner) in updates {
            let Some(geometry) = self.popup_geometry(index, &parent, positioner) else {
                tracing::warn!(
                    window = ?self.windows[index].id,
                    popup = ?self.windows[index].popups[popup_index].surface.wl_surface().id(),
                    "floor: popup could not be reconstrained"
                );
                continue;
            };
            let (changed, surface) = {
                let popup = &mut self.windows[index].popups[popup_index];
                let changed = popup.relative != (geometry.loc.x, geometry.loc.y)
                    || popup.size != (geometry.size.w, geometry.size.h);
                popup.relative = (geometry.loc.x, geometry.loc.y);
                popup.size = (geometry.size.w, geometry.size.h);
                popup.surface.with_pending_state(|state| {
                    state.geometry = geometry;
                    state.positioner = positioner;
                });
                (changed, popup.surface.clone())
            };
            if changed {
                self.pending_surface_frames.insert(self.windows[index].id);
            }
            if changed
                && positioner.reactive
                && let Err(error) = surface.send_configure()
            {
                tracing::debug!(error = %error, "floor: reactive popup configure failed");
            }
            // A nested popup constrains against this popup's new origin.
            self.recompute_popup_offsets(index);
        }
    }

    /// Recompute every popup's absolute origin from its positioner's
    /// parent-relative origin. Popup reposition requests can move an
    /// ancestor after descendants have already been configured; retaining
    /// absolute offsets would leave those descendants rendered and hit-tested
    /// at their old location.
    pub(super) fn recompute_popup_offsets(&mut self, index: usize) {
        let Some(root) = self.windows[index].surface.clone() else {
            return;
        };
        let (parents, relative): (Vec<_>, Vec<_>) = {
            let popups = &self.windows[index].popups;
            popup_parents(Some(&root), popups)
                .into_iter()
                .zip(popups.iter().map(|popup| popup.relative))
                .unzip()
        };
        let Some(offsets) = resolve_popup_offsets(&parents, &relative) else {
            tracing::warn!(
                window = ?self.windows[index].id,
                popup_count = parents.len(),
                "floor: popup position graph could not be resolved"
            );
            return;
        };
        for (popup, offset) in self.windows[index].popups.iter_mut().zip(offsets) {
            popup.offset = offset;
        }
    }
}

/// Where a popup's surface starts in its window's visible coordinates (the
/// window geometry's). xdg-shell places the popup's own window geometry at
/// [`Popup::offset`]; its surface starts that geometry's offset earlier,
/// the same offset the popup part's content adds back when it is drawn.
pub(super) fn popup_surface_origin(
    window: &Window,
    parts: &HashMap<ObjectId, SurfacePartId>,
    popup: &Popup,
) -> Option<(i32, i32)> {
    let own = parts
        .get(&popup.surface.wl_surface().id())
        .and_then(|part| window.child_content.get(part))
        .map_or((0, 0), |content| content.offset);
    checked_point_sub(popup.offset, own)
}

/// Where a window's root surface starts on the output: its visible
/// rectangle's place less the root's own geometry offset.
pub(super) fn root_surface_origin(window: &Window) -> Option<(i32, i32)> {
    checked_point_sub(window.position, window.content.offset)
}

/// Resolve popup origins from parent-relative positioners without trusting a
/// client-controlled popup graph to be acyclic or shallow. A malformed graph
/// is rejected as a whole so a child can never be rendered at an origin that
/// depends on an unresolved or stale parent.
pub(super) fn resolve_popup_offsets(
    parents: &[PopupParent],
    relative: &[(i32, i32)],
) -> Option<Vec<(i32, i32)>> {
    if parents.len() != relative.len() {
        return None;
    }
    let mut offsets = vec![(0, 0); parents.len()];
    let mut resolved = vec![false; parents.len()];
    for (index, parent) in parents.iter().enumerate() {
        if matches!(parent, PopupParent::Root) {
            offsets[index] = relative[index];
            resolved[index] = true;
        }
    }
    for _ in 0..parents.len() {
        let mut progress = false;
        for (index, parent) in parents.iter().enumerate() {
            if resolved[index] {
                continue;
            }
            let PopupParent::Popup(parent_index) = parent else {
                continue;
            };
            if !resolved.get(*parent_index).copied().unwrap_or(false) {
                continue;
            }
            offsets[index] = (
                offsets[*parent_index].0.saturating_add(relative[index].0),
                offsets[*parent_index].1.saturating_add(relative[index].1),
            );
            resolved[index] = true;
            progress = true;
        }
        if !progress {
            break;
        }
    }
    resolved.into_iter().all(|done| done).then_some(offsets)
}

/// Return whether `popup` is below `ancestor` in a bounded popup-parent
/// graph. `None` means the graph is malformed (a missing parent or cycle),
/// so callers can fail closed instead of deleting unrelated popups.
pub(super) fn popup_descends_from(
    parents: &[PopupParent],
    popup: usize,
    ancestor: usize,
) -> Option<bool> {
    if popup >= parents.len() || ancestor >= parents.len() {
        return None;
    }
    let mut visited = vec![false; parents.len()];
    let mut current = popup;
    loop {
        if current == ancestor {
            return Some(true);
        }
        if visited[current] {
            return None;
        }
        visited[current] = true;
        let PopupParent::Popup(parent) = parents[current] else {
            return Some(false);
        };
        current = parent;
        if current >= parents.len() {
            return None;
        }
    }
}

/// Derive popup-parent indexes from the current surface objects. Parent
/// indexes are intentionally resolved from the live Smithay relationships at
/// each boundary: popup reparenting is not a valid xdg-shell operation, and
/// stale/malformed state is rejected by the bounded resolver.
pub(super) fn popup_parents(root: Option<&WlSurface>, popups: &[Popup]) -> Vec<PopupParent> {
    popups
        .iter()
        .map(|popup| {
            let parent = popup.surface.get_parent_surface();
            match parent {
                Some(parent) if root.is_some_and(|surface| surface == &parent) => PopupParent::Root,
                Some(parent) => popups
                    .iter()
                    .position(|candidate| candidate.surface.wl_surface() == &parent)
                    .map_or(PopupParent::Missing, PopupParent::Popup),
                None => PopupParent::Missing,
            }
        })
        .collect()
}

/// Calculate popup geometry without allowing client-controlled positioner
/// values to overflow signed coordinates. Smithay's geometry helper follows
/// the protocol rules but intentionally assumes its inputs are safe; this
/// server boundary must validate them before calling it.
pub(super) fn checked_popup_geometry(
    positioner: &PositionerState,
) -> Option<Rectangle<i32, Logical>> {
    let anchor_x = if matches!(
        positioner.anchor_edges,
        xdg_positioner::Anchor::Left
            | xdg_positioner::Anchor::TopLeft
            | xdg_positioner::Anchor::BottomLeft
    ) {
        positioner.anchor_rect.loc.x
    } else if matches!(
        positioner.anchor_edges,
        xdg_positioner::Anchor::Right
            | xdg_positioner::Anchor::TopRight
            | xdg_positioner::Anchor::BottomRight
    ) {
        positioner
            .anchor_rect
            .loc
            .x
            .checked_add(positioner.anchor_rect.size.w)?
    } else {
        positioner
            .anchor_rect
            .loc
            .x
            .checked_add(positioner.anchor_rect.size.w / 2)?
    };
    let anchor_y = if matches!(
        positioner.anchor_edges,
        xdg_positioner::Anchor::Top
            | xdg_positioner::Anchor::TopLeft
            | xdg_positioner::Anchor::TopRight
    ) {
        positioner.anchor_rect.loc.y
    } else if matches!(
        positioner.anchor_edges,
        xdg_positioner::Anchor::Bottom
            | xdg_positioner::Anchor::BottomLeft
            | xdg_positioner::Anchor::BottomRight
    ) {
        positioner
            .anchor_rect
            .loc
            .y
            .checked_add(positioner.anchor_rect.size.h)?
    } else {
        positioner
            .anchor_rect
            .loc
            .y
            .checked_add(positioner.anchor_rect.size.h / 2)?
    };
    let mut x = positioner.offset.x.checked_add(anchor_x)?;
    let mut y = positioner.offset.y.checked_add(anchor_y)?;
    let width = positioner.rect_size.w;
    let height = positioner.rect_size.h;
    if width < 1 || height < 1 {
        return None;
    }
    if matches!(
        positioner.gravity,
        xdg_positioner::Gravity::Left
            | xdg_positioner::Gravity::TopLeft
            | xdg_positioner::Gravity::BottomLeft
    ) {
        x = x.checked_sub(width)?;
    } else if !matches!(
        positioner.gravity,
        xdg_positioner::Gravity::Right
            | xdg_positioner::Gravity::TopRight
            | xdg_positioner::Gravity::BottomRight
    ) {
        x = x.checked_sub(width / 2)?;
    }
    if matches!(
        positioner.gravity,
        xdg_positioner::Gravity::Top
            | xdg_positioner::Gravity::TopLeft
            | xdg_positioner::Gravity::TopRight
    ) {
        y = y.checked_sub(height)?;
    } else if !matches!(
        positioner.gravity,
        xdg_positioner::Gravity::Bottom
            | xdg_positioner::Gravity::BottomLeft
            | xdg_positioner::Gravity::BottomRight
    ) {
        y = y.checked_sub(height / 2)?;
    }
    let right = x.checked_add(width)?;
    let bottom = y.checked_add(height)?;
    (right >= x && bottom >= y).then(|| Rectangle::new((x, y).into(), (width, height).into()))
}

/// Apply the client's requested popup constraint adjustments against the
/// output rectangle. The target is expressed in the popup parent's logical
/// coordinate space, as required by `xdg_positioner`.
pub(super) fn constrained_popup_geometry(
    positioner: PositionerState,
    target: Rectangle<i32, Logical>,
) -> Option<Rectangle<i32, Logical>> {
    // Validate all client-controlled arithmetic before entering Smithay's
    // convenience implementation. Its normal-input contract is sound, but
    // this boundary must fail closed for hostile i32 values.
    checked_popup_geometry(&positioner)?;
    let geometry = positioner.get_unconstrained_geometry(target);
    let right = geometry.loc.x.checked_add(geometry.size.w)?;
    let bottom = geometry.loc.y.checked_add(geometry.size.h)?;
    (geometry.size.w >= 1
        && geometry.size.h >= 1
        && right >= geometry.loc.x
        && bottom >= geometry.loc.y)
        .then_some(geometry)
}

#[cfg(test)]
mod popup_geometry_tests {
    use super::{
        PopupParent, PositionerState, checked_point_add, checked_popup_geometry,
        constrained_popup_geometry, dnd_icon_position, popup_descends_from, resolve_popup_offsets,
    };
    use smithay::{
        reexports::wayland_protocols::xdg::shell::server::xdg_positioner, utils::Rectangle,
    };

    #[test]
    fn positioner_arithmetic_is_checked_before_smithay_geometry() {
        let mut positioner = PositionerState {
            rect_size: (32, 24).into(),
            anchor_rect: smithay::utils::Rectangle::new((i32::MAX - 4, 10).into(), (16, 16).into()),
            anchor_edges: xdg_positioner::Anchor::Right,
            gravity: xdg_positioner::Gravity::Bottom,
            ..PositionerState::default()
        };
        assert!(checked_popup_geometry(&positioner).is_none());

        positioner.anchor_rect =
            smithay::utils::Rectangle::new((10, i32::MIN + 4).into(), (16, 16).into());
        positioner.anchor_edges = xdg_positioner::Anchor::Bottom;
        positioner.gravity = xdg_positioner::Gravity::Top;
        assert!(checked_popup_geometry(&positioner).is_none());
    }

    #[test]
    fn positioner_geometry_matches_smithay_for_normal_values() {
        let positioner = PositionerState {
            rect_size: (80, 40).into(),
            anchor_rect: smithay::utils::Rectangle::new((10, 20).into(), (1, 1).into()),
            anchor_edges: xdg_positioner::Anchor::TopLeft,
            gravity: xdg_positioner::Gravity::BottomRight,
            offset: (3, 4).into(),
            ..PositionerState::default()
        };
        assert_eq!(
            checked_popup_geometry(&positioner),
            Some(positioner.get_geometry())
        );
    }

    #[test]
    fn popup_constraints_flip_before_the_output_edge() {
        let positioner = PositionerState {
            rect_size: (100, 40).into(),
            anchor_rect: Rectangle::new((180, 10).into(), (1, 1).into()),
            anchor_edges: xdg_positioner::Anchor::Right,
            gravity: xdg_positioner::Gravity::Right,
            constraint_adjustment: xdg_positioner::ConstraintAdjustment::FlipX,
            ..PositionerState::default()
        };
        let target = Rectangle::new((0, 0).into(), (200, 100).into());

        assert_eq!(
            constrained_popup_geometry(positioner, target),
            Some(Rectangle::new((80, -10).into(), (100, 40).into()))
        );
    }

    #[test]
    fn popup_constraints_slide_when_flip_is_not_requested() {
        let positioner = PositionerState {
            rect_size: (100, 40).into(),
            anchor_rect: Rectangle::new((180, 10).into(), (1, 1).into()),
            anchor_edges: xdg_positioner::Anchor::Right,
            gravity: xdg_positioner::Gravity::Right,
            constraint_adjustment: xdg_positioner::ConstraintAdjustment::SlideX,
            ..PositionerState::default()
        };
        let target = Rectangle::new((0, 0).into(), (200, 100).into());

        assert_eq!(
            constrained_popup_geometry(positioner, target),
            Some(Rectangle::new((100, -10).into(), (100, 40).into()))
        );
    }

    #[test]
    fn nested_popup_offsets_follow_parent_repositioning() {
        let parents = [
            PopupParent::Root,
            PopupParent::Popup(0),
            PopupParent::Popup(1),
        ];
        let relative = [(100, 40), (12, 8), (-3, 5)];

        assert_eq!(
            resolve_popup_offsets(&parents, &relative),
            Some(vec![(100, 40), (112, 48), (109, 53)])
        );
    }

    #[test]
    fn malformed_popup_parent_graph_fails_closed() {
        let cycle = [PopupParent::Popup(1), PopupParent::Popup(0)];
        assert!(resolve_popup_offsets(&cycle, &[(1, 2), (3, 4)]).is_none());

        let missing = [PopupParent::Missing];
        assert!(resolve_popup_offsets(&missing, &[(1, 2)]).is_none());
    }

    #[test]
    fn popup_offset_arithmetic_saturates_at_coordinate_limits() {
        let parents = [PopupParent::Root, PopupParent::Popup(0)];
        let relative = [(i32::MAX, i32::MIN), (1, -1)];
        assert_eq!(
            resolve_popup_offsets(&parents, &relative),
            Some(vec![(i32::MAX, i32::MIN), (i32::MAX, i32::MIN)])
        );
    }

    #[test]
    fn popup_subtree_lookup_fails_closed_for_malformed_graphs() {
        let parents = [
            PopupParent::Root,
            PopupParent::Popup(0),
            PopupParent::Popup(1),
        ];
        assert_eq!(popup_descends_from(&parents, 2, 0), Some(true));
        assert_eq!(popup_descends_from(&parents, 0, 2), Some(false));

        let cycle = [
            PopupParent::Popup(1),
            PopupParent::Popup(0),
            PopupParent::Root,
        ];
        assert_eq!(popup_descends_from(&cycle, 0, 1), Some(true));
        assert_eq!(popup_descends_from(&cycle, 0, 0), Some(true));
        assert_eq!(popup_descends_from(&cycle, 0, 2), None);
    }

    #[test]
    fn input_method_origin_arithmetic_fails_closed_on_overflow() {
        assert_eq!(checked_point_add((12, -4), (8, 9)), Some((20, 5)));
        assert_eq!(checked_point_add((i32::MAX, 0), (1, 0)), None);
        assert_eq!(checked_point_add((0, i32::MIN), (0, -1)), None);
    }

    #[test]
    fn dnd_icon_position_uses_checked_pointer_offset_arithmetic() {
        assert_eq!(dnd_icon_position((320, 240), (-12, -8)), Some((308, 232)));
        assert_eq!(
            dnd_icon_position((i32::MAX, 0), (1, 0)),
            None,
            "a hostile offset must not wrap the icon to the opposite edge"
        );
    }
}
