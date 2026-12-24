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
use crate::releases::Offers;
use crate::seat::{SEAT_FILE, SeatOptions, parse_seat};

/// What the session's settings come from.
#[derive(Clone, Debug, Default)]
pub struct Settings {
    /// The settings files, watched while the session runs.
    pub files: ConfigFiles,
    /// `--scale`, which wins over `seat.toml`'s (`Some(None)`: automatic).
    pub scale: Option<Option<f32>>,
    /// Offers of the releases installed meanwhile (`None`: a development
    /// build, which is no release).
    pub releases: Option<Offers>,
}

/// The settings' watch and what applying them needs.
pub(super) struct Watch {
    watcher: ConfigWatcher,
    /// The keymap the host started with, which `keymap.toml` extends.
    base_keymap: Keymap,
    /// `--scale`.
    scale: Option<Option<f32>>,
    releases: Option<Offers>,
}

impl Watch {
    pub(super) fn new(settings: Settings, app: &App) -> Self {
        let mut watcher = settings.files.watcher();
        if let Some(releases) = &settings.releases {
            releases.watch(&mut watcher);
        }
        Watch {
            watcher,
            base_keymap: app.keymap().clone(),
            scale: settings.scale,
            releases: settings.releases,
        }
    }

    /// What was saved since the last look; a release installed meanwhile
    /// is offered here.
    fn poll(&mut self, app: &mut App, force: bool) -> Vec<ConfigEvent> {
        let events = if force {
            self.watcher.poll_now()
        } else {
            self.watcher.poll()
        };
        if let Some(releases) = &self.releases {
            for event in &events {
                releases.file_changed(app, event);
            }
        }
        events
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
        for event in self.settings.poll(&mut self.app, force) {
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
            self.st
                .output
                .presenter
                .set_refresh_mode(super::state::refresh_mode(seat.vrr));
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
        self.input.devices.set_viewport(size);
        self.damage.reset();
        self.output.history.clear();
        self.output.forget_drawn();
        self.arm_cursor_plane(monitor.cursor_plane, sender, app, (live, pointer_view));
        app.request_frame();
    }
}

#[cfg(test)]
mod tests {
    use livspeil_desk::Rect;
    use livspeil_ui_text::FontSystem;
    use livspeil_ui_widgets::Env;

    use super::*;
    use crate::releases::ReleaseMonitor;
    use crate::releases::tests::release;

    /// R06: the session looks for releases as its settings are watched, and
    /// "Restart now" ends it instead of replacing a process that holds the
    /// screen.
    #[test]
    fn r06_a_release_installed_while_the_session_runs_is_offered() {
        let root = tempfile::tempdir().unwrap();
        let (old, new) = ("20261205-1000-aaaaaaaa", "20261205-1100-bbbbbbbb");
        release(root.path(), old, "2026-12-05T10:00:00+04:00", "aaaaaaaa");
        let exe = root.path().join("releases").join(old).join("bin/livspeil");
        let monitor = ReleaseMonitor::for_executable(&exe).unwrap();

        let mut app = App::new();
        let env = Env::new(&mut app, FontSystem::test());
        let live = Live::new(Rect::new(0.0, 0.0, 800.0, 600.0));
        let mounted = crate::mount_for_mode(&mut app, &env, live, 0.0, crate::HostMode::Session);
        let (offers, restart) = Offers::for_session(monitor, mounted.toasts, mounted.live);
        let settings = Settings {
            releases: Some(offers.clone()),
            ..Settings::default()
        };
        let mut watch = Watch::new(settings, &app);
        let shown = |app: &App| mounted.toasts.read(app).active().len();
        watch.poll(&mut app, true);
        assert_eq!(shown(&app), 0, "nothing newer yet");

        release(root.path(), new, "2026-12-05T11:00:00+04:00", "bbbbbbbb");
        std::fs::write(root.path().join("newest"), new).unwrap();
        watch.poll(&mut app, true);
        assert_eq!(shown(&app), 1, "offered in the session");

        assert!(!restart.get() && !mounted.live.read(&app).quit_requested());
        offers.restart(&mut app);
        assert!(restart.get(), "the program is told to start the release");
        assert!(mounted.live.read(&app).quit_requested(), "the session ends");
    }

    /// A39: a save that cannot apply is told, however the file was before.
    #[test]
    fn a_refused_save_is_told_while_the_session_runs() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("theme.toml");
        let good = "[components.picker.search]\nicon_size = 28\n";
        std::fs::write(&file, good).unwrap();
        let mut app = App::new();
        let env = Env::new(&mut app, FontSystem::test());
        let live = Live::new(Rect::new(0.0, 0.0, 800.0, 600.0));
        let mounted = crate::mount_for_mode(&mut app, &env, live, 0.0, crate::HostMode::Session);
        let mut host = livspeil_ui_core::TestHost::new(app, Size::new(800.0, 600.0));
        let settings = Settings {
            files: ConfigFiles {
                ui: Some(dir.path().to_owned()),
                ..ConfigFiles::default()
            },
            ..Settings::default()
        };
        let mut watch = Watch::new(settings, &host.app);
        let keymap = host.app.keymap().clone();
        let mut look = |host: &mut livspeil_ui_core::TestHost, force| {
            for event in watch.poll(&mut host.app, force) {
                settings_changed(&mut host.app, mounted.live, &event);
                let _ = apply_config_event(&mut host.app, &keymap, event);
            }
            host.run_until_idle(300);
        };
        let size = |host: &livspeil_ui_core::TestHost| {
            host.app.theme().tokens.components.picker.search.icon_size
        };
        look(&mut host, true);
        assert!((size(&host) - 28.0).abs() < 0.1);
        std::fs::write(&file, format!("{good}icon_size = 30\n")).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(300));
        look(&mut host, false);
        assert!((size(&host) - 28.0).abs() < 0.1, "the last good one stays");
        assert_eq!(mounted.toasts.read(&host.app).active().len(), 1, "told");
        let said = host.app.dump_scene(host.scene().expect("a frame"));
        assert!(said.contains("Settings not applied"), "{said}");
        let why = "theme.toml:3:1: `icon_size` is set twice";
        assert!(said.contains(why), "{said}");
        // Put right, it applies at once and the notice goes.
        std::fs::write(&file, good.replace("28", "30")).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(300));
        look(&mut host, false);
        assert!((size(&host) - 30.0).abs() < 0.1);
        assert!(mounted.toasts.read(&host.app).active().is_empty());
    }
}
