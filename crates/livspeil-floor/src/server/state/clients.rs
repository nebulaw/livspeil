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
        let primary_selection = PrimarySelectionState::new::<ServerState>(dh);
        // Every client of the socket: none of them is sandboxed, and one
        // that is not given this can still open a window for the keyboard.
        let data_control =
            DataControlState::new::<ServerState, _>(dh, Some(&primary_selection), |_client| true);
        let mut state = ServerState {
            dh: dh.clone(),
            start: Instant::now(),
            compositor: CompositorState::new::<ServerState>(dh),
            xdg_shell: XdgShellState::new::<ServerState>(dh),
            layer_shell,
            _decoration: XdgDecorationState::new::<ServerState>(dh),
            activation: XdgActivationState::new::<ServerState>(dh),
            data_device: DataDeviceState::new::<ServerState>(dh),
            primary_selection,
            data_control,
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
            presses: input::Presses::default(),
            pointer_position: (0, 0),
            pointer_place: None,
            held_buttons: HashSet::new(),
            #[cfg(test)]
            tells_every_place: false,
            dnd_source: None,
            scratch: Vec::new(),
            shm: Budget::new(MAX_SHM_BYTES, MAX_SHM_BYTES_PER_APP),
            gpu_budget: {
                let limits = DmabufLimits::for_memory(None);
                Budget::new(limits.total, limits.per_app)
            },
            refusals: Episodes::default(),
            waiting: WaitingCount::default(),
            planes: Planes::default(),
            own_process: Process::new(std::process::id()),
            files: ClientFiles::new(crate::open_files::current_limit()),
            lendings: Lendings::default(),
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
            xwayland: Keeper::new(options.xwayland_policy),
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
        app_menu::offer(dh);
        state.set_output(options.output.0, options.output.1, options.scale);
        state
    }

    pub(super) fn time(&self) -> u32 {
        u32::try_from(self.start.elapsed().as_millis() % u128::from(u32::MAX)).unwrap_or(0)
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
        let owners = self.windows.iter().filter(|w| w.popup.is_none());
        for owner in owners.map(|w| w.id).collect::<Vec<_>>() {
            self.reconstrain_popups(owner);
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

    /// One more file for `client`, unless it holds its cap: the caller then
    /// cuts it off.
    pub(crate) fn take_file(&mut self, client: &Client) -> Result<HeldFile, FilesFull> {
        let xwayland = x11::xwayland_key(client);
        let holder = match (xwayland, client.get_data::<ClientState>()) {
            (Some(key), _) => Payer::Connection(key),
            (None, Some(data)) => data.payer(),
            // Every client is one or the other.
            (None, None) => return Err(FilesFull { cap: 0 }),
        };
        let xwayland = xwayland.is_some();
        let taken = self.files.take(holder, xwayland).or_else(|_| {
            // Some may be of buffers gone since.
            self.planes.sweep();
            self.files.take(holder, xwayland)
        });
        if let Err(full) = &taken {
            tracing::warn!(client = ?client.id(), cap = full.cap, "floor server: a client has too many files");
        }
        taken
    }

    /// Process `pid`, if it is an app's: the Floor's own is that of the
    /// sockets it made or was given, whoever uses them.
    pub(super) fn app_process(&self, pid: u32) -> Option<Process> {
        Process::new(pid).filter(|&process| Some(process) != self.own_process)
    }

    pub(super) fn add_client(&mut self, stream: UnixStream) {
        let key = ClientKey(self.next_client);
        self.next_client += 1;
        let data = Arc::new(ClientState {
            compositor: CompositorClientState::default(),
            key,
            process: OnceLock::new(),
            gone: self.gone.clone(),
        });
        match self.dh.insert_client(stream, data.clone()) {
            Ok(client) => {
                let pid = client.get_credentials(&self.dh).map_or(0, |c| c.pid);
                let process = self.app_process(pid.try_into().unwrap_or(0));
                let _ = data.process.set(process);
            }
            Err(e) => tracing::warn!("floor server: client refused: {e}"),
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
            syncobj.clients_gone(|id| handle.get_client_data(id.clone()).is_ok());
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
            self.forget_gpu(id);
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

    /// Who pays for what window `index` shows: the process of its app (A94).
    /// If that is not known, its client, or an X11 window's app (A77);
    /// without the Floor's own X11 connection, which tells the apps apart,
    /// XWayland pays for all.
    pub(super) fn payer(&self, index: usize) -> Payer {
        let window = &self.windows[index];
        if let Some(process) = window.process {
            return Payer::Process(process);
        }
        match (window.x11(), self.xwayland.reader()) {
            (Some(x), Some(reader)) => Payer::X11 {
                xwayland: window.client,
                app: reader.app(x.window_id()),
            },
            _ => Payer::Connection(window.client),
        }
    }

    pub(super) fn client_key(&self, surface: &WlSurface) -> Option<ClientKey> {
        let client = self.dh.get_client(surface.id()).ok()?;
        Self::key_of(&client)
    }

    pub(super) fn key_of(client: &Client) -> Option<ClientKey> {
        client
            .get_data::<ClientState>()
            .map(|c| c.key)
            .or_else(|| x11::xwayland_key(client))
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

    /// The window `surface` is part of, through its subsurface parents: a popup
    /// is a window of its own ([`Self::owner_of`] says whose). None for a
    /// surface of no window, or past the work limit.
    pub(super) fn window_of(&self, surface: &WlSurface) -> Option<usize> {
        self.index_of(&root_of(surface)?)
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

    pub(super) fn window(&self, id: WindowId) -> Option<&Window> {
        self.windows.iter().find(|w| w.id == id)
    }
}
