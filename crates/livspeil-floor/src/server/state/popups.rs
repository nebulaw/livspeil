// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Popups (`xdg_popup`): menus, tooltips, dropdowns.
//!
//! Each is a [`Window`] of its own, shown above every window without a frame
//! ([`FromFloor::Popup`]): its frames, callbacks, budget and buffers are a
//! window's, and Live draws it and finds the pointer in it wherever it is on
//! the output, also past the edge of the window it belongs to (D95, A15). It
//! names its parent once, when it is made: a window that exists by then, so a
//! parent always comes before its popups in the list, and no chain is cyclic
//! or missing a link. A popup goes, or is unmapped, with its parent.

use super::*;

/// The most popups one client has at once, and the most a chain of submenus
/// has: past either a new one is dismissed. Every popup is looked at on each
/// press and refresh, so a client must not make as many as it likes.
const MAX_POPUPS_PER_CLIENT: usize = 256;
const MAX_POPUP_DEPTH: usize = 32;

/// What a popup's window has beside what every window has.
#[derive(Debug, Clone)]
pub(super) struct Popup {
    /// The window it was opened from: a window, a layer surface or a popup.
    pub(super) parent: WindowId,
    /// The window or layer surface it belongs to, at the end of its parents,
    /// and how many popups lead to it, itself included.
    owner: WindowId,
    depth: usize,
    /// The client's positioner state, retained so the popup can be
    /// reconstrained when its parent or the output moves.
    positioner: PositionerState,
    /// Where its window geometry is relative to its parent's (the positioner's
    /// placement), and its size, logical pixels.
    geometry: Rectangle<i32, Logical>,
    /// It committed since its configure: a grab it asks for now is refused
    /// (`xdg_popup.grab` must come before the initial commit).
    pub(super) committed: bool,
    /// Where Live was last told it is, and how large, while it is mapped.
    pub(super) told: Option<((i32, i32), (u32, u32))>,
}

impl ServerState {
    fn index(&self, window: WindowId) -> Option<usize> {
        self.windows.iter().position(|w| w.id == window)
    }

    /// The window that window `index` belongs to: itself unless it is a popup.
    pub(super) fn owner_of(&self, index: usize) -> usize {
        let owner = self.windows[index].popup.as_ref().map(|p| p.owner);
        owner.and_then(|owner| self.index(owner)).unwrap_or(index)
    }

    /// The popups opened from window `window`, directly or from each other,
    /// parents first.
    fn popups_of(&self, window: WindowId) -> Vec<WindowId> {
        let mut family = vec![window];
        for w in &self.windows {
            if w.popup.as_ref().is_some_and(|p| family.contains(&p.parent)) {
                family.push(w.id);
            }
        }
        family.split_off(1)
    }

    /// The window whose surface the menus' grab is on, if one is.
    pub(super) fn grabbed_window(&self) -> Option<usize> {
        let focus = self.popup_grab.as_ref()?.current_grab()?;
        self.window_of(focus.wl_surface()?.as_ref())
    }

    /// Where the pointer is when Live says that it is `at` a place in `window`
    /// and a menu of that window has the grab: in the topmost surface there of
    /// the window and its menus. Live says the element that was pressed until
    /// the button is let go, but a menu opened by the press is to hear the drag
    /// into it and the release (a menu bar, a menu opened by a held click).
    pub(super) fn place_in_menus(
        &self,
        window: WindowId,
        at: (f64, f64),
    ) -> (WindowId, (f64, f64)) {
        let owner = self.grabbed_window().map(|index| self.owner_of(index));
        let said = self.index(window);
        let (Some(owner), Some(said)) = (owner, said) else {
            return (window, at);
        };
        if self.owner_of(said) != owner {
            return (window, at);
        }
        let from = |other: &Window| {
            let (here, there) = (self.windows[said].position, other.position);
            (
                at.0 + f64::from(here.0) - f64::from(there.0),
                at.1 + f64::from(here.1) - f64::from(there.1),
            )
        };
        let owner = self.windows[owner].id;
        let family = self.popups_of(owner).into_iter().rev();
        family
            .chain([owner])
            .filter_map(|id| self.window(id).filter(|w| w.mapped))
            .find_map(|w| {
                let (width, height) = w.content.view?.logical;
                let (x, y) = from(w);
                let inside = x >= 0.0 && y >= 0.0 && x < f64::from(width) && y < f64::from(height);
                inside.then_some((w.id, (x, y)))
            })
            .unwrap_or((window, at))
    }

    /// Popup geometry for `positioner` over a parent at `origin` on the output,
    /// kept on the output as the client allows.
    fn popup_geometry(
        &self,
        origin: (i32, i32),
        positioner: PositionerState,
    ) -> Option<Rectangle<i32, Logical>> {
        let target = Rectangle::new(
            (origin.0.saturating_neg(), origin.1.saturating_neg()).into(),
            self.output_size.into(),
        );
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

    /// Admit and configure one xdg popup of window `parent`, whether that is an
    /// XDG toplevel, a layer-shell surface or another popup.
    pub(super) fn track_popup(
        &mut self,
        parent: usize,
        surface: PopupSurface,
        positioner: PositionerState,
    ) {
        let Some(client) = self.client_key(surface.wl_surface()) else {
            surface.send_popup_done();
            return;
        };
        let of_client = |w: &&Window| w.client == client && w.popup.is_some();
        let popups = self.windows.iter().filter(of_client).count();
        let (owner, depth) = match &self.windows[parent].popup {
            Some(popup) => (popup.owner, popup.depth + 1),
            None => (self.windows[parent].id, 1),
        };
        if popups >= MAX_POPUPS_PER_CLIENT || depth > MAX_POPUP_DEPTH {
            tracing::warn!(?client, popups, depth, "floor: too many popups: dismissed");
            surface.send_popup_done();
            return;
        }
        let (over, origin) = (self.windows[parent].id, self.windows[parent].position);
        let placed = self
            .popup_geometry(origin, positioner)
            .and_then(|geometry| Some((geometry, placed_at(origin, geometry)?)));
        let Some((geometry, position)) = placed else {
            tracing::warn!("floor server: rejected overflowing popup positioner");
            surface.send_popup_done();
            return;
        };
        if let Err(error) = self
            .popup_manager
            .track_popup(PopupKind::Xdg(surface.clone()))
        {
            tracing::warn!(error = %error, "floor server: popup manager rejected popup");
            surface.send_popup_done();
            return;
        }
        surface.with_pending_state(|state| {
            state.geometry = geometry;
            state.positioner = positioner;
        });
        if let Err(error) = surface.send_configure() {
            tracing::warn!(error = %error, "floor server: popup configure failed");
            surface.send_popup_done();
            return;
        }
        let id = WindowId(self.next_window);
        self.next_window = self.next_window.saturating_add(1).max(1);
        let mut window = Window::new(id, client, Shell::Popup(surface));
        window.overlay = true;
        window.position = position;
        window.popup = Some(Popup {
            parent: over,
            owner,
            depth,
            positioner,
            geometry,
            committed: false,
            told: None,
        });
        self.windows.push(window);
        tracing::debug!(
            window = ?id,
            parent = ?over,
            geometry = ?(geometry.loc.x, geometry.loc.y, geometry.size.w, geometry.size.h),
            "floor server: popup tracked"
        );
    }

    /// The client places popup `index` anew.
    pub(super) fn reposition_popup(&mut self, index: usize, positioner: PositionerState) -> bool {
        let id = self.windows[index].id;
        if !self.place_popup(index, positioner) {
            return false;
        }
        self.reconstrain_popups(id);
        true
    }

    /// Place popup `index` by `positioner` where its parent is now: false if it
    /// has no place.
    fn place_popup(&mut self, index: usize, positioner: PositionerState) -> bool {
        let Some(popup) = self.windows[index].popup.clone() else {
            return false;
        };
        let Some(parent) = self.index(popup.parent) else {
            return false;
        };
        let origin = self.windows[parent].position;
        let placed = self
            .popup_geometry(origin, positioner)
            .and_then(|geometry| Some((geometry, placed_at(origin, geometry)?)));
        let Some((geometry, position)) = placed else {
            return false;
        };
        let window = &mut self.windows[index];
        window.position = position;
        window.popup = Some(Popup {
            positioner,
            geometry,
            ..popup
        });
        if let Shell::Popup(surface) = &window.shell {
            surface.with_pending_state(|state| {
                state.geometry = geometry;
                state.positioner = positioner;
            });
        }
        if window.mapped {
            self.tell_popup(index);
        }
        true
    }

    /// Window `window` or the output moved: its popups are placed again,
    /// parents first, and those whose clients asked for it hear of it.
    pub(super) fn reconstrain_popups(&mut self, window: WindowId) {
        for id in self.popups_of(window) {
            let Some(index) = self.index(id) else {
                continue;
            };
            let Some(before) = self.windows[index].popup.clone() else {
                continue;
            };
            if !self.place_popup(index, before.positioner) {
                tracing::warn!(popup = ?id, "floor: popup could not be reconstrained");
                continue;
            }
            let window = &self.windows[index];
            let moved = window.popup.as_ref().map(|p| p.geometry) != Some(before.geometry);
            if moved
                && before.positioner.reactive
                && let Shell::Popup(surface) = &window.shell
                && let Err(error) = surface.send_configure()
            {
                tracing::debug!(error = %error, "floor: reactive popup configure failed");
            }
        }
    }

    /// Tell Live where popup `index` is: relative to the window it belongs to,
    /// so that it goes where Live draws that. Nothing if it was told so.
    pub(super) fn tell_popup(&mut self, index: usize) {
        let window = &self.windows[index];
        let owner = &self.windows[self.owner_of(index)];
        let Some((x, y)) = checked_point_sub(window.position, owner.position) else {
            return;
        };
        let configured = window.popup.as_ref().map_or((1, 1), |popup| {
            let size = popup.geometry.size;
            (size.w.max(1).unsigned_abs(), size.h.max(1).unsigned_abs())
        });
        let size = window.content.view.map_or(configured, |view| view.logical);
        let message = FromFloor::Popup {
            window: window.id,
            client: window.client,
            over: owner.id,
            x,
            y,
            size,
        };
        let told = Some(((x, y), size));
        if let Some(popup) = &mut self.windows[index].popup
            && popup.told != told
        {
            popup.told = told;
            self.out.send(message);
        }
    }

    /// The menu on `surface` is gone, with its role or with the surface itself,
    /// and the menus opened from it with it, deepest first. Its window goes at
    /// once: the surface may become another menu, which must not be taken for
    /// this one.
    pub(super) fn remove_popup(&mut self, surface: &WlSurface) {
        let popup = self
            .index_of(surface)
            .filter(|&index| self.windows[index].popup.is_some());
        if let Some(index) = popup {
            tracing::debug!(window = ?self.windows[index].id, "floor server: popup closed");
            self.remove_window(index);
        }
    }

    /// Close the popups of window `window`, deepest first, as it closes, and
    /// tell their client; `gone` if it does not come back, nor do they.
    pub(super) fn close_popups_of(&mut self, window: WindowId, gone: bool) {
        let popups = self.popups_of(window);
        let grabbed = self
            .grabbed_window()
            .is_some_and(|index| popups.contains(&self.windows[index].id));
        if grabbed {
            // It tells every menu of the grab.
            self.dismiss_popup_grab();
        }
        for id in popups.into_iter().rev() {
            let Some(index) = self.index(id) else {
                continue;
            };
            if let Shell::Popup(surface) = &self.windows[index].shell
                && !grabbed
                && surface.alive()
            {
                surface.send_popup_done();
            }
            self.close_alone(index);
            if gone {
                self.windows.remove(index);
            }
        }
    }

    /// A surface of popup `index` committed. One that is shown may have a new
    /// size. One that has no buffer yet may wait for a frame callback to draw
    /// (Firefox's menus): nothing of it is shown to answer it, so the next
    /// refresh of the window it belongs to does ([`Self::refreshed`]), for
    /// which that window is drawn.
    pub(super) fn popup_committed(&mut self, index: usize) {
        if self.windows[index].popup.is_none() {
            return;
        }
        if self.windows[index].mapped {
            return self.tell_popup(index);
        }
        let waits = self.tree_of(index).iter().any(|surface| {
            with_states(surface, |states| {
                let mut attributes = states.cached_state.get::<SurfaceAttributes>();
                !attributes.current().frame_callbacks.is_empty()
            })
        });
        if waits {
            let owner = self.owner_of(index);
            self.pending_surface_frames.insert(self.windows[owner].id);
        }
    }

    /// The surfaces of the popups of window `window` that show nothing yet.
    pub(super) fn waiting_popups_of(&self, window: WindowId) -> Vec<WlSurface> {
        let popups = self.popups_of(window).into_iter();
        popups
            .filter_map(|id| self.index(id))
            .filter(|&index| !self.windows[index].mapped)
            .flat_map(|index| self.tree_of(index))
            .collect()
    }

    /// The surfaces of window `index`: its root and their subsurfaces.
    fn tree_of(&self, index: usize) -> Vec<WlSurface> {
        let mut surfaces = Vec::new();
        if let Some(root) = &self.windows[index].surface {
            let _ = walk_surface_tree_bounded(root, |surface| surfaces.push(surface.clone()));
        }
        surfaces
    }
}

/// Where `geometry`, relative to a parent at `origin`, is on the output.
fn placed_at(origin: (i32, i32), geometry: Rectangle<i32, Logical>) -> Option<(i32, i32)> {
    checked_point_add(origin, (geometry.loc.x, geometry.loc.y))
}

/// Where a window's root surface starts on the output: its visible
/// rectangle's place less the root's own geometry offset.
pub(super) fn root_surface_origin(window: &Window) -> Option<(i32, i32)> {
    checked_point_sub(window.position, window.content.offset)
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
        PositionerState, checked_point_add, checked_popup_geometry, constrained_popup_geometry,
        dnd_icon_position,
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
