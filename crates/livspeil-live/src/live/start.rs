// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Starting apps, which the shell asks for by their id: installed apps as
//! programs, and the apps built into Live in its process ([`crate::builtin`]).

use std::rc::Rc;

use livspeil_apps::{AppEntry, Catalog};
use livspeil_desk::{ClientId, Command, Launch, SurfaceId};
use livspeil_shell_messages::Refusal;
use livspeil_ui_core::{App, EntityId, Model};
use livspeil_ui_widgets::Env;

use super::Live;
use super::shell::all_windows;
use crate::HostMode;
use crate::builtin::{Builtin, Home, Poke};
use crate::log_text::command_for_log;

/// The terminal a `Terminal=true` app runs in, with its argument before
/// the app's command.
const TERMINAL: [&str; 2] = ["alacritty", "-e"];

/// Starts a command: given the program and its arguments.
type Start = Rc<dyn Fn(&[String]) -> std::io::Result<()>>;

/// The apps there are, and how one is started. Live does not start programs
/// itself: whoever runs it says how ([`Live::start_apps_with`]). Nested Live
/// starts them as clients of its socket; augmented Live has no way, because a
/// real app would open on the desktop Live runs in.
///
/// The apps built into Live start in every host, once they are asked for
/// and Live has the app to make them in ([`Live::run_builtins`]).
#[derive(Default)]
pub(super) struct Starter {
    apps: Catalog,
    start: Option<Start>,
    builtins: Vec<Builtin>,
    /// The built-in apps that run.
    running: Vec<Running>,
    /// The built-in apps asked for, to start.
    asked: Vec<String>,
    /// Notified when the settings files were read again
    /// ([`Home::settings_read`]), once a built-in app made it.
    settings_read: Option<EntityId>,
}

/// A built-in app that runs.
struct Running {
    id: String,
    client: ClientId,
    /// What its views and models are released with.
    owner: EntityId,
}

impl Starter {
    pub(super) fn can(&self) -> bool {
        self.start.is_some()
    }

    /// The built-in app `id`, if it exists in `host`.
    fn builtin(&self, id: &str, host: HostMode) -> Option<&Builtin> {
        let mut here = self.builtins.iter().filter(|b| b.exists_in(host));
        here.find(|b| b.entry().id == id)
    }

    /// Start the installed app `id`.
    fn start(&mut self, id: &str) -> Result<(), Refusal> {
        let start = self.start.as_ref().ok_or(Refusal::NotHere)?;
        self.apps.refresh();
        let argv = command(self.apps.get(id).ok_or(Refusal::NotInstalled)?);
        start(&argv).map_err(|error| {
            tracing::warn!(command = %command_for_log(&argv), %error, "cannot start application");
            Refusal::NotStarted(error.to_string())
        })
    }
}

/// The command that starts `app`: its `Exec`, inside [`TERMINAL`] when it
/// runs in a terminal.
fn command(app: &AppEntry) -> Vec<String> {
    let terminal = TERMINAL.iter().filter(|_| app.terminal);
    let terminal = terminal.map(|part| (*part).to_owned());
    terminal.chain(app.exec.iter().cloned()).collect()
}

impl Live {
    /// The apps that can be started: those of `apps` and the built-in ones.
    pub fn set_apps(&mut self, apps: Catalog) {
        self.starter.apps = apps.with_builtin(self.builtin_apps());
    }

    /// The apps that can be started, built-in ones among them.
    #[must_use]
    pub fn apps(&self) -> &Catalog {
        &self.starter.apps
    }

    /// Offer `builtin`, an app built into Live, in every host; one with the
    /// same id is replaced.
    pub fn add_builtin(&mut self, builtin: Builtin) {
        let builtins = &mut self.starter.builtins;
        builtins.retain(|b| b.entry().id != builtin.entry().id);
        builtins.push(builtin);
        self.offer_builtins();
    }

    /// The entries of the apps built into Live that exist in its host.
    fn builtin_apps(&self) -> Vec<AppEntry> {
        let builtins = self
            .starter
            .builtins
            .iter()
            .filter(|b| b.exists_in(self.host));
        builtins.map(|b| b.entry().clone()).collect()
    }

    /// The built-in apps of `host` are offered from now on.
    pub(super) fn offer_builtins(&mut self) {
        let apps = std::mem::take(&mut self.starter.apps);
        self.set_apps(apps);
    }

    /// Start apps with `start`, given the program and its arguments. Before
    /// that none can be started.
    pub fn start_apps_with(&mut self, start: impl Fn(&[String]) -> std::io::Result<()> + 'static) {
        self.starter.start = Some(Rc::new(start));
        self.tell_starts_apps();
    }

    /// Start the app `id`. A built-in one starts once Live has the app to
    /// make it in ([`Live::run_builtins`]); one that runs is focused, unless
    /// it starts anew each time.
    pub(super) fn start_app(&mut self, id: &str) -> Result<(), Refusal> {
        let Some(builtin) = self.starter.builtin(id, self.host) else {
            return self.starter.start(id);
        };
        let anew = builtin.starts_anew();
        if !anew && let Some(window) = self.builtin_window(id) {
            return self.command(Command::Focus(window)).map_err(Refusal::Desk);
        }
        if anew || !self.starter.asked.iter().any(|a| a == id) {
            self.starter.asked.push(id.to_owned());
        }
        Ok(())
    }

    /// The window of the built-in app `id` that was opened last, if it runs.
    fn builtin_window(&self, id: &str) -> Option<SurfaceId> {
        let running = self.starter.running.iter().find(|r| r.id == id)?;
        let windows = all_windows(&self.desktop).filter(|s| s.owner() == running.client);
        windows.last().map(|s| s.id())
    }

    /// End the built-in apps whose last window has closed, releasing what
    /// they made, and start those asked for, in `app`; `live` is this. Live's
    /// view calls it whenever it brings itself up to date.
    pub(crate) fn run_builtins(&mut self, app: &mut App, env: &Env, live: Model<Live>) {
        let desktop = &self.desktop;
        let (ended, running): (Vec<Running>, Vec<Running>) =
            std::mem::take(&mut self.starter.running)
                .into_iter()
                .partition(|r| !all_windows(desktop).any(|s| s.owner() == r.client));
        self.starter.running = running;
        for run in ended {
            self.disconnect(run.client);
            app.release(run.owner);
        }
        for id in std::mem::take(&mut self.starter.asked) {
            self.start_builtin(app, env, live, &id);
        }
    }

    fn start_builtin(&mut self, app: &mut App, env: &Env, live: Model<Live>, id: &str) {
        let Some(builtin) = self.starter.builtin(id, self.host).cloned() else {
            return;
        };
        let owner = app.new_model(()).id();
        let settings_read = *self
            .starter
            .settings_read
            .get_or_insert_with(|| app.new_model(()).id());
        let poke = Poke::new(live);
        let mut home = Home::new(app, env, self.host, owner, settings_read, poke.clone());
        let client = builtin.start(&mut home);
        match self.launch(Launch::User, client) {
            Ok(client) => {
                poke.connected(client);
                self.starter.running.push(Running {
                    id: id.to_owned(),
                    client,
                    owner,
                });
            }
            Err(_) => app.release(owner),
        }
    }

    /// What built-in apps watch to hear that the settings files were read
    /// again, once one has started.
    pub(crate) fn settings_read(&self) -> Option<EntityId> {
        self.starter.settings_read
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terminal_apps_run_in_alacritty() {
        let entry = "[Desktop Entry]\nType=Application\nName=htop\nExec=htop -d 10\n";
        let mut htop = livspeil_apps::parse("htop.desktop", entry).unwrap();
        assert_eq!(command(&htop), ["htop", "-d", "10"]);
        htop.terminal = true;
        assert_eq!(command(&htop), ["alacritty", "-e", "htop", "-d", "10"]);
    }
}
