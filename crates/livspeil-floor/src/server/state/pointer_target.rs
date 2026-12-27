// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Which surface of a window has the pointer. A window is a tree of surfaces
//! (a browser's page, a video, the controls over it), and each says where it
//! takes the pointer (`wl_surface.set_input_region`). The topmost one that
//! takes it at a place has it there: the order and the places are those the
//! window is drawn with ([`ServerState::shown_surfaces`]), so what a person
//! sees on top is what they press.

use smithay::input::pointer::ClickGrab;
use smithay::utils::Point;

use super::*;

/// A surface of a window, and where it starts in the window's visible
/// rectangle, which Live's places are in.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct PointerTarget {
    pub(super) surface: WlSurface,
    pub(super) origin: (i32, i32),
}

/// A surface of a window that is shown (see [`ServerState::shown_surfaces`]).
#[derive(Debug)]
pub(super) struct ShownSurface {
    pub(super) part: SurfacePartId,
    pub(super) surface: WlSurface,
    /// Where what is shown of it starts in the window's visible rectangle.
    pub(super) at: (i32, i32),
    /// Where that is on the surface: past its shadow, if it has one.
    pub(super) offset: (i32, i32),
    /// How big it is shown; none until its picture's size is known.
    pub(super) size: Option<(u32, u32)>,
}

impl ShownSurface {
    /// Whether what is shown of it covers `place` in the window.
    fn covers(&self, place: (f64, f64)) -> bool {
        let Some((width, height)) = self.size else {
            return false;
        };
        let x = place.0 - f64::from(self.at.0);
        let y = place.1 - f64::from(self.at.1);
        x >= 0.0 && y >= 0.0 && x < f64::from(width) && y < f64::from(height)
    }

    fn target(self) -> Option<PointerTarget> {
        Some(PointerTarget {
            origin: checked_point_sub(self.at, self.offset)?,
            surface: self.surface,
        })
    }
}

impl PointerTarget {
    /// The pixel of the surface that `place` in the window is in.
    #[allow(clippy::cast_possible_truncation)]
    pub(super) fn pixel(&self, place: (f64, f64)) -> (i32, i32) {
        (
            (place.0 - f64::from(self.origin.0)).floor() as i32,
            (place.1 - f64::from(self.origin.1)).floor() as i32,
        )
    }

    /// Whether the surface takes the pointer at `place` in the window.
    fn takes(&self, place: (f64, f64)) -> bool {
        with_states(&self.surface, |states| {
            let mut attributes = states.cached_state.get::<SurfaceAttributes>();
            let region = attributes.current().input_region.as_ref();
            region.is_none_or(|region| region.contains(self.pixel(place)))
        })
    }

    /// As the seat takes it: Smithay subtracts the origin from the place.
    pub(super) fn focus(self) -> (WlSurface, Point<f64, Logical>) {
        let origin = (f64::from(self.origin.0), f64::from(self.origin.1));
        (self.surface, origin.into())
    }
}

/// A place along a window `size` long, if it is in it. Live's places are in
/// what it draws, which a fraction may make a little longer: that part is the
/// last pixel's.
fn within(place: f64, size: u32) -> Option<f64> {
    let size = f64::from(size);
    (place >= 0.0 && place < size + 1.0).then(|| place.min(size - 0.5))
}

impl ServerState {
    /// The surface that has the pointer at `place` in window `index`; none
    /// where no surface of it takes the pointer, and outside what is drawn of
    /// the window: its surfaces are cut to that.
    pub(super) fn pointer_target(&self, index: usize, place: (f64, f64)) -> Option<PointerTarget> {
        let window = &self.windows[index];
        let (width, height) = window.content.view?.logical;
        let place = (within(place.0, width)?, within(place.1, height)?);
        // XWayland finds the X11 window that takes the pointer, by the shapes
        // it knows of all of them: it is not for the Floor to refuse it.
        let x11 = window.x11().is_some();
        let from_the_top = self.shown_surfaces(index).into_iter().rev();
        from_the_top
            .filter(|shown| shown.covers(place))
            .filter_map(ShownSurface::target)
            .find(|target| x11 || target.takes(place))
    }

    /// Who has the pointer in window `index` while a button is held, where
    /// `found` is under it: the surface that has it keeps it, also past the
    /// window's edge, so whoever heard the press hears the release. Smithay
    /// sees to that with a grab of its own for each press, but not for one
    /// made while a menu has the grab, nor for one that opened the menu. A
    /// menu's grab lets a drag go from one window of the menus to another.
    pub(super) fn kept_while_held(
        &self,
        pointer: &PointerHandle<Self>,
        index: usize,
        found: Option<PointerTarget>,
    ) -> Option<PointerTarget> {
        let grabbed_by_press = pointer.with_grab(|_, grab| grab.is::<ClickGrab<Self>>());
        if self.held_buttons.is_empty() || grabbed_by_press == Some(true) {
            return found;
        }
        let held = pointer.current_focus().and_then(|s| self.target_of(&s));
        let Some((holder, held)) = held else {
            return found;
        };
        if self.owner_of(holder) != self.owner_of(index) || (found.is_some() && holder != index) {
            return found;
        }
        // Its place in the window the pointer is said to be in.
        let (from, to) = (self.windows[index].position, self.windows[holder].position);
        let origin = checked_point_add(held.origin, checked_point_sub(to, from)?)?;
        Some(PointerTarget { origin, ..held })
    }

    /// The window `surface` is part of, and where it starts there.
    pub(super) fn target_of(&self, surface: &WlSurface) -> Option<(usize, PointerTarget)> {
        let index = self.window_of(surface)?;
        let mut origin = checked_point_sub((0, 0), self.windows[index].content.offset)?;
        let mut current = surface.clone();
        let mut depth = 0;
        while let Some(parent) = get_parent(&current) {
            if depth == MAX_SURFACE_TREE_DEPTH {
                return None;
            }
            depth += 1;
            let location = with_states(&current, |states| {
                let mut state = states.cached_state.get::<SubsurfaceCachedState>();
                state.current().location
            });
            origin = checked_point_add(origin, (location.x, location.y))?;
            current = parent;
        }
        let surface = surface.clone();
        Some((index, PointerTarget { surface, origin }))
    }

    /// Whether `surface` is part of window `index` and shown.
    pub(super) fn shows(&self, index: usize, surface: &WlSurface) -> bool {
        self.windows[index].mapped
            && self
                .shown_surfaces(index)
                .iter()
                .any(|shown| shown.surface == *surface)
    }
}
