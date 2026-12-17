// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Construction, picture lending, clients and surface part identities.

use super::*;

impl ServerState {
    pub(super) fn new(
        dh: &DisplayHandle,
        options: &ServerOptions,
        out: Outbox,
        signal: LoopSignal,
        handle: LoopHandle<'static, Data>,
    ) -> Self {
        let mut seat_state = SeatState::new();
        let mut seat = seat_state.new_wl_seat(dh, "livspeil");
        // The keymap comes from the XKB_DEFAULT_* environment, else xkb's
        // default (us).
        if let Err(e) = seat.add_keyboard(XkbConfig::default(), 600, 25) {
            tracing::error!("floor server: keyboard unavailable: {e}");
        }
        seat.add_pointer();

        let output = Output::new(
            "livspeil-0".into(),
            PhysicalProperties {
                size: (0, 0).into(),
                subpixel: Subpixel::Unknown,
                make: "Livspeil".into(),
                model: "Live".into(),
            },
        );
        let output_manager = OutputManagerState::new_with_xdg_output::<ServerState>(dh);
        let layer_shell = WlrLayerShellState::new::<ServerState>(dh);
        if !options.layer_shell {
            dh.disable_global::<ServerState>(layer_shell.shell_global());
        }
        output.create_global::<ServerState>(dh);
        let mut state = ServerState {
            dh: dh.clone(),
            start: Instant::now(),
            compositor: CompositorState::new::<ServerState>(dh),
            xdg_shell: XdgShellState::new::<ServerState>(dh),
            layer_shell,
            _decoration: XdgDecorationState::new::<ServerState>(dh),
            activation: XdgActivationState::new::<ServerState>(dh),
            data_device: DataDeviceState::new::<ServerState>(dh),
            primary_selection: PrimarySelectionState::new::<ServerState>(dh),
            seat_state,
            seat,
            output,
            _output_manager: output_manager,
            scale: 1.0,
            output_size: (1, 1),
            paused: false,
            _fractional: FractionalScaleManagerState::new::<ServerState>(dh),
            _viewporter: ViewporterState::new::<ServerState>(dh),
            _fifo: FifoManagerState::new::<ServerState>(dh),
            _content_type: ContentTypeState::new::<ServerState>(dh),
            _text_input: options
                .text_input
                .then(|| TextInputManagerState::new::<ServerState>(dh)),
            _input_method: options
                .text_input
                .then(|| InputMethodManagerState::new::<ServerState, _>(dh, |_client| true)),
            _presentation: options
                .presentation
                .then(|| PresentationState::new::<ServerState>(dh, 1)),
            _constraints: PointerConstraintsState::new::<ServerState>(dh),
            _relative: RelativePointerManagerState::new::<ServerState>(dh),
            constraint: None,
            desired_keyboard_focus: None,
            popup_manager: PopupManager::default(),
            popup_grab: None,
            last_pointer_press: None,
            pointer_position: (0, 0),
            dnd_source: None,
            scratch: Vec::new(),
            next_lend: 0,
            shm: ShmBudget::default(),
            gpu_budget: GpuBudget::default(),
            lent_pictures: HashMap::new(),
            dmabuf: DmabufState::new(),
            dmabuf_global: None,
            layouts: HashMap::new(),
            gpu: HashMap::new(),
            gpu_ids: HashMap::new(),
            gpu_sent: HashSet::new(),
            next_gpu: 0,
            syncobj: None,
            syncobj_tried: false,
            waits: HashMap::new(),
            next_wait: 0,
            applying: None,
            xwayland: None,
            xwayland_tried: false,
            xwayland_shell: XWaylandShellState::new::<ServerState>(dh),
            unpaired: HashMap::new(),
            handle,
            windows: Vec::new(),
            next_window: 1,
            next_client: 1,
            gone: Gone::default(),
            out,
            signal,
            surface_parts: HashMap::new(),
            surfaces: HashMap::new(),
            next_surface_part: 1,
            next_surface_frame: 1,
            pending_surface_frames: HashSet::new(),
            surface_tree_signatures: HashMap::new(),
            surface_frame_callbacks: BTreeMap::new(),
            refreshed_since_tick: HashSet::new(),
            presentation_callbacks: HashMap::new(),
        };
        // Our own wl_shm (see `shm`), version 1.
        dh.create_global::<ServerState, smithay::reexports::wayland_server::protocol::wl_shm::WlShm, ()>(1, ());
        state.set_output(options.output.0, options.output.1, options.scale);
        state
    }

    pub(super) fn time(&self) -> u32 {
        u32::try_from(self.start.elapsed().as_millis() % u128::from(u32::MAX)).unwrap_or(0)
    }

    pub(super) fn allocate_picture(
        &mut self,
        client: ClientKey,
        width: u32,
        height: u32,
    ) -> Option<Picture> {
        let bytes = (width as usize)
            .checked_mul(height as usize)?
            .checked_mul(4)?;
        if !self.shm.reserve(client, bytes) {
            return None;
        }
        match Picture::try_new(width, height) {
            Ok(picture) => Some(picture),
            Err(_) => {
                self.shm.release(client, bytes);
                None
            }
        }
    }

    pub(super) fn release_picture(&mut self, client: ClientKey, bytes: usize) {
        self.shm.release(client, bytes);
    }

    pub(super) fn remember_lent_picture(
        &mut self,
        lend: u64,
        client: ClientKey,
        window: WindowId,
        part: SurfacePartId,
        bytes: usize,
    ) {
        self.lent_pictures.insert(
            lend,
            LentPicture {
                client,
                window,
                part,
                bytes,
            },
        );
    }

    pub(super) fn accept_lent_picture(
        &mut self,
        lend: u64,
        window: WindowId,
        part: SurfacePartId,
    ) -> bool {
        self.lent_pictures
            .get(&lend)
            .is_some_and(|lent| lent.window == window && lent.part == part)
            && self.lent_pictures.remove(&lend).is_some()
    }

    pub(super) fn release_lent_picture(
        &mut self,
        lend: u64,
        window: WindowId,
        part: SurfacePartId,
    ) {
        let Some(lent) = self.lent_pictures.get(&lend).copied() else {
            return;
        };
        if lent.window == window && lent.part == part {
            self.lent_pictures.remove(&lend);
            self.release_picture(lent.client, lent.bytes);
        }
    }

    pub(super) fn release_lent_picture_for_window(&mut self, lend: u64, window: WindowId) {
        let Some(lent) = self.lent_pictures.get(&lend).copied() else {
            return;
        };
        if lent.window == window {
            self.lent_pictures.remove(&lend);
            self.release_picture(lent.client, lent.bytes);
        }
    }

    pub(super) fn release_retained_pictures(&mut self, client: ClientKey, bytes: usize) {
        self.release_picture(client, bytes);
    }

    /// The output is `width` by `height` logical pixels at `scale`.
    #[allow(clippy::cast_possible_truncation)]
    pub(super) fn set_output(&mut self, width: i32, height: i32, scale: f64) {
        self.output_size = (width.clamp(1, 32_768), height.clamp(1, 32_768));
        let scale = if scale.is_finite() {
            scale.clamp(0.25, 8.0)
        } else {
            1.0
        };
        // A mode is in pixels.
        let px = |v: i32| (f64::from(v.clamp(1, 32_768)) * scale).round() as i32;
        let mode = OutputMode {
            size: (px(width), px(height)).into(),
            refresh: 60_000,
        };
        self.output.change_current_state(
            Some(mode),
            Some(Transform::Normal),
            Some(Scale::Fractional(scale)),
            Some((0, 0).into()),
        );
        self.output.set_preferred(mode);
        if (scale - self.scale).abs() > f64::EPSILON {
            self.scale = scale;
            // X11 windows draw at XWayland's scale (1).
            let surfaces: Vec<WlSurface> = self
                .windows
                .iter()
                .filter_map(|w| w.toplevel().map(|t| t.wl_surface().clone()))
                .collect();
            for surface in &surfaces {
                self.send_scale(surface);
            }
        }
        self.arrange_layers();
        let popup_windows: Vec<usize> = self
            .windows
            .iter()
            .enumerate()
            .filter_map(|(index, window)| (!window.popups.is_empty()).then_some(index))
            .collect();
        for index in popup_windows {
            self.reconstrain_popups(index);
        }
        self.reposition_input_method_popups();
    }

    /// Tell `surface` the scale to draw at: the exact one
    /// (`wp_fractional_scale_v1`), drawn with a viewport. The integer one
    /// (`wl_surface.preferred_buffer_scale`) goes to clients of
    /// `wl_compositor` version 6 only, which the Floor does not offer (A67):
    /// a client without the exact one takes its output's scale, once it is on
    /// the output.
    #[allow(clippy::cast_possible_truncation)]
    pub(super) fn send_scale(&self, surface: &WlSurface) {
        let scale = self.scale;
        with_states(surface, |states| {
            send_surface_state(surface, states, scale.ceil() as i32, Transform::Normal);
            with_fractional_scale(states, |fs| fs.set_preferred_scale(scale));
        });
    }

    pub(super) fn add_client(&mut self, stream: UnixStream) {
        let key = ClientKey(self.next_client);
        self.next_client += 1;
        let data = Arc::new(ClientState {
            compositor: CompositorClientState::default(),
            key,
            gone: self.gone.clone(),
        });
        if let Err(e) = self.dh.insert_client(stream, data) {
            tracing::warn!("floor server: client refused: {e}");
        }
    }

    /// Tell Live of clients that disconnected; their windows were closed
    /// while their objects were cleaned up.
    pub(super) fn tell_gone(&mut self) {
        let gone = match self.gone.lock() {
            Ok(mut gone) => std::mem::take(&mut *gone),
            Err(_) => return,
        };
        if !gone.is_empty()
            && let Some(syncobj) = self.syncobj.as_mut()
        {
            let handle = self.dh.backend_handle();
            syncobj
                .users
                .retain(|id| handle.get_client_data(id.clone()).is_ok());
        }
        if !gone.is_empty()
            && let Some(syncobj) = self.syncobj.as_mut()
            && syncobj.any
        {
            // Its timelines' handles go with the file they are on.
            syncobj.due = true;
        }
        for key in gone {
            // Commits of its that wait on an acquire point never will:
            // their sources go (its timelines may never be signalled).
            self.drop_waits(|w| w.client == key);
            // A window whose destruction was not reported still closes.
            let ids: Vec<WindowId> = self
                .windows
                .iter()
                .filter(|w| w.client == key)
                .map(|w| w.id)
                .collect();
            let retained = self
                .windows
                .iter()
                .filter(|w| w.client == key)
                .map(Window::retained_picture_bytes)
                .sum();
            self.release_retained_pictures(key, retained);
            self.release_gpu_client(key);
            self.windows.retain(|w| w.client != key);
            for id in ids {
                self.forget_surface_frame_state(id);
                self.out.send(FromFloor::Closed(id));
            }
            self.out.send(FromFloor::Disconnected(key));
        }
    }

    /// Drop imported DMA-BUF bookkeeping when a client disappears before its
    /// buffer-destroy requests are dispatched. The server-owned GPU state is
    /// not allowed to keep a dead client's byte budget or explicit-sync
    /// release points alive indefinitely.
    pub(super) fn release_gpu_client(&mut self, client: ClientKey) {
        let ids: Vec<u64> = self
            .gpu
            .iter()
            .filter_map(|(&id, gpu)| (gpu.client == client).then_some(id))
            .collect();
        for id in ids {
            let Some(gpu) = self.gpu.remove(&id) else {
                continue;
            };
            let GpuState {
                client,
                bytes,
                held,
                ..
            } = gpu;
            for held in held {
                signal(held.release);
            }
            self.gpu_budget.release(client, bytes);
            self.gpu_ids.retain(|_, mapped| *mapped != id);
            self.gpu_sent.remove(&id);
            self.out.send(FromFloor::Forget(id));
        }
    }

    /// Forget deferred surface-frame bookkeeping after a window is gone.
    ///
    /// Surface destruction normally removes the corresponding compositor
    /// objects first, but the frame ledgers are server-owned and keyed by
    /// `WindowId`. Clearing both sets here keeps client churn from retaining
    /// one signature or pending id per historical window.
    pub(super) fn forget_surface_frame_state(&mut self, window: WindowId) {
        self.pending_surface_frames.remove(&window);
        self.surface_tree_signatures.remove(&window);
        self.surface_frame_callbacks
            .retain(|(callback_window, _), _| *callback_window != window);
        self.refreshed_since_tick.remove(&window);
        if let Some(batches) = self.presentation_callbacks.remove(&window) {
            for (_, callbacks) in batches {
                for callback in callbacks {
                    callback.discarded();
                }
            }
        }
    }

    pub(super) fn client_key(&self, surface: &WlSurface) -> Option<ClientKey> {
        let client = self.dh.get_client(surface.id()).ok()?;
        client
            .get_data::<ClientState>()
            .map(|c| c.key)
            .or_else(|| x11::xwayland_key(&client))
    }

    /// Whether `surface`'s client was cut off (a protocol error) and is
    /// waiting to be cleaned up.
    pub(super) fn cut_off(&self, surface: &WlSurface) -> bool {
        let Some(key) = self.client_key(surface) else {
            return true;
        };
        self.gone.lock().is_ok_and(|gone| gone.contains(&key))
    }

    pub(super) fn index_of(&self, surface: &WlSurface) -> Option<usize> {
        self.windows.iter().position(|w| w.is(surface))
    }

    /// The window whose surface tree `top` tops: the window's root, or one
    /// of its popups. A popup is a surface tree of its toplevel's (GTK and
    /// Firefox draw a menu's content in a subsurface of it), and a submenu,
    /// a popup of a popup, is tracked in the same window's list.
    pub(super) fn index_of_tree(&self, top: &WlSurface) -> Option<usize> {
        self.windows.iter().position(|w| {
            w.is(top)
                || w.popups
                    .iter()
                    .any(|popup| popup.surface.wl_surface() == top)
        })
    }

    /// The window `surface` is part of, through its subsurface parents and
    /// popups. None for a surface of no window, or past the work limit.
    pub(super) fn window_of(&self, surface: &WlSurface) -> Option<usize> {
        self.index_of_tree(&root_of(surface)?)
    }

    /// Return the stable identity of `surface`, allocating it once if this
    /// is the first time the compositor has seen the surface.
    pub(super) fn surface_part_id(&mut self, surface: &WlSurface) -> SurfacePartId {
        let object = surface.id();
        if let Some(&id) = self.surface_parts.get(&object) {
            return id;
        }
        let id = SurfacePartId(self.next_surface_part);
        self.next_surface_part = self.next_surface_part.saturating_add(1).max(1);
        self.surface_parts.insert(object, id);
        id
    }

    pub(super) fn ensure_child_part(&mut self, index: usize, surface: &WlSurface) -> SurfacePartId {
        let part = self.surface_part_id(surface);
        self.windows[index].child_content.entry(part).or_default();
        part
    }

    /// The popup `surface` committed: it is in its window's tree.
    pub(super) fn set_popup_committed(&mut self, surface: &WlSurface) {
        if let Some(popup) = self
            .windows
            .iter_mut()
            .flat_map(|window| window.popups.iter_mut())
            .find(|popup| popup.surface.wl_surface() == surface)
        {
            popup.committed = true;
        }
    }

    /// The popup `surface` has content, or none any more: it is on the
    /// output while it has (as [`Self::map_window`] for a window).
    pub(super) fn set_popup_mapped(&mut self, surface: &WlSurface, mapped: bool) {
        for window in &mut self.windows {
            if let Some(popup) = window
                .popups
                .iter_mut()
                .find(|popup| popup.surface.wl_surface() == surface)
            {
                if popup.mapped != mapped {
                    tracing::debug!(
                        window = ?window.id,
                        mapped,
                        relative = ?popup.relative,
                        offset = ?popup.offset,
                        size = ?popup.size,
                        "floor server: popup mapped"
                    );
                    if mapped {
                        self.output.enter(surface);
                    } else {
                        self.output.leave(surface);
                    }
                }
                popup.mapped = mapped;
                return;
            }
        }
    }

    pub(super) fn window(&self, id: WindowId) -> Option<&Window> {
        self.windows.iter().find(|w| w.id == id)
    }
}
