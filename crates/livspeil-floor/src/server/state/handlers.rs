// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The remaining protocol handlers.

use super::*;

impl SeatHandler for ServerState {
    type KeyboardFocus = Focus;
    type PointerFocus = WlSurface;
    type TouchFocus = WlSurface;

    fn seat_state(&mut self) -> &mut SeatState<Self> {
        &mut self.seat_state
    }

    /// The clipboard and the primary selection follow the keyboard: only
    /// the focused client is offered them (and only it may set them,
    /// which Smithay checks).
    fn focus_changed(&mut self, seat: &Seat<Self>, focused: Option<&Focus>) {
        let client = focused
            .and_then(WaylandFocus::wl_surface)
            .and_then(|s| self.dh.get_client(s.id()).ok());
        set_data_device_focus(&self.dh, seat, client.clone());
        set_primary_focus(&self.dh, seat, client);
    }

    fn cursor_image(&mut self, _seat: &Seat<Self>, _image: CursorImageStatus) {
        // Live's own cursor shows; client cursors are not drawn yet.
    }
}

impl InputMethodHandler for ServerState {
    fn new_popup(&mut self, popup: InputMethodPopupSurface) {
        self.dismiss_input_method_popup(&popup);
        let Some(client) = self.client_key(popup.wl_surface()) else {
            tracing::warn!("floor: input-method popup has no known client");
            return;
        };
        let Some(position) = self.input_method_popup_position(&popup) else {
            tracing::warn!("floor: input-method popup has no valid focused parent");
            return;
        };
        let id = WindowId(self.next_window);
        self.next_window = self.next_window.saturating_add(1).max(1);
        self.output.enter(popup.wl_surface());
        self.send_scale(popup.wl_surface());
        let mut window = Window::new_input_method(id, client, popup);
        window.position = position;
        self.windows.push(window);
        tracing::debug!(?id, ?client, "floor: input-method popup admitted");
    }

    fn dismiss_popup(&mut self, popup: InputMethodPopupSurface) {
        self.dismiss_input_method_popup(&popup);
    }

    fn popup_repositioned(&mut self, popup: InputMethodPopupSurface) {
        let Some(position) = self.input_method_popup_position(&popup) else {
            tracing::warn!("floor: input-method popup reposition rejected");
            return;
        };
        let Some(index) = self.windows.iter().position(
            |window| matches!(&window.shell, Shell::InputMethod(candidate) if candidate == &popup),
        ) else {
            return;
        };
        self.windows[index].position = position;
        if self.windows[index].mapped {
            self.tell_input_method_popup(index, (1, 1));
        }
    }

    fn parent_geometry(&self, parent: &WlSurface) -> Rectangle<i32, Logical> {
        let origin = self.surface_output_origin(parent).unwrap_or_default();
        Rectangle::new(origin.into(), (1, 1).into())
    }
}

impl SelectionHandler for ServerState {
    type SelectionUserData = ();
}

impl DataDeviceHandler for ServerState {
    fn data_device_state(&self) -> &DataDeviceState {
        &self.data_device
    }
}

impl ClientDndGrabHandler for ServerState {
    fn started(
        &mut self,
        source: Option<WlDataSource>,
        icon: Option<WlSurface>,
        _seat: Seat<Self>,
    ) {
        // Do not log the source's MIME payload or the icon surface contents.
        // These fields are enough to correlate a failed cross-client drag
        // without leaking clipboard-like data into the compositor journal.
        tracing::debug!(
            has_source = source.is_some(),
            has_icon = icon.is_some(),
            "wayland: client drag started"
        );
        self.start_dnd_icon(source, icon);
    }

    fn dropped(&mut self, target: Option<WlSurface>, validated: bool, _seat: Seat<Self>) {
        tracing::debug!(
            target = ?target.as_ref().map(Resource::id),
            validated,
            "wayland: client drag finished"
        );
        self.finish_dnd();
    }
}

impl ServerDndGrabHandler for ServerState {
    fn accept(&mut self, mime_type: Option<String>, _seat: Seat<Self>) {
        tracing::debug!(
            mime_type = %mime_type
                .as_deref()
                .map(bounded_dnd_mime)
                .unwrap_or_else(|| "<none>".to_owned()),
            "wayland: drag target accepted MIME type"
        );
    }

    fn action(
        &mut self,
        action: smithay::reexports::wayland_server::protocol::wl_data_device_manager::DndAction,
        _seat: Seat<Self>,
    ) {
        tracing::debug!(action = ?action, "wayland: drag target selected action");
    }

    fn dropped(&mut self, _seat: Seat<Self>) {
        tracing::debug!("wayland: server drag dropped");
    }

    fn cancelled(&mut self, _seat: Seat<Self>) {
        tracing::debug!("wayland: server drag cancelled");
    }

    fn send(&mut self, mime_type: String, _fd: OwnedFd, _seat: Seat<Self>) {
        tracing::debug!(mime_type = %bounded_dnd_mime(&mime_type), "wayland: drag data requested");
    }

    fn finished(&mut self, _seat: Seat<Self>) {
        tracing::debug!("wayland: server drag finished");
    }
}

impl PrimarySelectionHandler for ServerState {
    fn primary_selection_state(&self) -> &PrimarySelectionState {
        &self.primary_selection
    }
}

impl OutputHandler for ServerState {}

impl FractionalScaleHandler for ServerState {
    fn new_fractional_scale(&mut self, surface: WlSurface) {
        let scale = self.scale;
        with_states(&surface, |states| {
            with_fractional_scale(states, |fs| fs.set_preferred_scale(scale));
        });
    }
}

impl BufferHandler for ServerState {
    fn buffer_destroyed(&mut self, buffer: &WlBuffer) {
        if let Some(id) = self.gpu_ids.remove(&buffer.id()) {
            // No commit will name it again: its client may have its
            // memory back (what Live made of it stays its own).
            if let Some(g) = self.gpu.remove(&id) {
                let GpuState {
                    client,
                    bytes,
                    held,
                    ..
                } = g;
                for h in held {
                    signal(h.release);
                }
                self.gpu_budget.release(client, bytes);
            }
            self.gpu_sent.remove(&id);
            self.out.send(FromFloor::Forget(id));
        }
    }
}

impl DmabufHandler for ServerState {
    fn dmabuf_state(&mut self) -> &mut DmabufState {
        &mut self.dmabuf
    }

    fn dmabuf_imported(
        &mut self,
        _global: &DmabufGlobal,
        dmabuf: Dmabuf,
        notifier: ImportNotifier,
    ) {
        // One plane, in a layout Live said it imports, within the size
        // limit: anything else is refused here, before the client draws
        // into it. Commit paths use the same predicate so a rejected object
        // cannot enter the GPU ownership ledger through a later callback.
        if self.accepts_dmabuf(&dmabuf) {
            let _ = notifier.successful::<ServerState>();
        } else {
            notifier.failed();
        }
    }
}

impl DrmSyncobjHandler for ServerState {
    fn drm_syncobj_state(&mut self) -> Option<&mut DrmSyncobjState> {
        self.syncobj.as_mut().map(|s| &mut s.state)
    }
}

impl Dispatch<WpLinuxDrmSyncobjManagerV1, ()> for ServerState {
    fn request(
        state: &mut Self,
        client: &Client,
        resource: &WpLinuxDrmSyncobjManagerV1,
        request: wp_linux_drm_syncobj_manager_v1::Request,
        data: &(),
        dh: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        if matches!(
            request,
            wp_linux_drm_syncobj_manager_v1::Request::ImportTimeline { .. }
        ) && let Some(syncobj) = state.syncobj.as_mut()
        {
            // Which clients use explicit sync (the seat's evidence for
            // A48): the first import of each, by its process.
            if syncobj.users.insert(client.id()) {
                // XWayland's socket pair reports the Floor's process.
                let xwayland = client
                    .get_data::<smithay::xwayland::XWaylandClientData>()
                    .is_some();
                tracing::info!(
                    xwayland,
                    pid = client.get_credentials(dh).map(|c| c.pid).unwrap_or(0),
                    "floor server: a client uses explicit sync"
                );
            }
            syncobj.imports += 1;
            syncobj.any = true;
            if syncobj.imports >= REOPEN_IMPORTS {
                syncobj.due = true;
            }
        }
        <DrmSyncobjState as Dispatch<WpLinuxDrmSyncobjManagerV1, (), Self>>::request(
            state, client, resource, request, data, dh, data_init,
        );
    }
}

impl PointerConstraintsHandler for ServerState {
    fn new_constraint(&mut self, _surface: &WlSurface, _pointer: &PointerHandle<Self>) {
        // It may hold the pointer already.
        self.update_constraint();
    }

    fn cursor_position_hint(
        &mut self,
        _surface: &WlSurface,
        _pointer: &PointerHandle<Self>,
        _location: smithay::utils::Point<f64, smithay::utils::Logical>,
    ) {
        // Live's pointer is not moved to the hint when a lock ends.
    }
}

impl XdgDecorationHandler for ServerState {
    fn new_decoration(&mut self, toplevel: ToplevelSurface) {
        Self::set_server_side(&toplevel);
    }

    fn request_mode(&mut self, toplevel: ToplevelSurface, _mode: DecorationMode) {
        // Live draws every frame (D58): always server side.
        Self::set_server_side(&toplevel);
    }

    fn unset_mode(&mut self, toplevel: ToplevelSurface) {
        Self::set_server_side(&toplevel);
    }
}

impl XdgActivationHandler for ServerState {
    fn activation_state(&mut self) -> &mut XdgActivationState {
        &mut self.activation
    }

    fn request_activation(
        &mut self,
        _token: XdgActivationToken,
        _data: XdgActivationTokenData,
        surface: WlSurface,
    ) {
        // A window never takes the focus by itself: it asks for attention.
        if let Some(index) = self.window_of(&surface)
            && self.windows[index].mapped
        {
            self.out.send(FromFloor::Attention(self.windows[index].id));
        }
    }
}

#[cfg(test)]
mod dnd_logging_tests {
    use super::{MAX_DND_MIME_BYTES, bounded_dnd_mime};

    #[test]
    fn dnd_mime_diagnostics_are_bounded_at_utf8_boundaries() {
        let mime = "界".repeat(MAX_DND_MIME_BYTES);
        let bounded = bounded_dnd_mime(&mime);

        assert!(bounded.len() <= MAX_DND_MIME_BYTES);
        assert!(bounded.ends_with('…'));
        assert!(bounded.is_char_boundary(bounded.len()));
    }

    #[test]
    fn short_dnd_mime_diagnostics_are_preserved() {
        assert_eq!(
            bounded_dnd_mime("text/plain;charset=utf-8"),
            "text/plain;charset=utf-8"
        );
    }
}
