// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Layer surfaces and toplevel windows.

use super::*;

impl ServerState {
    pub(super) fn layer_cached_state(surface: &WlSurface) -> LayerSurfaceCachedState {
        with_states(surface, |states| {
            let mut cached = states.cached_state.get::<LayerSurfaceCachedState>();
            *cached.current()
        })
    }

    pub(super) fn layer_configured(surface: &WlSurface) -> bool {
        with_states(surface, |states| {
            states
                .data_map
                .get::<LayerSurfaceData>()
                .and_then(|data| data.lock().ok())
                .is_some_and(|data| data.configured)
        })
    }

    pub(super) fn layer_initial_configure_sent(surface: &WlSurface) -> bool {
        with_states(surface, |states| {
            states
                .data_map
                .get::<LayerSurfaceData>()
                .and_then(|data| data.lock().ok())
                .is_some_and(|data| data.initial_configure_sent)
        })
    }

    pub(super) fn layer_rank(layer: WlrLayer) -> u8 {
        match layer {
            WlrLayer::Background => 0,
            WlrLayer::Bottom => 1,
            WlrLayer::Top => 2,
            WlrLayer::Overlay => 3,
        }
    }

    /// Recompute every layer surface as one output transaction. The ordered
    /// arrangement is kept in Floor, while only detached placement crosses
    /// to Live. A client can change anchors, margins, size, layer or
    /// exclusive zone in one commit; all surfaces are then configured from
    /// the same work-area snapshot.
    pub(super) fn arrange_layers(&mut self) {
        let Ok(mut arrangement) = LayerArrangement::new(self.output_size.into()) else {
            tracing::error!(output = ?self.output_size, "floor: invalid layer output size");
            return;
        };
        let mut indexes: Vec<(u8, usize)> = self
            .windows
            .iter()
            .enumerate()
            .filter_map(|(index, window)| {
                window
                    .layer
                    .as_ref()
                    .filter(|layer| layer.active)
                    .map(|layer| (Self::layer_rank(layer.layer), index))
            })
            .collect();
        indexes.sort_unstable();

        for (_, index) in indexes {
            let Some(surface) = self.windows[index].surface.clone() else {
                continue;
            };
            let cached = Self::layer_cached_state(&surface);
            let geometry = match arrangement.arrange(
                cached.size,
                cached.anchor,
                cached.margin,
                cached.exclusive_zone,
            ) {
                Ok(geometry) => geometry,
                Err(error) => {
                    tracing::warn!(
                        window = ?self.windows[index].id,
                        error = ?error,
                        "floor: layer surface has no valid output geometry"
                    );
                    continue;
                }
            };
            let changed = self.windows[index]
                .layer
                .as_ref()
                .and_then(|layer| layer.geometry)
                != Some(geometry.rect);
            let layer = match &self.windows[index].shell {
                Shell::Layer(layer) => layer.clone(),
                Shell::Xdg(_) | Shell::X11(_) | Shell::InputMethod(_) | Shell::DndIcon(_) => {
                    continue;
                }
            };
            layer.with_pending_state(|state| state.size = Some(geometry.rect.size));
            if layer.has_pending_changes() {
                layer.send_pending_configure();
            }
            if let Some(metadata) = self.windows[index].layer.as_mut() {
                metadata.geometry = Some(geometry.rect);
            }
            self.windows[index].position = (geometry.rect.loc.x, geometry.rect.loc.y);
            if changed && self.windows[index].mapped {
                self.tell_layer(index);
            }
        }
        self.update_keyboard_focus();
    }

    /// Tell Live the current placement of a mapped layer surface. Content
    /// ownership remains in the ordinary per-window generation ledger.
    pub(super) fn tell_layer(&mut self, index: usize) {
        let Some(metadata) = self.windows[index].layer.as_ref() else {
            return;
        };
        let Some(rect) = metadata.geometry else {
            return;
        };
        let kind = match metadata.layer {
            WlrLayer::Background => LayerSurfaceKind::Background,
            WlrLayer::Bottom => LayerSurfaceKind::Bottom,
            WlrLayer::Top => LayerSurfaceKind::Top,
            WlrLayer::Overlay => LayerSurfaceKind::Overlay,
        };
        let id = self.windows[index].id;
        let client = self.windows[index].client;
        tracing::trace!(
            window = ?id,
            client = ?client,
            namespace = %metadata.namespace,
            ?kind,
            rect = ?rect,
            "floor: layer surface placement"
        );
        self.out.send(FromFloor::Layer {
            window: id,
            client,
            layer: kind,
            x: rect.loc.x,
            y: rect.loc.y,
            size: (rect.size.w as u32, rect.size.h as u32),
        });
    }

    /// Re-admit a layer before mapping its next buffer. The surface must be
    /// included in the transaction while still unmapped so its geometry is
    /// current when the first `FromFloor::Layer` message is emitted.
    fn activate_layer(&mut self, index: usize) {
        if self.windows[index].layer.is_none() {
            return;
        }
        if let Some(layer) = self.windows[index].layer.as_mut() {
            layer.active = true;
        }
        self.arrange_layers();
    }

    /// Window `index` has its first content, `size` logical pixels: it is
    /// open, and on the output from now until it has none (`unmap`, or its
    /// role destroyed). A surface with no content is on no output: a client
    /// told otherwise takes it for a change of a size it does not have yet.
    pub(super) fn map_window(&mut self, index: usize, size: (u32, u32)) {
        self.activate_layer(index);
        let window = &mut self.windows[index];
        window.mapped = true;
        if let Some(surface) = window.surface.as_ref() {
            self.output.enter(surface);
        }
        self.tell_opened(index, size);
    }

    /// Window `index` is gone, its role or its X11 window destroyed or the
    /// surface dismissed. Live can no longer take the keyboard from it, so
    /// it wants it no more; the caller reconciles the focus.
    pub(super) fn remove_window(&mut self, index: usize) -> Window {
        self.close_window(index);
        let window = self.windows.remove(index);
        if self.desired_keyboard_focus == Some(window.id) {
            self.desired_keyboard_focus = None;
        }
        window
    }

    /// Window `index` shows nothing any more: its buffers go back to its
    /// client, nothing is kept by its number, and Live is told it closed if
    /// it was open.
    pub(super) fn close_window(&mut self, index: usize) {
        let window = &mut self.windows[index];
        let id = window.id;
        let (told, unsent) = window.unmap();
        self.give_back_unsent(unsent);
        self.leave_output(&self.windows[index]);
        self.forget_surface_frame_state(id);
        if told {
            self.out.send(FromFloor::Closed(id));
        }
    }

    /// `window` shows nothing any more: neither it nor its menus, whose
    /// content goes with it, are on the output.
    pub(super) fn leave_output(&self, window: &Window) {
        let menus = window.popups.iter().map(|popup| popup.surface.wl_surface());
        for surface in window.surface.iter().chain(menus) {
            self.output.leave(surface);
        }
    }

    /// Tell Live window `index` is open at `size`, then what it asked
    /// for before (fullscreen). An overlay is told as one.
    fn tell_opened(&mut self, index: usize, size: (u32, u32)) {
        if self.windows[index].layer.is_some() {
            self.tell_layer(index);
            self.update_keyboard_focus();
            return;
        }
        if self.windows[index].overlay {
            return match &self.windows[index].shell {
                Shell::InputMethod(_) => self.tell_input_method_popup(index, size),
                Shell::DndIcon(_) => self.tell_dnd_icon(index, size),
                Shell::Xdg(_) | Shell::X11(_) | Shell::Layer(_) => self.tell_overlay(index, size),
            };
        }
        if let Some(opened) = self.opened(index, size) {
            self.out.send(opened);
        }
        self.sync_content_kind(index);
        let w = &mut self.windows[index];
        if w.wants_fullscreen.take() == Some(true) {
            w.force = true;
            self.out.send(FromFloor::Fullscreen {
                window: w.id,
                fullscreen: true,
            });
        }
    }

    /// Window `surface` asks to be fullscreen or not: Live is told (it
    /// answers with a configure, which goes even if nothing changed); a
    /// window not mapped yet tells it once it is.
    pub(super) fn ask_fullscreen(&mut self, shell: &Shell, fullscreen: bool) {
        let Some(w) = self.windows.iter_mut().find(|w| match (&w.shell, shell) {
            (Shell::Xdg(a), Shell::Xdg(b)) => a == b,
            (Shell::X11(a), Shell::X11(b)) => a == b,
            (Shell::Layer(a), Shell::Layer(b)) => a == b,
            (Shell::InputMethod(a), Shell::InputMethod(b)) => a == b,
            (Shell::DndIcon(a), Shell::DndIcon(b)) => a == b,
            _ => false,
        }) else {
            return;
        };
        if w.overlay {
            return;
        }
        if !w.mapped {
            w.wants_fullscreen = Some(fullscreen);
            return;
        }
        w.force = true;
        self.out.send(FromFloor::Fullscreen {
            window: w.id,
            fullscreen,
        });
    }

    pub(super) fn opened(&self, index: usize, size: (u32, u32)) -> Option<FromFloor> {
        let w = &self.windows[index];
        let toplevel = match &w.shell {
            Shell::Xdg(t) => t,
            Shell::X11(x) => {
                return Some(opened_x11(w.id, w.client, x, size, self.x11_new_app(index)));
            }
            Shell::Layer(_) | Shell::InputMethod(_) | Shell::DndIcon(_) => return None,
        };
        let surface = toplevel.wl_surface();
        let (title, app_id, min, max) = with_states(surface, |states| {
            let (title, app_id) = states
                .data_map
                .get::<XdgToplevelSurfaceData>()
                .and_then(|d| d.lock().ok())
                .map(|d| (d.title.clone(), d.app_id.clone()))
                .unwrap_or_default();
            let mut cached = states.cached_state.get::<SurfaceCachedState>();
            let current = cached.current();
            let size = |s: smithay::utils::Size<i32, smithay::utils::Logical>| {
                (s.w.max(0).unsigned_abs(), s.h.max(0).unsigned_abs())
            };
            (
                title,
                app_id,
                size(current.min_size),
                size(current.max_size),
            )
        });
        Some(FromFloor::Opened {
            window: w.id,
            client: w.client,
            title: title.unwrap_or_default(),
            app_id: app_id.unwrap_or_default(),
            size,
            min,
            max,
            // A Wayland client's first window is the desktop's to tell.
            new_app: false,
        })
    }

    pub(super) fn toplevel_text(&self, surface: &ToplevelSurface, title: bool) -> String {
        with_states(surface.wl_surface(), |states| {
            states
                .data_map
                .get::<XdgToplevelSurfaceData>()
                .and_then(|d| d.lock().ok())
                .and_then(|d| {
                    if title {
                        d.title.clone()
                    } else {
                        d.app_id.clone()
                    }
                })
                .unwrap_or_default()
        })
    }

    pub(super) fn set_server_side(toplevel: &ToplevelSurface) {
        toplevel.with_pending_state(|s| s.decoration_mode = Some(DecorationMode::ServerSide));
        if toplevel.is_initial_configure_sent() {
            toplevel.send_pending_configure();
        }
    }
}

impl WlrLayerShellHandler for ServerState {
    fn shell_state(&mut self) -> &mut WlrLayerShellState {
        &mut self.layer_shell
    }

    fn new_layer_surface(
        &mut self,
        surface: WlrLayerSurface,
        _output: Option<WlOutput>,
        layer: WlrLayer,
        namespace: String,
    ) {
        let Some(client) = self.client_key(surface.wl_surface()) else {
            surface.send_close();
            return;
        };
        let id = WindowId(self.next_window);
        self.next_window = self.next_window.saturating_add(1).max(1);
        self.send_scale(surface.wl_surface());
        tracing::debug!(
            window = ?id,
            ?client,
            ?layer,
            namespace = %namespace,
            "floor: layer surface created"
        );
        self.windows
            .push(Window::new_layer(id, client, surface, layer, namespace));
    }

    fn new_popup(&mut self, parent: WlrLayerSurface, popup: PopupSurface) {
        let Some(index) = self
            .windows
            .iter()
            .position(|window| window.is(parent.wl_surface()))
        else {
            tracing::warn!("floor: layer popup parent is not managed");
            popup.send_popup_done();
            return;
        };
        let Some(positioner) = Self::popup_positioner(&popup) else {
            tracing::warn!("floor: layer popup has no positioner state");
            popup.send_popup_done();
            return;
        };
        let _ = self.track_popup(index, popup, positioner);
    }

    fn ack_configure(
        &mut self,
        _surface: WlSurface,
        _configure: smithay::wayland::shell::wlr_layer::LayerSurfaceConfigure,
    ) {
    }

    fn layer_destroyed(&mut self, surface: WlrLayerSurface) {
        let Some(index) = self.windows.iter().position(|window| match &window.shell {
            Shell::Layer(candidate) => candidate == &surface,
            Shell::Xdg(_) | Shell::X11(_) | Shell::InputMethod(_) | Shell::DndIcon(_) => false,
        }) else {
            return;
        };
        self.remove_window(index);
        self.arrange_layers();
        self.update_constraint();
    }
}

impl XdgShellHandler for ServerState {
    fn xdg_shell_state(&mut self) -> &mut XdgShellState {
        &mut self.xdg_shell
    }

    fn new_toplevel(&mut self, surface: ToplevelSurface) {
        let Some(client) = self.client_key(surface.wl_surface()) else {
            return;
        };
        surface.with_pending_state(|s| s.decoration_mode = Some(DecorationMode::ServerSide));
        let id = WindowId(self.next_window);
        self.next_window += 1;
        // Its scale from the start, for a client that asks for the exact one
        // to draw its first picture at; on the output once it has that
        // picture (`map_window`).
        self.send_scale(surface.wl_surface());
        self.windows
            .push(Window::new(id, client, Shell::Xdg(surface)));
    }

    fn ack_configure(&mut self, surface: WlSurface, configure: Configure) {
        if let Configure::Toplevel(c) = configure
            && let Some(w) = self.windows.iter_mut().find(|w| w.is(&surface))
        {
            w.acked = Some(c.serial);
        }
    }

    fn new_popup(&mut self, surface: PopupSurface, positioner: PositionerState) {
        let Some(parent) = surface.get_parent_surface() else {
            tracing::warn!("floor server: popup without a parent was dismissed");
            surface.send_popup_done();
            return;
        };
        let Some(root) = root_of(&parent) else {
            tracing::warn!(
                limit = MAX_SURFACE_TREE_NODES,
                "floor: dismissing popup with an over-deep parent chain"
            );
            surface.send_popup_done();
            return;
        };
        // The parent is a window or one of its popups (a submenu).
        let Some(index) = self.index_of_tree(&root) else {
            tracing::warn!("floor server: popup parent is not a managed window");
            surface.send_popup_done();
            return;
        };
        let _ = self.track_popup(index, surface, positioner);
    }

    fn grab(&mut self, surface: PopupSurface, _seat: WlSeat, serial: Serial) {
        let popup_surface = surface.wl_surface().clone();
        let tracked = self
            .windows
            .iter()
            .any(|window| window.popups.iter().any(|popup| popup.surface == surface));
        let client = self.client_key(&popup_surface);
        let valid_serial = self
            .last_pointer_press
            .is_some_and(|(last, owner)| last == serial && Some(owner) == client);
        // xdg-shell takes a grab only before the popup's initial commit;
        // refused here with popup_done, a later one never reaches the popup
        // manager, which would end the client with a protocol error.
        let committed = self.windows.iter().any(|window| {
            window
                .popups
                .iter()
                .any(|popup| popup.surface == surface && popup.committed)
        });
        // The keyboard stays with the popup's toplevel (a submenu's too).
        let root_focus =
            self.window_of(&popup_surface)
                .and_then(|index| match &self.windows[index].shell {
                    Shell::Xdg(toplevel) => Some(Focus::Surface(toplevel.wl_surface().clone())),
                    Shell::X11(x11) => Some(Focus::X11(x11.clone())),
                    Shell::Layer(layer)
                        if Self::layer_cached_state(layer.wl_surface()).keyboard_interactivity
                            != KeyboardInteractivity::None =>
                    {
                        Some(Focus::Surface(layer.wl_surface().clone()))
                    }
                    Shell::Layer(_) => None,
                    Shell::InputMethod(_) | Shell::DndIcon(_) => None,
                });
        let grab = if tracked && valid_serial && !committed {
            root_focus.and_then(|root_focus| {
                match self.popup_manager.grab_popup::<ServerState>(
                    root_focus,
                    PopupKind::Xdg(surface.clone()),
                    &self.seat,
                    serial,
                ) {
                    Ok(grab) => Some(grab),
                    Err(error) => {
                        tracing::warn!(error = ?error, "floor server: popup manager rejected grab");
                        None
                    }
                }
            })
        } else {
            None
        };
        if let Some(grab) = grab {
            // The pointer may be over another client by now, which the grab
            // keeps it from once it hears where the pointer is.
            self.pointer_place = None;
            if let Some(pointer) = self.seat.get_pointer() {
                pointer.set_grab(
                    self,
                    PopupPointerGrab::new(&grab),
                    serial,
                    PointerGrabFocus::Keep,
                );
            }
            if let Some(keyboard) = self.seat.get_keyboard() {
                keyboard.set_grab(self, PopupKeyboardGrab::new(&grab), serial);
            }
            self.popup_grab = Some(grab);
            tracing::debug!(serial = ?serial, "floor server: popup grab accepted");
        } else {
            tracing::warn!(
                serial = ?serial,
                tracked,
                valid_serial,
                committed,
                "floor server: rejected invalid popup grab"
            );
            surface.send_popup_done();
        }
    }

    fn fullscreen_request(&mut self, surface: ToplevelSurface, _output: Option<WlOutput>) {
        self.ask_fullscreen(&Shell::Xdg(surface), true);
    }

    fn unfullscreen_request(&mut self, surface: ToplevelSurface) {
        self.ask_fullscreen(&Shell::Xdg(surface), false);
    }

    fn reposition_request(
        &mut self,
        surface: PopupSurface,
        positioner: PositionerState,
        token: u32,
    ) {
        for window_index in 0..self.windows.len() {
            let Some(popup_index) = self.windows[window_index]
                .popups
                .iter()
                .position(|popup| popup.surface == surface)
            else {
                continue;
            };
            let Some(parent) = surface.get_parent_surface() else {
                tracing::warn!("floor server: popup reposition lost its parent");
                surface.send_popup_done();
                return;
            };
            let Some(geometry) = self.popup_geometry(window_index, &parent, positioner) else {
                tracing::warn!("floor server: rejected overflowing popup reposition");
                return;
            };
            let window_id = self.windows[window_index].id;
            surface.with_pending_state(|state| {
                state.geometry = geometry;
                state.positioner = positioner;
            });
            if let Some(popup) = self.windows[window_index].popups.get_mut(popup_index) {
                popup.positioner = positioner;
                popup.relative = (geometry.loc.x, geometry.loc.y);
                popup.size = (geometry.size.w, geometry.size.h);
                popup.surface.send_repositioned(token);
            }
            self.recompute_popup_offsets(window_index);
            self.pending_surface_frames.insert(window_id);
            return;
        }
        surface.send_popup_done();
    }

    fn popup_destroyed(&mut self, surface: PopupSurface) {
        self.remove_popup(surface.wl_surface());
        self.settle_popup_grab();
    }

    fn toplevel_destroyed(&mut self, surface: ToplevelSurface) {
        if let Some(i) = self
            .windows
            .iter()
            .position(|w| w.toplevel() == Some(&surface))
        {
            let window = &self.windows[i];
            let grabbed_surface = self
                .popup_grab
                .as_ref()
                .and_then(|grab| grab.current_grab())
                .and_then(|focus| focus.wl_surface().map(|surface| surface.into_owned()));
            if grabbed_surface.as_ref().is_some_and(|grabbed| {
                window
                    .surface
                    .as_ref()
                    .is_some_and(|surface| surface == grabbed)
                    || window
                        .popups
                        .iter()
                        .any(|popup| popup.surface.wl_surface() == grabbed)
            }) {
                self.dismiss_popup_grab();
            }
            self.remove_window(i);
        }
        self.update_keyboard_focus();
        self.update_constraint();
    }

    fn title_changed(&mut self, surface: ToplevelSurface) {
        let title = self.toplevel_text(&surface, true);
        if let Some(w) = self
            .windows
            .iter()
            .find(|w| w.toplevel() == Some(&surface) && w.mapped)
        {
            self.out.send(FromFloor::Retitled {
                window: w.id,
                title,
            });
        }
    }

    fn app_id_changed(&mut self, surface: ToplevelSurface) {
        let app_id = self.toplevel_text(&surface, false);
        if let Some(w) = self
            .windows
            .iter()
            .find(|w| w.toplevel() == Some(&surface) && w.mapped)
        {
            self.out.send(FromFloor::AppId {
                window: w.id,
                app_id,
            });
        }
    }
}
