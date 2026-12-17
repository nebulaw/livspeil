// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Messages from Live, shutdown and configures.

use super::*;

impl ServerState {
    /// Carry out a message from Live.
    pub(super) fn handle(&mut self, message: ToFloor) {
        match message {
            ToFloor::Configure {
                window,
                size,
                activated,
                maximized,
                tiled,
                resizing,
                fullscreen,
            } => self.configure(
                window,
                size,
                (activated, maximized, resizing, fullscreen),
                tiled,
            ),
            ToFloor::Resend(window) => self.resend(window),
            ToFloor::Dmabuf {
                render_node,
                layouts,
            } => self.offer_dmabuf(render_node, layouts),
            ToFloor::Release { id, upto } => self.release_gpu(id, upto),
            ToFloor::Close(window) => match self.window(window).map(|w| &w.shell) {
                Some(Shell::Xdg(t)) => t.send_close(),
                // WM_DELETE_WINDOW, or destroyed when it does not take it.
                Some(Shell::X11(x)) => {
                    if let Err(e) = x.close() {
                        tracing::debug!("floor server: cannot close an X11 window: {e}");
                    }
                }
                Some(Shell::Layer(layer)) => layer.send_close(),
                Some(Shell::InputMethod(_)) | Some(Shell::DndIcon(_)) => {}
                None => {}
            },
            ToFloor::Position { window, x, y } => self.position(window, x, y),
            ToFloor::StartXwayland => self.start_xwayland(),
            ToFloor::KeyboardFocus { window, focused } => self.keyboard_focus(window, focused),
            ToFloor::PointerMotion { window, x, y } => self.pointer_motion(window, x, y),
            ToFloor::PointerPosition { x, y } => self.pointer_position(x, y),
            ToFloor::PointerLeave => self.pointer_leave(),
            ToFloor::PressedOutside => self.press_closes_menus(None),
            ToFloor::RelativeMotion {
                dx,
                dy,
                unaccelerated,
            } => self.relative_motion(dx, dy, unaccelerated),
            ToFloor::PointerButton { button, pressed } => self.pointer_button(button, pressed),
            ToFloor::PointerAxis { x, y, steps } => self.pointer_axis(x, y, steps),
            ToFloor::Key {
                code,
                pressed,
                mods,
            } => self.key(code, pressed, mods),
            ToFloor::Modifiers(mods) => self.modifiers(mods),
            ToFloor::SurfaceFrameDone { window, frame } => self.frame_done_surface(window, frame),
            ToFloor::Presented {
                windows,
                time,
                sequence,
                refresh_mhz,
            } => self.presented(windows, time, sequence, refresh_mhz),
            ToFloor::Refreshed { windows } => {
                for window in windows {
                    self.refreshed(window);
                }
            }
            ToFloor::PresentationDiscarded { content, reason } => {
                self.discard_presentation(content, reason)
            }
            ToFloor::Output {
                width,
                height,
                scale,
            } => self.set_output(width, height, scale),
            ToFloor::Pause => self.pause(),
            ToFloor::Resume => self.resume(),
            ToFloor::AddClient(stream) => self.add_client(stream),
            ToFloor::Inspect => {
                let answer = livspeil_inspect::Inspection::of(&*self);
                self.out.send(FromFloor::Inspection(answer));
            }
            ToFloor::Shutdown => {
                self.shutdown_clients();
                self.signal.stop();
            }
        }
    }

    /// Disconnect protocol clients before stopping the event loop.
    ///
    /// A client can retain protocol objects after its socket is no longer
    /// readable. XWayland is especially sensitive to that distinction: its
    /// X11 WM connection and Wayland client must both be released before the
    /// X server process can honor `-terminate`. The server owns this
    /// boundary, so shutdown must not rely on Rust field-drop order alone.
    pub(super) fn shutdown_clients(&mut self) {
        // Input grabs retain cloned surface handles independently of the
        // window list. Clear them before releasing X11 resources so a
        // focused or grabbed X11 window cannot keep its connection alive.
        self.dismiss_popup_grab();
        let serial = SERIALS.next_serial();
        if let Some(keyboard) = self.seat.get_keyboard()
            && keyboard.current_focus().is_some()
        {
            keyboard.set_focus(self, None, serial);
        }
        if let Some(pointer) = self.seat.get_pointer()
            && pointer.current_focus().is_some()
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

        let backend = self.dh.backend_handle();
        // Smithay's XWayland client data owns the child process and consumes
        // that child on disconnect. Do not also kill this client through the
        // generic path: the explicit private-process shutdown below is its
        // single lifetime boundary, avoiding a second disconnect callback
        // racing the first child take.
        let xwayland_client = self.xwayland.as_ref().map(Xwayland::client_id);
        let mut clients = Vec::new();
        backend.with_all_clients(|client| clients.push(client));
        for client in clients {
            if xwayland_client.as_ref() == Some(&client) {
                continue;
            }
            backend.kill_client(client, DisconnectReason::ConnectionClosed);
        }
        // X11Surface keeps a reference to the WM's X11 connection. Release
        // those windows before dropping XWayland itself, otherwise its
        // `-terminate` child can remain alive after the Wayland server has
        // already joined.
        self.windows.clear();
        self.unpaired.clear();
        // Drop the WM connection and XWayland's client handle while the
        // event loop is still alive. This makes private XWayland teardown
        // deterministic for repeated nested sessions and test probes.
        let display = self.xwayland.as_ref().map(|x| x.display);
        self.xwayland.take();
        if let Some(display) = display {
            x11::stop_private_xwayland(display);
        }
    }

    pub(super) fn configure(
        &mut self,
        window: WindowId,
        size: (u32, u32),
        (activated, maximized, resizing, fullscreen): (bool, bool, bool, bool),
        tiled: Edges,
    ) {
        let Some(w) = self.window(window) else {
            return;
        };
        let toplevel = match &w.shell {
            Shell::Xdg(t) => t.clone(),
            Shell::X11(_) => {
                return self.configure_x11(window, size, (activated, maximized, fullscreen));
            }
            Shell::Layer(_) | Shell::InputMethod(_) | Shell::DndIcon(_) => return,
        };
        toplevel.with_pending_state(|s| {
            s.size = Some((clamp_size(size.0), clamp_size(size.1)).into());
            set(&mut s.states, ToplevelState::Activated, activated);
            set(&mut s.states, ToplevelState::Maximized, maximized);
            set(&mut s.states, ToplevelState::Fullscreen, fullscreen);
            set(&mut s.states, ToplevelState::Resizing, resizing);
            set(&mut s.states, ToplevelState::TiledLeft, tiled.left);
            set(&mut s.states, ToplevelState::TiledRight, tiled.right);
            set(&mut s.states, ToplevelState::TiledTop, tiled.top);
            set(&mut s.states, ToplevelState::TiledBottom, tiled.bottom);
        });
        if let Some(index) = self.windows.iter().position(|w| w.id == window) {
            self.send_configure(index);
        }
    }

    /// Send window `index` its pending state. A new size waits while the
    /// client has not answered the last configure (acked it and
    /// committed), [`ANSWER_WAIT`] at most: a client is never asked for
    /// sizes faster than it draws them, and always gets the last one.
    /// Other changes (focus, states) go at once.
    pub(super) fn send_configure(&mut self, index: usize) {
        let w = &mut self.windows[index];
        let Some(toplevel) = w.toplevel().cloned() else {
            return;
        };
        if !toplevel.is_initial_configure_sent() {
            // The first goes when the client first commits.
            return;
        }
        let size = toplevel.with_pending_state(|s| s.size.map(|s| (s.w, s.h)));
        let resized = size.is_some() && size != w.sent_size;
        if resized && let Some((_, at)) = w.configured {
            let waited = at.elapsed();
            if waited < ANSWER_WAIT {
                w.waiting = true;
                if !w.timer {
                    w.timer = true;
                    let id = w.id;
                    let timer = Timer::from_duration(ANSWER_WAIT - waited);
                    let set = self.handle.insert_source(timer, move |_, (), data| {
                        data.state.answer_late(id);
                        TimeoutAction::Drop
                    });
                    if set.is_err() {
                        // No timer: it goes at once.
                        let w = &mut self.windows[index];
                        w.timer = false;
                        w.configured = None;
                        return self.send_configure(index);
                    }
                }
                return;
            }
        }
        let w = &mut self.windows[index];
        w.waiting = false;
        let sent = if std::mem::take(&mut w.force) {
            Some(toplevel.send_configure())
        } else {
            toplevel.send_pending_configure()
        };
        if let Some(serial) = sent {
            w.configured = Some((serial, Instant::now()));
            w.sent_size = size;
        }
    }

    /// The answer of window `id`'s client is late: send what waits.
    pub(super) fn answer_late(&mut self, id: WindowId) {
        let Some(index) = self.windows.iter().position(|w| w.id == id) else {
            return;
        };
        let w = &mut self.windows[index];
        w.timer = false;
        if w.waiting {
            if w.configured
                .is_some_and(|(_, at)| at.elapsed() >= ANSWER_WAIT)
            {
                w.configured = None;
            }
            self.send_configure(index);
        }
    }

    /// The layer-shell surface that has an unconditional keyboard claim.
    ///
    /// The protocol only defines that claim for the upper two layers. Pick
    /// the newest matching surface deterministically when clients race to
    /// create more than one overlay (WindowId is monotonic).
    pub(super) fn exclusive_layer(&self) -> Option<WindowId> {
        self.windows
            .iter()
            .filter(|window| {
                let Some(layer) = window.layer.as_ref() else {
                    return false;
                };
                if !window.mapped || !layer.active {
                    return false;
                }
                let Shell::Layer(surface) = &window.shell else {
                    return false;
                };
                matches!(layer.layer, WlrLayer::Top | WlrLayer::Overlay)
                    && Self::layer_cached_state(surface.wl_surface()).keyboard_interactivity
                        == KeyboardInteractivity::Exclusive
            })
            .max_by_key(|window| window.id)
            .map(|window| window.id)
    }
}
