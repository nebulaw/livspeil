// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Starting installed apps, which the shell asks for by their id.

use std::rc::Rc;

use livspeil_apps::{AppEntry, Catalog};
use livspeil_shell_messages::Refusal;

use super::Live;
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
#[derive(Default)]
pub(super) struct Starter {
    apps: Catalog,
    start: Option<Start>,
}

impl Starter {
    pub(super) fn can(&self) -> bool {
        self.start.is_some()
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
    /// The apps that can be started.
    pub fn set_apps(&mut self, apps: Catalog) {
        self.starter.apps = apps;
    }

    /// Start apps with `start`, given the program and its arguments. Before
    /// that none can be started.
    pub fn start_apps_with(&mut self, start: impl Fn(&[String]) -> std::io::Result<()> + 'static) {
        self.starter.start = Some(Rc::new(start));
        self.tell_starts_apps();
    }

    pub(super) fn start_app(&mut self, id: &str) -> Result<(), Refusal> {
        self.starter.start(id)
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
