// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Text input, pointer constraints, the clipboard and drag and drop.

#[allow(clippy::wildcard_imports)]
use super::*;

impl TestClient {
    /// Enable the opt-in text-input object and commit a minimal state batch.
    /// Returns `false` when the server deliberately does not advertise the
    /// protocol.
    pub fn enable_text_input(&self) -> bool {
        let Some(text_input) = &self.text_input else {
            return false;
        };
        text_input.enable();
        text_input.set_cursor_rectangle(4, 5, 1, 18);
        text_input.commit();
        true
    }

    /// Disable the opt-in text-input object and commit the state transition.
    pub fn disable_text_input(&self) -> bool {
        let Some(text_input) = &self.text_input else {
            return false;
        };
        text_input.disable();
        text_input.commit();
        true
    }

    /// Offer `bytes` as `mime` on the clipboard (`wl_data_device`), or as
    /// the primary selection with `primary`. False without the protocol.
    pub fn offer(
        &mut self,
        qh: &QueueHandle<TestClient>,
        primary: bool,
        mime: &str,
        bytes: Vec<u8>,
    ) -> bool {
        let serial = self.serial;
        if primary {
            let (Some(m), Some(d)) = (&self.primary_manager, &self.primary_device) else {
                return false;
            };
            let source = m.create_source(qh, Bytes(bytes));
            source.offer(mime.to_owned());
            d.set_selection(Some(&source), serial);
        } else {
            let (Some(m), Some(d)) = (&self.data_manager, &self.data_device) else {
                return false;
            };
            let source = m.create_data_source(qh, Bytes(bytes));
            source.offer(mime.to_owned());
            d.set_selection(Some(&source), serial);
        }
        true
    }

    /// Start a client drag from the fixture to exercise the compositor's
    /// drag-icon path. `offset` is committed through `wl_surface.offset`,
    /// which is the core Wayland protocol's drag-icon displacement model.
    /// False means the data-device global was unavailable.
    pub fn start_drag(
        &mut self,
        qh: &QueueHandle<TestClient>,
        serial: u32,
        offset: (i32, i32),
    ) -> bool {
        let (Some(manager), Some(device)) = (&self.data_manager, &self.data_device) else {
            return false;
        };
        let icon = self.compositor.create_surface(qh);
        let Ok((buffer, canvas)) =
            self.pool
                .create_buffer(24, 16, 24 * 4, wl_shm::Format::Argb8888)
        else {
            return false;
        };
        for pixel in canvas.as_chunks_mut::<4>().0 {
            *pixel = [0xe0, 0x70, 0x20, 0xff];
        }
        icon.offset(offset.0, offset.1);
        icon.damage_buffer(0, 0, 24, 16);
        if buffer.attach_to(&icon).is_err() {
            return false;
        }
        let source = manager.create_data_source(qh, Bytes(b"livspeil-dnd".to_vec()));
        source.offer("text/plain".to_owned());
        device.start_drag(Some(&source), self.window.wl_surface(), Some(&icon), serial);
        // The icon is admitted by start_drag before its first buffer commit;
        // committing it earlier would correctly be discarded as an
        // unassigned surface by the compositor.
        icon.commit();
        self.dnd_source = Some(source);
        self.dnd_icon = Some(icon);
        true
    }

    /// Destroy the active drag source to exercise compositor-side cancellation
    /// without releasing the pointer button first.
    pub fn destroy_drag_source(&mut self) {
        if let Some(source) = self.dnd_source.take() {
            source.destroy();
        }
    }

    /// Ask for the clipboard (or with `primary` the primary selection)
    /// offered now as `mime`: the bytes arrive on the returned pipe once
    /// its owner wrote them. `None` when nothing is offered.
    pub fn receive(&self, primary: bool, mime: &str) -> Option<std::io::PipeReader> {
        use std::os::fd::AsFd;
        let (reader, writer) = std::io::pipe().ok()?;
        if primary {
            self.primary
                .as_ref()?
                .0
                .receive(mime.to_owned(), writer.as_fd());
        } else {
            self.selection
                .as_ref()?
                .0
                .receive(mime.to_owned(), writer.as_fd());
        }
        Some(reader)
    }

    /// Lock the pointer on the window (or confine it, with `confine`),
    /// for as long as the object lives, and listen to relative motion.
    /// False without the protocols or a pointer.
    pub fn constrain(&mut self, qh: &QueueHandle<TestClient>, confine: bool) -> bool {
        let surface = self.window.wl_surface().clone();
        self.constrain_on(qh, &surface, confine)
    }

    /// [`Self::constrain`] on another surface of the client's.
    pub fn constrain_on(
        &mut self,
        qh: &QueueHandle<TestClient>,
        surface: &wl_surface::WlSurface,
        confine: bool,
    ) -> bool {
        let (Some(constraints), Some(pointer)) = (&self.constraints, &self.pointer) else {
            return false;
        };
        let lifetime = zwp_pointer_constraints_v1::Lifetime::Persistent;
        if confine {
            self.confined =
                Some(constraints.confine_pointer(surface, pointer, None, lifetime, qh, ()));
        } else {
            self.locked = Some(constraints.lock_pointer(surface, pointer, None, lifetime, qh, ()));
        }
        if self.relative.is_none()
            && let Some(m) = &self.relative_manager
        {
            self.relative = Some(m.get_relative_pointer(pointer, qh, ()));
        }
        true
    }

    /// Destroy the lock or confinement.
    pub fn unconstrain(&mut self) {
        if let Some(l) = self.locked.take() {
            l.destroy();
        }
        if let Some(c) = self.confined.take() {
            c.destroy();
        }
        self.constrained = false;
    }
}
