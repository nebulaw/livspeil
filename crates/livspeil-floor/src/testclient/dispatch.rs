// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! What the fixture is told: its protocol objects' events and the
//! toolkit handlers.

#[allow(clippy::wildcard_imports)]
use super::*;

impl CompositorHandler for TestClient {
    fn scale_factor_changed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        scale: i32,
    ) {
        self.scale_told = scale;
    }
    fn transform_changed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: wl_output::Transform,
    ) {
    }
    fn frame(
        &mut self,
        _: &Connection,
        qh: &QueueHandle<Self>,
        surface: &wl_surface::WlSurface,
        _: u32,
    ) {
        self.frames_done += 1;
        // A popup waiting for its callback draws now.
        if let Some(popup) = self.popup.clone()
            && popup.wl_surface() == surface
            && let Some(size) = self.popup_waiting.take()
        {
            self.draw_popup(qh, &popup, size);
        }
        // Redraw only on request so an idle fixture does not spin.
        if self.redraw {
            self.redraw = false;
            self.draw(qh);
        }
    }
    fn surface_enter(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        surface: &wl_surface::WlSurface,
        _: &wl_output::WlOutput,
    ) {
        self.told_output(surface, true);
    }
    fn surface_leave(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        surface: &wl_surface::WlSurface,
        _: &wl_output::WlOutput,
    ) {
        self.told_output(surface, false);
    }
}

impl OutputHandler for TestClient {
    fn output_state(&mut self) -> &mut OutputState {
        &mut self.output_state
    }
    fn new_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
    fn update_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
    fn output_destroyed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
}

impl ShmHandler for TestClient {
    fn shm_state(&mut self) -> &mut Shm {
        &mut self.shm
    }
}

impl WindowHandler for TestClient {
    fn request_close(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &Window) {
        self.closed = true;
    }

    fn configure(
        &mut self,
        _: &Connection,
        qh: &QueueHandle<Self>,
        _: &Window,
        configure: WindowConfigure,
        _serial: u32,
    ) {
        self.decoration_mode = Some(configure.decoration_mode);
        self.configures += 1;
        self.state = Some(configure.state);
        self.asked = (
            configure.new_size.0.map(|v| v.get()),
            configure.new_size.1.map(|v| v.get()),
        );
        self.history.push((
            self.asked.0,
            self.asked.1,
            configure
                .state
                .contains(smithay_client_toolkit::reexports::csd_frame::WindowState::RESIZING),
        ));
        self.size = (
            configure
                .new_size
                .0
                .map_or(self.cfg.size.0, |v| v.get())
                .max(self.smallest.0),
            configure
                .new_size
                .1
                .map_or(self.cfg.size.1, |v| v.get())
                .max(self.smallest.1),
        );
        if !self.configured {
            self.configured = true;
            self.draw(qh);
        } else if self.eager && self.frames_done >= self.frames_drawn {
            // No frame of ours is waiting for its callback: draw now, as
            // toolkits do, instead of waiting for a callback that will not
            // come.
            self.draw(qh);
        } else {
            self.redraw = true;
        }
    }
}

impl Dispatch<wl_seat::WlSeat, ()> for TestClient {
    fn event(
        state: &mut Self,
        seat: &wl_seat::WlSeat,
        event: wl_seat::Event,
        _: &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        if let wl_seat::Event::Capabilities {
            capabilities: WEnum::Value(caps),
        } = event
        {
            if caps.contains(wl_seat::Capability::Keyboard) {
                seat.get_keyboard(qh, ());
            }
            if caps.contains(wl_seat::Capability::Pointer) && state.pointer.is_none() {
                state.pointer = Some(seat.get_pointer(qh, ()));
            }
        }
    }
}

impl Dispatch<zwp_text_input_manager_v3::ZwpTextInputManagerV3, ()> for TestClient {
    fn event(
        _: &mut Self,
        _: &zwp_text_input_manager_v3::ZwpTextInputManagerV3,
        _: zwp_text_input_manager_v3::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<zwp_text_input_v3::ZwpTextInputV3, ()> for TestClient {
    fn event(
        state: &mut Self,
        _: &zwp_text_input_v3::ZwpTextInputV3,
        event: zwp_text_input_v3::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            zwp_text_input_v3::Event::Enter { .. } => {
                state.text_input_enters = state.text_input_enters.saturating_add(1);
            }
            zwp_text_input_v3::Event::Leave { .. } => {
                state.text_input_leaves = state.text_input_leaves.saturating_add(1);
            }
            zwp_text_input_v3::Event::Done { serial } => state.text_input_done.push(serial),
            _ => {}
        }
    }
}

impl Dispatch<wl_keyboard::WlKeyboard, ()> for TestClient {
    fn event(
        state: &mut Self,
        _: &wl_keyboard::WlKeyboard,
        event: wl_keyboard::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            wl_keyboard::Event::Enter {
                serial,
                surface,
                keys,
            } => {
                state.keyboard_focus = true;
                state.keyboard_enters += 1;
                let (keys, _) = keys.as_chunks();
                state.keys_at_enter = keys.iter().map(|&key| u32::from_ne_bytes(key)).collect();
                state.keyboard_surface = Some(surface.id());
                state.serial = serial;
                let menu = state.is_menu(&surface);
                state.heard.push(Heard::KeyboardEnter { menu });
            }
            wl_keyboard::Event::Leave { .. } => {
                state.keyboard_focus = false;
                state.keyboard_surface = None;
                state.heard.push(Heard::KeyboardLeave);
            }
            wl_keyboard::Event::Key {
                key,
                state: WEnum::Value(s),
                serial,
                ..
            } => {
                state.serial = serial;
                if s == wl_keyboard::KeyState::Pressed {
                    state.key_serial = serial;
                }
                state.keys.push((key, s == wl_keyboard::KeyState::Pressed));
                state.key_mods.push(state.mods_depressed);
                state.heard.push(Heard::Key(key));
            }
            wl_keyboard::Event::Modifiers { mods_depressed, .. } => {
                state.mods_depressed = mods_depressed;
            }
            _ => {}
        }
    }
}

impl Dispatch<wl_pointer::WlPointer, ()> for TestClient {
    fn event(
        state: &mut Self,
        _: &wl_pointer::WlPointer,
        event: wl_pointer::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            wl_pointer::Event::Enter {
                surface,
                surface_x,
                surface_y,
                ..
            } => {
                state.pointer_focus = true;
                state.pointer_surface = Some(surface.id());
                state.pointer_on_popup = state.is_menu(&surface);
                state.pointer_at = (surface_x, surface_y);
                state.heard.push(Heard::Enter {
                    menu: state.pointer_on_popup,
                    at: state.pointer_at,
                });
            }
            wl_pointer::Event::Leave { .. } => {
                state.pointer_focus = false;
                state.pointer_on_popup = false;
                state.pointer_surface = None;
                state.heard.push(Heard::Leave);
            }
            wl_pointer::Event::Motion {
                surface_x,
                surface_y,
                ..
            } => {
                state.pointer_at = (surface_x, surface_y);
                state.motions += 1;
                state.heard.push(Heard::Motion(state.pointer_at));
            }
            wl_pointer::Event::Button {
                button,
                state: WEnum::Value(s),
                serial,
                ..
            } => {
                state.pointer_serial = serial;
                state
                    .buttons
                    .push((button, s == wl_pointer::ButtonState::Pressed));
                state.button_mods.push(state.mods_depressed);
                state.heard.push(Heard::Button {
                    button,
                    pressed: s == wl_pointer::ButtonState::Pressed,
                    at: state.pointer_at,
                });
            }
            wl_pointer::Event::Axis {
                axis: WEnum::Value(wl_pointer::Axis::VerticalScroll),
                value,
                ..
            } => {
                state.scrolled += value;
                state.heard.push(Heard::Wheel(value));
            }
            wl_pointer::Event::Frame => state.pointer_frames += 1,
            _ => {}
        }
    }
}

impl Dispatch<wl_shm_pool::WlShmPool, Raw> for TestClient {
    fn event(
        _: &mut Self,
        _: &wl_shm_pool::WlShmPool,
        _: wl_shm_pool::Event,
        _: &Raw,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_buffer::WlBuffer, Raw> for TestClient {
    fn event(
        state: &mut Self,
        buffer: &wl_buffer::WlBuffer,
        event: wl_buffer::Event,
        _: &Raw,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_buffer::Event::Release = event {
            state.released.push(wayland_client::Proxy::id(buffer));
        }
    }
}

impl Dispatch<zwp_linux_dmabuf_v1::ZwpLinuxDmabufV1, ()> for TestClient {
    fn event(
        _: &mut Self,
        _: &zwp_linux_dmabuf_v1::ZwpLinuxDmabufV1,
        _: zwp_linux_dmabuf_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<zwp_linux_buffer_params_v1::ZwpLinuxBufferParamsV1, ()> for TestClient {
    fn event(
        _: &mut Self,
        _: &zwp_linux_buffer_params_v1::ZwpLinuxBufferParamsV1,
        _: zwp_linux_buffer_params_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wp_presentation::WpPresentation, ()> for TestClient {
    fn event(
        state: &mut Self,
        _: &wp_presentation::WpPresentation,
        event: wp_presentation::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wp_presentation::Event::ClockId { clk_id } = event {
            state.presentation_clock_id = Some(clk_id);
        }
    }
}

impl Dispatch<wp_presentation_feedback::WpPresentationFeedback, ()> for TestClient {
    fn event(
        state: &mut Self,
        _: &wp_presentation_feedback::WpPresentationFeedback,
        event: wp_presentation_feedback::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            wp_presentation_feedback::Event::Presented {
                tv_sec_hi,
                tv_sec_lo,
                tv_nsec,
                refresh,
                seq_hi,
                seq_lo,
                flags,
            } => {
                let flags = match flags {
                    WEnum::Value(flags) => flags.bits(),
                    WEnum::Unknown(flags) => flags,
                };
                state
                    .presentation_feedbacks
                    .push(PresentationFeedback::Presented {
                        time_seconds: (u64::from(tv_sec_hi) << 32) | u64::from(tv_sec_lo),
                        time_nanoseconds: tv_nsec,
                        refresh_nanoseconds: refresh,
                        sequence: (u64::from(seq_hi) << 32) | u64::from(seq_lo),
                        flags,
                    });
            }
            wp_presentation_feedback::Event::Discarded => state
                .presentation_feedbacks
                .push(PresentationFeedback::Discarded),
            wp_presentation_feedback::Event::SyncOutput { .. } => {}
            _ => {}
        }
    }
}

impl Dispatch<wp_linux_drm_syncobj_manager_v1::WpLinuxDrmSyncobjManagerV1, ()> for TestClient {
    fn event(
        _: &mut Self,
        _: &wp_linux_drm_syncobj_manager_v1::WpLinuxDrmSyncobjManagerV1,
        _: wp_linux_drm_syncobj_manager_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wp_linux_drm_syncobj_surface_v1::WpLinuxDrmSyncobjSurfaceV1, ()> for TestClient {
    fn event(
        _: &mut Self,
        _: &wp_linux_drm_syncobj_surface_v1::WpLinuxDrmSyncobjSurfaceV1,
        _: wp_linux_drm_syncobj_surface_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wp_linux_drm_syncobj_timeline_v1::WpLinuxDrmSyncobjTimelineV1, ()> for TestClient {
    fn event(
        _: &mut Self,
        _: &wp_linux_drm_syncobj_timeline_v1::WpLinuxDrmSyncobjTimelineV1,
        _: wp_linux_drm_syncobj_timeline_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wp_viewporter::WpViewporter, ()> for TestClient {
    fn event(
        _: &mut Self,
        _: &wp_viewporter::WpViewporter,
        _: wp_viewporter::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wp_viewport::WpViewport, ()> for TestClient {
    fn event(
        _: &mut Self,
        _: &wp_viewport::WpViewport,
        _: wp_viewport::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wp_content_type_manager_v1::WpContentTypeManagerV1, ()> for TestClient {
    fn event(
        _: &mut Self,
        _: &wp_content_type_manager_v1::WpContentTypeManagerV1,
        _: wp_content_type_manager_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wp_content_type_v1::WpContentTypeV1, ()> for TestClient {
    fn event(
        _: &mut Self,
        _: &wp_content_type_v1::WpContentTypeV1,
        _: wp_content_type_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wp_fifo_manager_v1::WpFifoManagerV1, ()> for TestClient {
    fn event(
        _: &mut Self,
        _: &wp_fifo_manager_v1::WpFifoManagerV1,
        _: wp_fifo_manager_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wp_fifo_v1::WpFifoV1, ()> for TestClient {
    fn event(
        _: &mut Self,
        _: &wp_fifo_v1::WpFifoV1,
        _: wp_fifo_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wp_fractional_scale_manager_v1::WpFractionalScaleManagerV1, ()> for TestClient {
    fn event(
        _: &mut Self,
        _: &wp_fractional_scale_manager_v1::WpFractionalScaleManagerV1,
        _: wp_fractional_scale_manager_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wp_fractional_scale_v1::WpFractionalScaleV1, ()> for TestClient {
    fn event(
        state: &mut Self,
        _: &wp_fractional_scale_v1::WpFractionalScaleV1,
        event: wp_fractional_scale_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wp_fractional_scale_v1::Event::PreferredScale { scale } = event {
            state.fraction_told = Some(scale);
        }
    }
}

impl Dispatch<wl_data_device_manager::WlDataDeviceManager, ()> for TestClient {
    fn event(
        _: &mut Self,
        _: &wl_data_device_manager::WlDataDeviceManager,
        _: wl_data_device_manager::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_data_device::WlDataDevice, ()> for TestClient {
    fn event(
        state: &mut Self,
        _: &wl_data_device::WlDataDevice,
        event: wl_data_device::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            wl_data_device::Event::Selection { id } => {
                state.selection = id.map(|offer| {
                    let mimes = wayland_client::Proxy::data::<Mimes>(&offer)
                        .map(Mimes::list)
                        .unwrap_or_default();
                    (offer, mimes)
                });
            }
            wl_data_device::Event::Enter { surface, x, y, .. } => {
                let menu = state.is_menu(&surface);
                state.heard.push(Heard::DragEnter { menu, at: (x, y) });
            }
            wl_data_device::Event::Motion { x, y, .. } => {
                state.heard.push(Heard::DragMotion((x, y)));
            }
            wl_data_device::Event::Leave => state.heard.push(Heard::DragLeave),
            wl_data_device::Event::Drop => state.heard.push(Heard::DragDropped),
            _ => {}
        }
    }

    wayland_client::event_created_child!(TestClient, wl_data_device::WlDataDevice, [
        wl_data_device::EVT_DATA_OFFER_OPCODE => (wl_data_offer::WlDataOffer, Mimes::default()),
    ]);
}

impl Dispatch<wl_data_offer::WlDataOffer, Mimes> for TestClient {
    fn event(
        _: &mut Self,
        _: &wl_data_offer::WlDataOffer,
        event: wl_data_offer::Event,
        mimes: &Mimes,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_data_offer::Event::Offer { mime_type } = event {
            mimes.push(mime_type);
        }
    }
}

impl Dispatch<wl_data_source::WlDataSource, Bytes> for TestClient {
    fn event(
        state: &mut Self,
        _: &wl_data_source::WlDataSource,
        event: wl_data_source::Event,
        bytes: &Bytes,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            wl_data_source::Event::Send { fd, .. } => give(bytes, fd),
            wl_data_source::Event::Cancelled => {
                state.cancelled += 1;
                state.heard.push(Heard::DragCancelled);
            }
            _ => {}
        }
    }
}

impl Dispatch<zwp_primary_selection_device_v1::ZwpPrimarySelectionDeviceV1, ()> for TestClient {
    fn event(
        state: &mut Self,
        _: &zwp_primary_selection_device_v1::ZwpPrimarySelectionDeviceV1,
        event: zwp_primary_selection_device_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let zwp_primary_selection_device_v1::Event::Selection { id } = event {
            state.primary = id.map(|offer| {
                let mimes = wayland_client::Proxy::data::<Mimes>(&offer)
                    .map(Mimes::list)
                    .unwrap_or_default();
                (offer, mimes)
            });
        }
    }

    wayland_client::event_created_child!(
        TestClient,
        zwp_primary_selection_device_v1::ZwpPrimarySelectionDeviceV1,
        [
            zwp_primary_selection_device_v1::EVT_DATA_OFFER_OPCODE => (
                zwp_primary_selection_offer_v1::ZwpPrimarySelectionOfferV1,
                Mimes::default()
            ),
        ]
    );
}

impl Dispatch<zwp_primary_selection_offer_v1::ZwpPrimarySelectionOfferV1, Mimes> for TestClient {
    fn event(
        _: &mut Self,
        _: &zwp_primary_selection_offer_v1::ZwpPrimarySelectionOfferV1,
        event: zwp_primary_selection_offer_v1::Event,
        mimes: &Mimes,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let zwp_primary_selection_offer_v1::Event::Offer { mime_type } = event {
            mimes.push(mime_type);
        }
    }
}

impl Dispatch<zwp_primary_selection_source_v1::ZwpPrimarySelectionSourceV1, Bytes> for TestClient {
    fn event(
        state: &mut Self,
        _: &zwp_primary_selection_source_v1::ZwpPrimarySelectionSourceV1,
        event: zwp_primary_selection_source_v1::Event,
        bytes: &Bytes,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            zwp_primary_selection_source_v1::Event::Send { fd, .. } => give(bytes, fd),
            zwp_primary_selection_source_v1::Event::Cancelled => state.cancelled += 1,
            _ => {}
        }
    }
}

impl Dispatch<zwp_pointer_constraints_v1::ZwpPointerConstraintsV1, ()> for TestClient {
    fn event(
        _: &mut Self,
        _: &zwp_pointer_constraints_v1::ZwpPointerConstraintsV1,
        _: zwp_pointer_constraints_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<zwp_locked_pointer_v1::ZwpLockedPointerV1, ()> for TestClient {
    fn event(
        state: &mut Self,
        _: &zwp_locked_pointer_v1::ZwpLockedPointerV1,
        event: zwp_locked_pointer_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            zwp_locked_pointer_v1::Event::Locked => state.constrained = true,
            zwp_locked_pointer_v1::Event::Unlocked => state.constrained = false,
            _ => {}
        }
    }
}

impl Dispatch<zwp_confined_pointer_v1::ZwpConfinedPointerV1, ()> for TestClient {
    fn event(
        state: &mut Self,
        _: &zwp_confined_pointer_v1::ZwpConfinedPointerV1,
        event: zwp_confined_pointer_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            zwp_confined_pointer_v1::Event::Confined => state.constrained = true,
            zwp_confined_pointer_v1::Event::Unconfined => state.constrained = false,
            _ => {}
        }
    }
}

impl Dispatch<zwp_relative_pointer_manager_v1::ZwpRelativePointerManagerV1, ()> for TestClient {
    fn event(
        _: &mut Self,
        _: &zwp_relative_pointer_manager_v1::ZwpRelativePointerManagerV1,
        _: zwp_relative_pointer_manager_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<zwp_relative_pointer_v1::ZwpRelativePointerV1, ()> for TestClient {
    fn event(
        state: &mut Self,
        _: &zwp_relative_pointer_v1::ZwpRelativePointerV1,
        event: zwp_relative_pointer_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let zwp_relative_pointer_v1::Event::RelativeMotion {
            dx,
            dy,
            dx_unaccel,
            dy_unaccel,
            ..
        } = event
        {
            state.relative_moves.push((dx, dy, dx_unaccel, dy_unaccel));
        }
    }
}

impl Dispatch<wl_subcompositor::WlSubcompositor, ()> for TestClient {
    fn event(
        _: &mut Self,
        _: &wl_subcompositor::WlSubcompositor,
        _: wl_subcompositor::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_subsurface::WlSubsurface, ()> for TestClient {
    fn event(
        _: &mut Self,
        _: &wl_subsurface::WlSubsurface,
        _: wl_subsurface::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl PopupHandler for TestClient {
    fn configure(
        &mut self,
        _conn: &Connection,
        qh: &QueueHandle<Self>,
        popup: &Popup,
        config: PopupConfigure,
    ) {
        if self.leaked_popups.contains(popup) {
            return;
        }
        if config.width <= 0 || config.height <= 0 {
            return;
        }
        if let Some(depth) = self.submenu_depth(popup) {
            self.draw_submenu(qh, popup, depth, (config.width, config.height));
            return;
        }
        self.popup_geometry = Some((config.position, (config.width, config.height)));
        if self.popup_waits_for_frame {
            // As Firefox: an empty commit asking for a callback, and the
            // menu drawn when it is answered.
            self.popup_waiting = Some((config.width, config.height));
            let surface = popup.wl_surface();
            surface.frame(qh, surface.clone());
            surface.commit();
            return;
        }
        self.draw_popup(qh, popup, (config.width, config.height));
    }

    fn done(&mut self, _conn: &Connection, _qh: &QueueHandle<Self>, popup: &Popup) {
        if self.leaked_popups.contains(popup) {
            self.leaked_done += 1;
        } else if self.submenu_depth(popup).is_some() {
            self.submenus_done += 1;
        } else {
            self.popup_done = true;
        }
    }
}

impl ProvidesRegistryState for TestClient {
    fn registry(&mut self) -> &mut RegistryState {
        &mut self.registry_state
    }
    registry_handlers![OutputState];
}
