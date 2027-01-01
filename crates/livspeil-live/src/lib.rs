// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Live Mode as an app (`specs/desk.md`): the model of
//! `livspeil-desk` shown over a black backdrop, with its window frames,
//! keys, motion and rules.
//!
//! Started by `livspeil try` or `livspeil wake` (D98), it runs one of three
//! ways (D87, D89): augmented (a window with sample clients, macOS and
//! Linux), `--nested` (a Wayland compositor in a window, Linux) and
//! `--session` (the real session, Linux). The desktop is the same in all.
//!
//! # How the parts fit
//!
//! - [`client`]: programs on the desktop, behind a message boundary. A
//!   [`Client`] only asks: it puts desk `Request`s in an [`Outbox`] and is
//!   told [`ClientEvent`]s (opened, configure, close requested, closed).
//!   [`Blank`] is the sample client; in nested mode each Wayland client is
//!   one more `Client`, an adapter to the Floor.
//! - [`Live`] holds the `livspeil-desk` model and the clients. It sends the
//!   person's commands to the model, carries the model's events to the
//!   clients and their requests back through policy, and contains a client
//!   that panics (its windows close without asking it).
//! - [`mount`] makes the desktop the app's root view: one view per window
//!   with the frame drawn by Live (title bar of [`TITLE_BAR`], arrange and
//!   close, eight resize edges; only the buttons over an app's own toolbar
//!   for a window of the Unified style, D126), one group per workspace, the strip of
//!   workspace dots, notices (toasts), the keys of [`MOD`], and the motion
//!   (styles from the `windows` and `workspaces` motion scopes). Window
//!   rules come from [`rules_path`] and are reloaded while it runs.
//! - The shell (`livspeil-shell`: the menubar, the launcher mod+Space opens)
//!   hears of the desktop and asks for changes by messages only. Live starts
//!   the apps it asks for ([`Live::start_apps_with`]) through a hook that
//!   nested Live sets, and none in augmented Live.
//! - `nested` (Linux): runs the Floor's protocol server, turns its
//!   messages into windows, pictures and input, and spawns clients.
//! - `session` (Linux): draws a frame into one of the scanout buffers
//!   the Floor lends for `--session`, and presents it once the GPU is
//!   done (desk spec slice T1); the session host drives it.
//!
//! # Rules it keeps
//!
//! - A client never changes the desktop directly, and never blocks it: a
//!   failing client is cut off, the rest go on.
//! - Motion never makes input wait, nothing started by a key overshoots,
//!   and Reduce Motion keeps the fades (`DESIGN.md`).
//! - What the model says is what is shown: every move ends exactly on the
//!   model's rect, and a window the model has closed (or sent away) is
//!   only seen while it leaves, and takes no input.

#![forbid(unsafe_code)]

pub mod builtin;
pub mod client;
pub mod config;
mod drawing;
mod fade;
#[cfg(target_os = "linux")]
pub mod floor_report;
mod frame;
mod keys;
pub mod live;
pub mod log_ring;
mod log_text;
pub mod mode;
#[cfg(target_os = "linux")]
pub mod nested;
#[cfg(target_os = "linux")]
mod no_room;
#[cfg(target_os = "linux")]
mod pictures;
pub mod pointer;
pub mod releases;
mod root;
pub mod sample_menus;
pub mod screen;
pub mod seat;
#[cfg(target_os = "linux")]
pub mod session;
#[cfg(target_os = "linux")]
mod session_environment;
#[cfg(target_os = "linux")]
pub mod session_gpu;
#[cfg(target_os = "linux")]
pub mod session_host;
#[cfg(target_os = "linux")]
pub mod session_input;
pub mod settings;
pub mod settings_exports;
pub mod settings_store;
mod stage;
#[cfg(target_os = "linux")]
pub mod stop;
mod view;

use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;

use livspeil_desk::{RULES_FILE, Rules};
use livspeil_shell::{Clock, Shell};
use livspeil_ui_core::{App, Model};
use livspeil_ui_theme::{ConfigEvent, config_dir};
use livspeil_ui_widgets::Env;

pub use builtin::{Builtin, Home, Poke};
pub use client::{Blank, ButtonsPlace, Client, ClientEvent, Configure, Outbox, SAMPLE_APP};
pub use frame::{TITLE_BAR, UNIFIED_BAR};
pub use keys::MOD;
pub use live::{Live, OverlayLayer};

/// Which host owns the desktop's external client boundary.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HostMode {
    /// A normal application window with a built-in sample client.
    Augmented,
    /// A Wayland compositor inside a host window.
    Nested,
    /// The real Linux seat and DRM output.
    Session,
}

impl HostMode {
    fn modifier(self) -> &'static str {
        match self {
            HostMode::Session => "super",
            HostMode::Augmented | HostMode::Nested => MOD,
        }
    }

    /// mod+Enter opens a sample window: in augmented and nested Live, not
    /// on the real seat.
    pub(crate) fn has_sample(self) -> bool {
        !matches!(self, HostMode::Session)
    }
}

/// The tag `rules.toml` is watched under.
pub const RULES_TAG: &str = "desk-rules";

/// What [`mount`] built.
#[derive(Debug, Clone)]
pub struct Mounted {
    /// The desktop and its clients.
    pub live: Model<Live>,
    /// Where a host leaves the facts the Debug mode shows.
    pub modes: mode::Modes,
    /// The shell: the menubar and the launcher, with no apps yet
    /// ([`Mounted::set_apps`]).
    pub shell: Shell,
    /// The desktop's toasts (notices, the release offer).
    pub toasts: livspeil_ui_core::View<livspeil_ui_widgets::Toasts>,
    /// On the seat, the view that draws the pointer (notified when the
    /// cursor plane takes it over).
    pub pointer: Option<livspeil_ui_core::EntityId>,
}

impl Mounted {
    /// The apps in `catalog` and the ones built into Live are the ones that
    /// can be started, and the shell offers them.
    pub fn set_apps(&self, app: &mut App, catalog: livspeil_apps::Catalog) {
        let catalog = self.live.update(app, |l, _| {
            l.set_apps(catalog);
            l.apps().clone()
        });
        self.shell.set_apps(app, catalog);
    }

    /// Show the menus of apps, read from the session bus. The host calls
    /// [`Shell::hear_app_menus`] after `wake`.
    pub fn show_app_menus(&self, app: &mut App, wake: impl Fn() + Send + Sync + 'static) {
        use livspeil_app_menus::{Bus, start};
        match start(Bus::Session, wake) {
            Ok(service) => self.shell.set_app_menus(app, service),
            Err(error) => tracing::warn!(%error, "apps' menus are not shown"),
        }
    }

    /// Open the launcher, or close it, as its key does.
    pub fn show_launcher(&self, app: &mut App, open: bool) {
        live::show_launcher(app, self.live, self.shell, open);
    }
}

/// The width of the host window's own buttons at the left of an inset (the
/// macOS traffic lights).
const LIGHTS: f32 = 72.0;

/// Make `live` the app's root view, with the desktop's keys added to the
/// keymap. `inset` is kept free at the top (the host window's buttons).
pub fn mount(app: &mut App, env: &Env, live: Live, inset: f32) -> Mounted {
    mount_for_mode(app, env, live, inset, HostMode::Augmented)
}

/// Make `live` the app's root view with the policy for `mode`.
pub fn mount_for_mode(
    app: &mut App,
    env: &Env,
    mut live: Live,
    inset: f32,
    mode: HostMode,
) -> Mounted {
    live.set_host(mode);
    live.set_family_check(config::family_check(env));
    // The sample window is an app where sample clients exist; the launch
    // key and the catalog count its windows together.
    let launched = Rc::new(Cell::new(1));
    live.add_builtin(client::sample_app(Rc::clone(&launched)));
    let mut keymap = app.keymap().clone();
    keymap.extend(&livspeil_ui_widgets::keymap());
    keymap.extend(&keys::host_keymap(mode));
    app.set_keymap(keymap);
    // Holding a key repeats only moves, focus moves, workspace steps and
    // resizes; fill, close and the rest happen once per press.
    for action in keys::actions() {
        app.set_action_repeats(action, keys::repeats(action));
    }
    let live = app.new_model(live);
    // System notices, in the widget overlay: the desktop's and the shell's.
    let toasts = livspeil_ui_widgets::Toasts::new(env, app);
    let end = live.update(app, |l, _| l.connect_shell());
    let lights = if inset > 0.0 { LIGHTS } else { 0.0 };
    let shell = Shell::mount(app, env, end, toasts, Clock::system(), lights);
    let drawing = app.new_model(drawing::Drawing::default());
    let repeat = Rc::new(Cell::new(false));
    let desktop =
        view::DesktopView::new(live, env.clone(), inset, drawing, repeat.clone(), launched);
    let desktop = app.new_view(desktop);
    // The modes draw the desktop, whole or shrunk beside their panels; the
    // widget root above adds the overlay layer menus open in.
    let modes = mode::Modes::default();
    let staged = mode::ModeView::new(app, env, live, desktop, modes.clone(), mode.modifier());
    let staged = app.new_view(staged);
    let widgets = env.root(app, staged);
    // On the seat no outer desktop draws a pointer: Live does, above all.
    let pointer = matches!(mode, HostMode::Session)
        .then(|| app.new_view(pointer::SeatPointer::new(widgets, live)));
    let keys = root::Keys {
        env: env.clone(),
        live,
        modes: staged,
        shell,
        repeat,
    };
    let root = app.new_view(match pointer {
        Some(seat) => root::LiveRoot::new(seat, keys),
        None => root::LiveRoot::new(widgets, keys),
    });
    app.set_root(root);
    desktop.update(app, |d, cx| {
        d.set_toasts(toasts);
        d.set_shell(cx, shell);
        cx.notify();
    });
    // An app has the keyboard while keys reach the desktop, or do again once
    // the open menu closes. An app that lost it to a menu would hear what is
    // chosen there over the session bus first, and not do it: Electron asks
    // which of its windows has the keyboard (D122).
    let menus = env.clone();
    app.observe_focus(live.id(), move |app| {
        let to_desktop = app
            .find("desktop")
            .is_none_or(|desktop| menus.keys_return_to(app, desktop));
        live.update(app, |l, _| l.interface_has_keyboard(!to_desktop));
    });
    // Once laid out, the desktop takes the keyboard so its keys work.
    app.animate(desktop.id(), "focus", |app, _| {
        let Some(root) = app.find("desktop") else {
            return true;
        };
        if app.focused().is_none() {
            app.focus(root);
        }
        false
    });
    Mounted {
        live,
        modes,
        shell,
        toasts,
        pointer: pointer.map(|view| view.id()),
    }
}

/// `rules.toml`: in `livspeil/desk/` beside the UI's config folder.
#[must_use]
pub fn rules_path() -> Option<PathBuf> {
    let ui = config_dir()?;
    Some(ui.parent()?.join("desk").join(RULES_FILE))
}

/// Read the rules at `path` into `live`. Problems are printed on stderr
/// and shown as a notice. A missing file is no rules.
pub fn load_rules(live: &mut Live, path: &std::path::Path) {
    match std::fs::read_to_string(path) {
        Ok(text) => apply_rules(live, Some(&text)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => {
            let text = format!("{}: {e}", path.display());
            tracing::warn!(error = %text, "window rules could not be loaded");
            live.notify(rules_notice(text));
        }
    }
}

/// The notice for a problem with the rules file.
fn rules_notice(text: String) -> live::Notice {
    live::Notice::Show {
        topic: live::Topic::Rules,
        title: Some("Window rules not applied"),
        text,
        sticky: true,
    }
}

/// Apply the rules file `contents` (`None`: it is gone, so no rules). A
/// file that does not parse leaves the rules as they were and says why,
/// with its line and column, on stderr and in a notice that stays until a
/// later version parses.
fn apply_rules(live: &mut Live, contents: Option<&str>) {
    let rules = match contents.map(Rules::parse) {
        None => Rules::default(),
        Some(Ok(rules)) => rules,
        Some(Err(e)) => {
            tracing::warn!(error = %e, "window rules could not be parsed");
            live.notify(rules_notice(e.to_string()));
            return;
        }
    };
    let problems = live.set_rules(rules);
    for p in &problems {
        tracing::warn!(error = %p, file = RULES_FILE, "window rule was rejected");
    }
    live.notify(if problems.is_empty() {
        live::Notice::Clear(live::Topic::Rules)
    } else {
        let lines: Vec<String> = problems
            .iter()
            .map(|p| format!("{RULES_FILE}: {p}"))
            .collect();
        rules_notice(lines.join("\n"))
    });
}

/// Apply a changed `rules.toml` (a config event under [`RULES_TAG`]); a
/// file that cannot be read leaves the rules as they were and says why in
/// a notice, which the next version that parses clears. Other events are
/// left alone.
pub fn rules_changed(app: &mut App, live: Model<Live>, event: &ConfigEvent) {
    let ConfigEvent::Raw {
        tag: RULES_TAG,
        contents,
    } = event
    else {
        return;
    };
    live.update(app, |l, cx| {
        cx.notify();
        apply_rules(l, contents.as_deref());
    });
}
