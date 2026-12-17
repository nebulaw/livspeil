// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The seat's settings, applied as they are saved (D100, A39): the UI
//! kit's files and the desk's rules as in every host
//! ([`crate::config`]), and `seat.toml`'s scale, variable refresh and
//! pointing devices here, while the session runs.

use livspeil_floor::session::{SessionSender, ToSession};
use livspeil_ui_core::{App, EntityId, Keymap, Model};
use livspeil_ui_host_winit::SceneRenderer;
use livspeil_ui_host_winit::widget_platform::apply_config_event;
use livspeil_ui_layout::Size;
use livspeil_ui_theme::{ConfigEvent, ConfigWatcher};

use super::host::Host;
use super::input_settings;
use super::state::State;
use crate::Live;
use crate::config::{ConfigFiles, SEAT_TAG, notify, settings_changed, settings_notice};
use crate::live::{Notice, Topic};
use crate::seat::{SEAT_FILE, SeatOptions, parse_seat};

/// What the session's settings come from.
#[derive(Clone, Debug, Default)]
pub struct Settings {
    /// The settings files, watched while the session runs.
    pub files: ConfigFiles,
    /// `--scale`, which wins over `seat.toml`'s (`Some(None)`: automatic).
    pub scale: Option<Option<f32>>,
}

/// The settings' watch and what applying them needs.
pub(super) struct Watch {
    watcher: ConfigWatcher,
    /// The keymap the host started with, which `keymap.toml` extends.
    base_keymap: Keymap,
    /// `--scale`.
    scale: Option<Option<f32>>,
}

impl Watch {
    pub(super) fn new(settings: Settings, app: &App) -> Self {
        Watch {
            watcher: settings.files.watcher(),
            base_keymap: app.keymap().clone(),
            scale: settings.scale,
        }
    }
}

/// The monitor a scale is chosen for, as its screen connected.
#[derive(Clone, Copy, Debug)]
pub(super) struct Monitor {
    /// Its size in pixels.
    pub(super) size: (u32, u32),
    /// Its size in millimetres, when it says.
    pub(super) size_mm: Option<(u32, u32)>,
    /// The cursor plane's size, when it has one.
    pub(super) cursor_plane: Option<(u32, u32)>,
}

impl<R: SceneRenderer> Host<R> {
    /// Apply what was saved since the last look (at most every 250 ms;
    /// `force` looks now, as at the start).
    pub(super) fn poll_settings(&mut self, force: bool) {
        let events = if force {
            self.settings.watcher.poll_now()
        } else {
            self.settings.watcher.poll()
        };
        for event in events {
            settings_changed(&mut self.app, self.live, &event);
            match event {
                ConfigEvent::Raw {
                    tag: SEAT_TAG,
                    contents,
                } => self.seat_changed(contents.as_deref()),
                other => {
                    // Its mistakes were noticed above.
                    if let Err(e) =
                        apply_config_event(&mut self.app, &self.settings.base_keymap, other)
                    {
                        tracing::debug!(error = %e, "settings not applied");
                    }
                }
            }
        }
    }

    /// `seat.toml` was saved (`None`: removed, so the defaults): each
    /// setting that changed is applied now; a file that does not read
    /// leaves them all as they were and says why.
    fn seat_changed(&mut self, contents: Option<&str>) {
        let mut seat = match contents.map_or(Ok(SeatOptions::default()), parse_seat) {
            Ok(seat) => seat,
            Err(e) => {
                tracing::warn!(error = %e, "seat settings could not be applied");
                notify(&mut self.app, self.live, settings_notice(SEAT_FILE, &e));
                return;
            }
        };
        notify(
            &mut self.app,
            self.live,
            Notice::Clear(Topic::Settings(SEAT_FILE)),
        );
        if let Some(scale) = self.settings.scale {
            seat.scale = scale;
        }
        let old = std::mem::replace(&mut self.st.seat, seat);
        if (old.mouse, old.touchpad) != (seat.mouse, seat.touchpad) {
            self.sender.send(ToSession::Input(input_settings(&seat)));
        }
        if old.scanout != seat.scanout {
            // The next frame is shown as it is, or composed.
            self.app.request_frame();
        }
        if old.vrr != seat.vrr {
            if let Err(error) = self
                .st
                .presenter
                .set_refresh_mode(super::state::refresh_mode(seat.vrr))
            {
                tracing::error!(%error, "could not update output refresh policy");
            }
            self.app.request_frame();
        }
        if old.scale != seat.scale {
            self.st
                .apply_scale(&self.sender, &mut self.app, (self.live, self.pointer_view));
        }
        tracing::info!(
            scale = ?seat.scale,
            vrr = ?seat.vrr,
            scanout = ?seat.scanout,
            "seat settings applied"
        );
    }
}

impl State {
    /// Lay the desktop out at the seat's scale for the monitor: logical
    /// pixels are its pixels over the scale, the apps hear of it through
    /// the server, every buffer is drawn whole next, and the pointer's
    /// image is made at it. At a screen's connect, and when `seat.toml`'s
    /// scale changes.
    pub(super) fn apply_scale(
        &mut self,
        sender: &SessionSender,
        app: &mut App,
        (live, pointer_view): (Model<Live>, Option<EntityId>),
    ) {
        let Some(monitor) = self.monitor else {
            return;
        };
        let scale = self.seat.scale_for(monitor.size, monitor.size_mm);
        self.scale = scale;
        app.set_scale_factor(scale);
        #[allow(clippy::cast_precision_loss)]
        let size = Size::new(monitor.size.0 as f32 / scale, monitor.size.1 as f32 / scale);
        app.set_viewport(size);
        self.input.set_viewport(size);
        self.damage.reset();
        self.history.clear();
        self.drawn_at.iter_mut().for_each(|at| *at = None);
        self.arm_cursor_plane(monitor.cursor_plane, sender, app, (live, pointer_view));
        app.request_frame();
    }
}
