// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Focus, pointer, keys, input-method popups and drag icons.

use super::*;

/// The place the seat was last told for the pointer, none once it left (see
/// [`ServerState::place_pointer`]).
#[derive(Debug, PartialEq)]
pub(super) struct PointerPlace {
    /// The surface under the pointer, and its origin in the window.
    target: (WlSurface, (i32, i32)),
    /// Where the pointer is in the window.
    at: (f64, f64),
}

impl ServerState {
    /// Remove the pointer's current surface focus without changing Live's
    /// logical pointer position. This is the protocol-side half of a VT
    /// pause; the host can restore the logical cursor on resume without
    /// leaving a stale client hover or popup grab active.
    pub(super) fn clear_pointer_focus(&mut self) {
        let Some(pointer) = self.seat.get_pointer() else {
            return;
        };
        let event = MotionEvent {
            location: pointer.current_location(),
            serial: SERIALS.next_serial(),
            time: self.time(),
        };
        self.pointer_place = None;
        pointer.motion(self, None, &event);
        pointer.frame(self);
    }

    /// Withdraw the protocol seat while the physical session is inactive.
    /// This is idempotent because libseat/DRM callbacks can report the same
    /// transition more than once during a VT handoff.
    pub(super) fn pause(&mut self) {
        if self.paused {
            return;
        }
        self.paused = true;
        self.dismiss_popup_grab();
        if let Some(pointer) = self.seat.get_pointer()
            && pointer.is_grabbed()
        {
            // DnDGrab's unset hook emits the protocol cancellation boundary;
            // it also prevents a grab from surviving a VT withdrawal.
            pointer.unset_grab(self, SERIALS.next_serial(), self.time());
        }
        self.finish_dnd();
        self.last_pointer_press = None;
        self.clear_pointer_focus();
        self.update_keyboard_focus();
    }

    /// Restore effective focus and pointer-constraint eligibility after the
    /// host has resumed and requested fresh client content.
    pub(super) fn resume(&mut self) {
        if !self.paused {
            return;
        }
        self.paused = false;
        self.update_keyboard_focus();
    }

    pub(super) fn focus_for_window(&self, window: WindowId) -> Option<Focus> {
        let window = self.window(window).filter(|window| window.mapped)?;
        if window.overlay {
            // An X11 override-redirect surface is a pointer/menu overlay;
            // its X11 client manages any private grab itself.
            return None;
        }
        match &window.shell {
            Shell::Xdg(toplevel) => Some(Focus::Surface(toplevel.wl_surface().clone())),
            Shell::X11(x11) => Some(Focus::X11(x11.clone())),
            Shell::Layer(layer) => {
                let state = Self::layer_cached_state(layer.wl_surface());
                (state.keyboard_interactivity != KeyboardInteractivity::None)
                    .then(|| Focus::Surface(layer.wl_surface().clone()))
            }
            Shell::InputMethod(_) | Shell::DndIcon(_) => None,
        }
    }

    /// Reconcile Live's desired focus with layer-shell's effective focus.
    /// This is the single seat-focus transition point so a layer cannot
    /// accidentally leave a stale keyboard target behind after unmapping.
    pub(super) fn update_keyboard_focus(&mut self) {
        let exclusive = self.exclusive_layer();
        if exclusive.is_some() && self.popup_grab.is_some() {
            // A lock screen/panel must not inherit an xdg_popup keyboard
            // grab from the regular desktop.
            self.dismiss_popup_grab();
        }
        let requested = (!self.paused).then(|| exclusive.or(self.desired_keyboard_focus));
        let target = requested
            .flatten()
            .and_then(|window| self.focus_for_window(window));
        let Some(keyboard) = self.seat.get_keyboard() else {
            return;
        };
        if keyboard.current_focus().as_ref() != target.as_ref() {
            keyboard.set_focus(self, target, SERIALS.next_serial());
        }
        self.update_constraint();
    }

    pub(super) fn keyboard_focus(&mut self, window: WindowId, focused: bool) {
        let Some(candidate) = self.window(window) else {
            return;
        };
        if candidate.overlay {
            return;
        }
        if let Shell::Layer(layer) = &candidate.shell {
            let state = Self::layer_cached_state(layer.wl_surface());
            if state.keyboard_interactivity == KeyboardInteractivity::None {
                tracing::debug!(
                    ?window,
                    "floor: ignored keyboard focus request for non-interactive layer"
                );
                return;
            }
        }
        if focused {
            self.desired_keyboard_focus = Some(window);
        } else if self.desired_keyboard_focus == Some(window) {
            self.desired_keyboard_focus = None;
        }
        self.update_keyboard_focus();
    }

    /// The surface with the keyboard focus, if any.
    pub(super) fn keyboard_surface(&self) -> Option<WlSurface> {
        let focus = self.seat.get_keyboard()?.current_focus()?;
        focus.wl_surface().map(std::borrow::Cow::into_owned)
    }

    /// Find a surface's current output origin in logical coordinates. The
    /// focused text-input surface may be the root, an XDG popup, or a
    /// subsurface; all three are resolved through the same server-owned
    /// geometry records before an IME popup is placed.
    pub(super) fn surface_output_origin(&self, surface: &WlSurface) -> Option<(i32, i32)> {
        // The top of its tree (a window's root or a popup) is placed by the
        // server; the subsurfaces below it by their positions.
        let root = root_of(surface)?;
        let top = self.tree_output_origin(&root)?;
        let mut chain = Vec::new();
        let mut current = surface.clone();
        while current.id() != root.id() {
            let parent = get_parent(&current)?;
            let location = with_states(&current, |states| {
                states
                    .cached_state
                    .get::<SubsurfaceCachedState>()
                    .current()
                    .location
            });
            chain.push(location);
            current = parent;
            if chain.len() > MAX_SURFACE_TREE_DEPTH {
                return None;
            }
        }
        chain.into_iter().rev().try_fold(top, |origin, location| {
            checked_point_add(origin, (location.x, location.y))
        })
    }

    /// Where a surface tree's top (a window's root or one of its popups)
    /// starts on the output.
    fn tree_output_origin(&self, top: &WlSurface) -> Option<(i32, i32)> {
        let window = &self.windows[self.index_of_tree(top)?];
        if window.is(top) {
            return root_surface_origin(window);
        }
        let popup = window
            .popups
            .iter()
            .find(|popup| popup.surface.wl_surface() == top)?;
        let origin = popup_surface_origin(window, &self.surface_parts, popup)?;
        checked_point_add(window.position, origin)
    }

    /// Compute the output origin of an input-method popup from its current
    /// parent and caret rectangle. Checked arithmetic keeps malformed client
    /// coordinates from wrapping into an unrelated part of the output.
    pub(super) fn input_method_popup_position(
        &self,
        popup: &InputMethodPopupSurface,
    ) -> Option<(i32, i32)> {
        let parent = popup.get_parent()?;
        let origin = self.surface_output_origin(&parent.surface)?;
        let local = popup.location();
        checked_point_add(origin, (local.x, local.y))
    }

    pub(super) fn tell_input_method_popup(&mut self, index: usize, size: (u32, u32)) {
        let Some(window) = self.windows.get(index) else {
            return;
        };
        let Shell::InputMethod(popup) = &window.shell else {
            return;
        };
        let (x, y) = window.position;
        let size = window.content.view.map_or(size, |view| view.logical);
        self.out.send(FromFloor::InputMethodPopup {
            window: window.id,
            client: window.client,
            x,
            y,
            size,
        });
        tracing::trace!(
            window = ?window.id,
            client = ?window.client,
            surface = ?popup.wl_surface().id(),
            x,
            y,
            size = ?size,
            "floor: input-method popup placement"
        );
    }

    pub(super) fn tell_dnd_icon(&mut self, index: usize, size: (u32, u32)) {
        let Some(window) = self.windows.get(index) else {
            return;
        };
        let Shell::DndIcon(surface) = &window.shell else {
            return;
        };
        let (x, y) = window.position;
        let size = window.content.view.map_or(size, |view| view.logical);
        self.out.send(FromFloor::DndIcon {
            window: window.id,
            client: window.client,
            x,
            y,
            size,
        });
        tracing::trace!(
            window = ?window.id,
            client = ?window.client,
            surface = ?surface.id(),
            x,
            y,
            size = ?size,
            offset = ?window.dnd_offset,
            "floor: drag icon placement"
        );
    }

    /// Remove a detached IME popup through one idempotent path. The same
    /// path is used for focus loss, disable, replacement, destruction and
    /// disconnect, so no content lease or Live overlay can survive one of
    /// those transitions.
    pub(super) fn dismiss_input_method_popup(&mut self, popup: &InputMethodPopupSurface) {
        let Some(index) = self.windows.iter().position(
            |window| matches!(&window.shell, Shell::InputMethod(candidate) if candidate == popup),
        ) else {
            return;
        };
        let Window { id, client, .. } = self.remove_window(index);
        tracing::debug!(?id, ?client, "floor: input-method popup dismissed");
    }

    /// Remove the active drag icon and release its retained content through
    /// the same ledger used by every other detached surface. This function is
    /// intentionally idempotent: drop, source loss, pause and destruction
    /// can race at the protocol boundary.
    pub(super) fn dismiss_dnd_icon(&mut self) {
        let Some(index) = self
            .windows
            .iter()
            .position(|window| matches!(window.shell, Shell::DndIcon(_)))
        else {
            return;
        };
        let Window { id, client, .. } = self.remove_window(index);
        tracing::debug!(?id, ?client, "floor: drag icon dismissed");
    }

    pub(super) fn start_dnd_icon(&mut self, source: Option<WlDataSource>, icon: Option<WlSurface>) {
        self.dismiss_dnd_icon();
        self.dnd_source = source;
        let Some(icon) = icon else {
            return;
        };
        let Some(client) = self.client_key(&icon) else {
            tracing::warn!(surface = ?icon.id(), "floor: drag icon has no known client");
            return;
        };
        let id = WindowId(self.next_window);
        self.next_window = self.next_window.saturating_add(1).max(1);
        self.send_scale(&icon);
        self.windows.push(Window::new_dnd_icon(
            id,
            client,
            icon,
            self.pointer_position,
        ));
        tracing::debug!(?id, ?client, "floor: drag icon admitted");
    }

    pub(super) fn finish_dnd(&mut self) {
        self.dnd_source = None;
        self.dismiss_dnd_icon();
    }

    pub(super) fn prune_dnd_icons(&mut self) {
        let source_dead = self
            .dnd_source
            .as_ref()
            .is_some_and(|source| !source.alive());
        let icon_dead = self
            .windows
            .iter()
            .any(|window| matches!(&window.shell, Shell::DndIcon(surface) if !surface.alive()));
        if source_dead || icon_dead {
            tracing::debug!(source_dead, icon_dead, "floor: drag icon lifecycle ended");
            self.finish_dnd();
        }
    }

    pub(super) fn prune_input_method_popups(&mut self) {
        let stale = self
            .windows
            .iter()
            .filter_map(|window| match &window.shell {
                Shell::InputMethod(popup) if !popup.alive() => Some(popup.clone()),
                _ => None,
            })
            .collect::<Vec<_>>();
        for popup in stale {
            self.dismiss_input_method_popup(&popup);
        }
    }

    pub(super) fn reposition_input_method_popups(&mut self) {
        let updates = self
            .windows
            .iter()
            .enumerate()
            .filter_map(|(index, window)| {
                let Shell::InputMethod(popup) = &window.shell else {
                    return None;
                };
                Some((index, popup.clone(), window.mapped))
            })
            .collect::<Vec<_>>();
        for (index, popup, mapped) in updates {
            let Some(position) = self.input_method_popup_position(&popup) else {
                continue;
            };
            self.windows[index].position = position;
            if mapped {
                self.tell_input_method_popup(index, (1, 1));
            }
        }
    }
}

impl ServerState {
    /// Pick the topmost mapped popup under a visible parent-window-local
    /// point, or the toplevel surface when no popup contains it.
    ///
    /// Live reports coordinates in the visible client rectangle. Wayland's
    /// `set_window_geometry` instead defines the root surface's protocol
    /// origin, and popup offsets are relative to that root surface. Translate
    /// both into the same visible coordinate space before hit-testing, then
    /// return the corresponding visible origin for Smithay's local-coordinate
    /// conversion.
    pub(super) fn pointer_target(
        &self,
        window: WindowId,
        x: f64,
        y: f64,
    ) -> Option<(WlSurface, (i32, i32))> {
        let window = self.window(window).filter(|w| w.mapped)?;
        let root = window.surface.clone()?;
        let root_offset = window.content.offset;
        for popup in window
            .popups
            .iter()
            .rev()
            .filter(|popup| popup.surface.alive() && popup.mapped)
        {
            // The menu as drawn is its window geometry, at `popup.offset`
            // in the visible rectangle; the client hears coordinates from
            // its surface's origin, shadow included.
            let local_x = x - f64::from(popup.offset.0);
            let local_y = y - f64::from(popup.offset.1);
            if local_x >= 0.0
                && local_y >= 0.0
                && local_x < f64::from(popup.size.0)
                && local_y < f64::from(popup.size.1)
            {
                let origin = popup_surface_origin(window, &self.surface_parts, popup)?;
                return Some((popup.surface.wl_surface().clone(), origin));
            }
        }
        let root_origin = checked_point_sub((0, 0), root_offset)?;
        Some((root, root_origin))
    }

    /// A press closes every menu but those of the window it lands in (`on`,
    /// a window index; None for a press on no client window). That
    /// window's client handles presses in it and its menus itself. Every
    /// other window's menus close, each tree deepest first and once (the
    /// popup manager forgets what it dismissed, so a grab ended after it
    /// sends nothing again), whether or not they hold a grab; the press then
    /// goes on as it would.
    pub(super) fn press_closes_menus(&mut self, on: Option<usize>) {
        let grabbed = self
            .popup_grab
            .as_ref()
            .and_then(|grab| grab.current_grab())
            .and_then(|focus| focus.wl_surface().map(std::borrow::Cow::into_owned))
            .and_then(|surface| self.window_of(&surface));
        for (index, window) in self.windows.iter().enumerate() {
            if Some(index) == on {
                continue;
            }
            let Some(root) = window.surface.as_ref() else {
                continue;
            };
            for popup in &window.popups {
                if popup.surface.alive()
                    && popup.surface.get_parent_surface().as_ref() == Some(root)
                {
                    let _ =
                        PopupManager::dismiss_popup(root, &PopupKind::Xdg(popup.surface.clone()));
                }
            }
        }
        if grabbed.is_some() && grabbed != on {
            self.dismiss_popup_grab();
        }
    }

    /// Let go of what the seat holds that `held` names: the popup grab,
    /// the keyboard focus, and the pointer's focus and grab. A client that
    /// is gone at once (a buried XWayland) must not leave the seat aimed at
    /// its surfaces until the backend has cleaned it up.
    pub(super) fn release_seat(&mut self, held: impl Fn(&Focus) -> bool) {
        if self
            .popup_grab
            .as_ref()
            .and_then(PopupGrab::current_grab)
            .is_some_and(|grabbed| held(&grabbed))
        {
            self.dismiss_popup_grab();
        }
        let serial = SERIALS.next_serial();
        if let Some(keyboard) = self.seat.get_keyboard()
            && keyboard.current_focus().is_some_and(|focus| held(&focus))
        {
            keyboard.set_focus(self, None, serial);
        }
        if let Some(pointer) = self.seat.get_pointer()
            && pointer
                .current_focus()
                .is_some_and(|surface| held(&Focus::Surface(surface)))
        {
            pointer.unset_grab(self, serial, self.time());
            let event = MotionEvent {
                location: pointer.current_location(),
                serial,
                time: self.time(),
            };
            pointer.motion(self, None, &event);
            pointer.frame(self);
        }
    }

    /// Close the menus that hold the grab, and end it.
    pub(super) fn dismiss_popup_grab(&mut self) {
        if let Some(mut grab) = self.popup_grab.take() {
            grab.ungrab(PopupUngrabStrategy::All);
            self.end_popup_grab();
        }
    }

    /// End the menus' grab if the last of them is gone. Their client closes
    /// them by itself (Escape, a chosen item), and Smithay's grabs would
    /// outlive them until the next motion, button or key.
    pub(super) fn settle_popup_grab(&mut self) {
        self.popup_manager.cleanup();
        if self.popup_grab.as_ref().is_some_and(PopupGrab::has_ended) {
            self.popup_grab = None;
            self.end_popup_grab();
        }
    }

    /// Take the pointer and the keyboard from a menus' grab that is over:
    /// the pointer goes to the surface it is on, the keyboard to the window
    /// Live wants it in. A drag begun from a menu has its own grab by now,
    /// which stays.
    fn end_popup_grab(&mut self) {
        if let Some(pointer) = self.seat.get_pointer()
            && pointer.with_grab(|_, grab| grab.is::<PopupPointerGrab<Self>>()) == Some(true)
        {
            pointer.unset_grab(self, SERIALS.next_serial(), self.time());
            pointer.frame(self);
        }
        if let Some(keyboard) = self.seat.get_keyboard()
            && keyboard.with_grab(|_, grab| grab.is::<PopupKeyboardGrab<Self>>()) == Some(true)
        {
            keyboard.unset_grab(self);
        }
        self.update_keyboard_focus();
    }

    /// The pointer is `at` a place in `window`, brought there by the move
    /// `by` if the mouse moved. Both are one pointer frame: in two,
    /// XWayland moves the pointer with one X11 device and then another, and
    /// an app that reads the wheel as positions (Chromium) starts over at
    /// each change of device, so it loses the next click (A47).
    pub(super) fn pointer_motion(
        &mut self,
        window: WindowId,
        at: (f64, f64),
        by: Option<RelativeMove>,
    ) {
        if self.paused {
            return;
        }
        let Some(pointer) = self.seat.get_pointer() else {
            return;
        };
        let placed = self.place_pointer(&pointer, window, at);
        let moved = by.is_some_and(|by| self.move_pointer(&pointer, by));
        if placed || moved {
            pointer.frame(self);
        }
        if placed {
            self.update_constraint();
        }
    }

    /// Tell the seat the pointer is at (`x`, `y`) in `window`, for the
    /// caller to end the frame; false if there was nothing to tell. Live
    /// says the place with every move, click and turn of the wheel, as what
    /// is under a still pointer may have changed; the client hears it only
    /// if the place did, since a motion is a change of X11 device too (see
    /// [`Self::pointer_motion`]).
    ///
    /// The invariant: holding a place back never changes what a client or a
    /// grab would otherwise see, apart from the repeated motion itself. So a
    /// place is held back only if the surface there has the pointer, at that
    /// place. A drag, or a menus' grab over another client, keeps the pointer
    /// from the surface under it and goes by the motions it hears, so a
    /// menus' grab that starts forgets the place; Smithay would end one at
    /// the next motion, so it ends with its last menu
    /// ([`Self::settle_popup_grab`]); and a held button keeps the pointer on
    /// its surface while the pointer is away, so a leave forgets the place.
    /// `pointer_tests` compares the two.
    fn place_pointer(
        &mut self,
        pointer: &PointerHandle<Self>,
        window: WindowId,
        (x, y): (f64, f64),
    ) -> bool {
        let Some((surface, popup_offset)) = self.pointer_target(window, x, y) else {
            return false;
        };
        if !x.is_finite() || !y.is_finite() {
            return false;
        }
        // A locked pointer stays where it is: its client hears only
        // relative motion.
        if matches!(self.constraint, Some((_, Constraint::Locked))) {
            return false;
        }
        let place = PointerPlace {
            target: (surface.clone(), popup_offset),
            at: (x, y),
        };
        let repeated = pointer.current_focus().as_ref() == Some(&surface)
            && self.pointer_place.as_ref() == Some(&place);
        #[cfg(test)]
        let repeated = repeated && !self.tells_every_place;
        if repeated {
            return false;
        }
        // Smithay subtracts the surface origin from the global event
        // location. The event is in the visible client rectangle; the
        // returned origin is translated from root-surface protocol geometry
        // into that same visible coordinate space.
        let origin = (f64::from(popup_offset.0), f64::from(popup_offset.1));
        let event = MotionEvent {
            location: (x, y).into(),
            serial: SERIALS.next_serial(),
            time: self.time(),
        };
        pointer.motion(self, Some((surface, origin.into())), &event);
        self.pointer_place = Some(place);
        true
    }

    /// Update the absolute output position used by detached visual protocol
    /// surfaces. Client-local motion remains a separate path because it is
    /// the only path that changes pointer focus and sends Wayland motion
    /// events.
    pub(super) fn pointer_position(&mut self, x: f64, y: f64) {
        if self.paused || !x.is_finite() || !y.is_finite() {
            return;
        }
        let coordinate = |value: f64| {
            value
                .round()
                .clamp(f64::from(i32::MIN), f64::from(i32::MAX)) as i32
        };
        self.pointer_position = (coordinate(x), coordinate(y));
        self.reposition_dnd_icons();
    }

    /// Move every active drag icon to the latest pointer position. There is
    /// normally one icon per seat, but iterating all retained icons makes
    /// teardown idempotent even when a client races a new drag with surface
    /// destruction.
    pub(super) fn reposition_dnd_icons(&mut self) {
        let pointer = self.pointer_position;
        let updates = self
            .windows
            .iter()
            .enumerate()
            .filter_map(|(index, window)| {
                matches!(window.shell, Shell::DndIcon(_))
                    .then(|| {
                        dnd_icon_position(pointer, window.dnd_offset)
                            .map(|position| (index, position))
                    })
                    .flatten()
            })
            .collect::<Vec<_>>();
        for (index, position) in updates {
            if self.windows[index].position == position {
                continue;
            }
            self.windows[index].position = position;
            if self.windows[index].mapped {
                self.tell_dnd_icon(index, (1, 1));
            }
        }
    }

    /// Relative motion alone for the client with the pointer (see
    /// [`ToFloor::RelativeMotion`]).
    pub(super) fn relative_motion(&mut self, by: RelativeMove) {
        if self.paused {
            return;
        }
        if let Some(pointer) = self.seat.get_pointer()
            && self.move_pointer(&pointer, by)
        {
            pointer.frame(self);
        }
    }

    /// Tell the client with the pointer that the mouse moved `by`, for the
    /// caller to end the frame; false if no window has the pointer. A
    /// client that never asked for relative motion hears nothing of it, and
    /// an empty frame if the place did not change either (Smithay does not
    /// say who asked; an empty frame means nothing to a client).
    fn move_pointer(&mut self, pointer: &PointerHandle<Self>, by: RelativeMove) -> bool {
        let (dx, dy) = (by.dx, by.dy);
        let (ux, uy) = by.unaccelerated.unwrap_or((dx, dy));
        if ![dx, dy, ux, uy].iter().all(|v| v.is_finite()) {
            return false;
        }
        let Some(surface) = pointer.current_focus() else {
            return false;
        };
        let Some(offset) = self
            .windows
            .iter()
            .find(|w| w.is(&surface))
            .map(|w| w.offset)
        else {
            return false;
        };
        let origin = (f64::from(-offset.0), f64::from(-offset.1));
        let utime = u64::try_from(self.start.elapsed().as_micros()).unwrap_or(u64::MAX);
        let event = RelativeMotionEvent {
            delta: (dx, dy).into(),
            delta_unaccel: (ux, uy).into(),
            utime,
        };
        pointer.relative_motion(self, Some((surface, origin.into())), &event);
        true
    }

    /// The constraint that should be active now: that of the window with
    /// both the pointer and the keyboard, if its region holds the pointer.
    pub(super) fn wanted_constraint(
        &self,
        pointer: &PointerHandle<Self>,
    ) -> Option<(WindowId, Constraint)> {
        let surface = pointer.current_focus()?;
        if self.keyboard_surface().as_ref() != Some(&surface) {
            return None;
        }
        let w = self.windows.iter().find(|w| w.mapped && w.is(&surface))?;
        // Where the pointer is on the surface (its window geometry starts
        // at `offset`).
        let at = pointer.current_location();
        #[allow(clippy::cast_possible_truncation)]
        let local = (
            (at.x + f64::from(w.offset.0)).floor() as i32,
            (at.y + f64::from(w.offset.1)).floor() as i32,
        );
        let kind = with_pointer_constraint(&surface, pointer, |c| {
            let c = c?;
            if c.region().is_some_and(|r| !r.contains(local)) {
                return None;
            }
            Some(match &*c {
                PointerConstraint::Locked(_) => Constraint::Locked,
                PointerConstraint::Confined(_) => Constraint::Confined,
            })
        })?;
        Some((w.id, kind))
    }

    /// Make the right pointer constraint active (see
    /// [`Self::wanted_constraint`]) and end the one that no longer is,
    /// telling Live of each change.
    pub(crate) fn update_constraint(&mut self) {
        let Some(pointer) = self.seat.get_pointer() else {
            return;
        };
        let want = (!self.paused)
            .then(|| self.wanted_constraint(&pointer))
            .flatten();
        let surface_of = |state: &Self, id: WindowId| {
            state
                .window(id)
                .and_then(|w| w.surface.clone())
                .filter(Resource::is_alive)
        };
        if let Some((window, kind)) = self.constraint {
            let active = surface_of(self, window).is_some_and(|s| {
                with_pointer_constraint(&s, &pointer, |c| c.is_some_and(|c| c.is_active()))
            });
            if want == Some((window, kind)) && active {
                return;
            }
            if active && let Some(s) = surface_of(self, window) {
                with_pointer_constraint(&s, &pointer, |c| {
                    if let Some(c) = c {
                        c.deactivate();
                    }
                });
            }
            self.constraint = None;
            self.out.send(FromFloor::Pointer {
                window,
                constraint: Constraint::Released,
            });
        }
        let Some((window, kind)) = want else {
            return;
        };
        let Some(surface) = surface_of(self, window) else {
            return;
        };
        with_pointer_constraint(&surface, &pointer, |c| {
            if let Some(c) = c {
                c.activate();
            }
        });
        self.constraint = Some((window, kind));
        self.out.send(FromFloor::Pointer {
            window,
            constraint: kind,
        });
    }

    pub(super) fn pointer_leave(&mut self) {
        // A menu stays open while the pointer is away (it may be moving to a
        // submenu past the window's edge); a press outside it closes it.
        if self.paused {
            self.clear_pointer_focus();
            return;
        }
        let Some(pointer) = self.seat.get_pointer() else {
            return;
        };
        let event = MotionEvent {
            location: (0.0, 0.0).into(),
            serial: SERIALS.next_serial(),
            time: self.time(),
        };
        self.pointer_place = None;
        pointer.motion(self, None, &event);
        pointer.frame(self);
        self.update_constraint();
    }

    /// The window the pointer is on, also while a menus' grab keeps the
    /// pointer from it: then no surface has the pointer, but the place Live
    /// last said is known.
    fn window_under(&self, pointer: &PointerHandle<Self>) -> Option<usize> {
        let focus = pointer.current_focus();
        let place = || Some(self.pointer_place.as_ref()?.target.0.clone());
        self.window_of(&focus.or_else(place)?)
    }

    pub(super) fn pointer_button(&mut self, button: u32, pressed: bool) {
        if self.paused {
            return;
        }
        let Some(pointer) = self.seat.get_pointer() else {
            return;
        };
        if pressed {
            self.press_closes_menus(self.window_under(&pointer));
        }
        let serial = SERIALS.next_serial();
        // Asked only now: closing the menus may have ended their grab, which
        // gives the pointer to the surface under it, and the press with it.
        if pressed
            && let Some(surface) = pointer.current_focus()
            && let Some(client) = self.client_key(&surface)
        {
            self.last_pointer_press = Some((serial, client));
        }
        let event = ButtonEvent {
            button,
            state: if pressed {
                ButtonState::Pressed
            } else {
                ButtonState::Released
            },
            serial,
            time: self.time(),
        };
        pointer.button(self, &event);
        pointer.frame(self);
    }

    pub(super) fn pointer_axis(&mut self, x: f64, y: f64, steps: Option<(i32, i32)>) {
        if self.paused {
            return;
        }
        let Some(pointer) = self.seat.get_pointer() else {
            return;
        };
        if !x.is_finite() || !y.is_finite() {
            return;
        }
        let source = if steps.is_some() {
            AxisSource::Wheel
        } else {
            AxisSource::Finger
        };
        let mut frame = AxisFrame::new(self.time()).source(source);
        if x != 0.0 {
            frame = frame.value(Axis::Horizontal, x);
        }
        if y != 0.0 {
            frame = frame.value(Axis::Vertical, y);
        }
        if let Some((sx, sy)) = steps {
            if sx != 0 {
                frame = frame.v120(Axis::Horizontal, sx);
            }
            if sy != 0 {
                frame = frame.v120(Axis::Vertical, sy);
            }
        }
        pointer.axis(self, frame);
        pointer.frame(self);
    }

    pub(super) fn key(&mut self, code: u32, pressed: bool, mods: Mods) {
        if self.paused {
            return;
        }
        let Some(keyboard) = self.seat.get_keyboard() else {
            return;
        };
        let Some(xkb) = code.checked_add(8) else {
            return;
        };
        let keycode = Keycode::from(xkb);
        if !pressed && !keyboard.pressed_keys().contains(&keycode) {
            // Its press went to Live, or to nobody.
            return;
        }
        // Modifier keys come through like any other key, so the client's
        // modifiers follow them. Live's modifiers with each key catch the
        // cases where they did not (one pressed or let go while Live's
        // window was not focused): the client hears them before the key,
        // so the key is read with them. (Smithay sends a key's own
        // modifier change after the key, which is right only for a
        // modifier key.)
        self.modifiers(mods);
        let key_state = if pressed {
            KeyState::Pressed
        } else {
            KeyState::Released
        };
        let ((), mods_changed) = keyboard.input_intercept(self, keycode, key_state, |_, _, _| ());
        let serial = SERIALS.next_serial();
        let time = self.time();
        keyboard.input_forward(self, keycode, key_state, serial, time, mods_changed);
    }

    /// Hold `mods` (locks are kept as they are) and tell the focused
    /// client if that changed them.
    pub(super) fn modifiers(&mut self, mods: Mods) {
        if self.paused {
            return;
        }
        let Some(keyboard) = self.seat.get_keyboard() else {
            return;
        };
        let mut state = keyboard.modifier_state();
        state.shift = mods.shift;
        state.ctrl = mods.ctrl;
        state.alt = mods.alt;
        state.logo = mods.logo;
        if keyboard.set_modifier_state(state) != 0
            && let Some(focus) = keyboard.current_focus()
        {
            let seat = self.seat.clone();
            let now = keyboard.modifier_state();
            KeyboardTarget::modifiers(&focus, &seat, self, now, SERIALS.next_serial());
        }
    }
}
