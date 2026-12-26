// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The core's side of the messages with the shell (D121,
//! `livspeil-shell-messages`): the desktop in, changes out; asks in, desktop
//! commands out.

use std::collections::BTreeSet;

use livspeil_desk::{Actor, Command, Desktop, Event, Surface, SurfaceId, WorkspaceId};
use livspeil_shell_messages::{
    Ask, Change, CoreEnd, Refusal, Screen, ShellEnd, State, Window, WindowAsk, WindowPlace,
    Workspace, channel,
};

use super::Live;

/// What is to be told to the shell, and the end it goes through.
pub(super) struct Port {
    end: CoreEnd,
    /// Windows that may be different since the shell was last told.
    windows: BTreeSet<SurfaceId>,
    /// So may the workspaces, and which window is on which.
    workspaces: bool,
}

impl Port {
    fn connect(desktop: &Desktop) -> (Port, ShellEnd) {
        let (all, shown) = workspaces(desktop);
        let (end, shell) = channel(State {
            screen: screen(desktop),
            windows: all_windows(desktop).map(window).collect(),
            workspaces: all,
            shown,
            focus: desktop.focus(),
        });
        let port = Port {
            end,
            windows: BTreeSet::new(),
            workspaces: false,
        };
        (port, shell)
    }

    /// `event` happened: what it is about is told next.
    pub(super) fn note(&mut self, event: &Event) {
        match *event {
            Event::Opened(id) | Event::Changed(id) | Event::Closed { surface: id, .. } => {
                self.windows.insert(id);
            }
            Event::Workspaces => self.workspaces = true,
            // The focus is told as it is, whatever happened.
            Event::Focus(_) | Event::CloseRequested { .. } => {}
        }
    }

    /// Tell what is different now. Moving a window tells nothing.
    pub(super) fn tell(&mut self, desktop: &Desktop) {
        let mut changes = Vec::new();
        if std::mem::take(&mut self.workspaces) {
            let (all, shown) = workspaces(desktop);
            changes.push(Change::Workspaces { all, shown });
            self.windows.extend(all_windows(desktop).map(Surface::id));
        }
        let touched = std::mem::take(&mut self.windows).into_iter();
        changes.extend(touched.map(|id| match desktop.surface(id) {
            Some(surface) => Change::Window(window(surface)),
            None => Change::Closed(id),
        }));
        changes.push(Change::Focus(desktop.focus()));
        changes.push(Change::Screen(screen(desktop)));
        self.end.tell(changes);
    }
}

fn all_windows(desktop: &Desktop) -> impl Iterator<Item = &Surface> {
    (0..desktop.workspaces().len()).flat_map(|index| desktop.stack_on(index))
}

fn window(surface: &Surface) -> Window {
    Window {
        id: surface.id(),
        app: surface.app_id().to_owned(),
        title: surface.title().to_owned(),
        workspace: surface.workspace(),
        place: match surface.state() {
            livspeil_desk::WindowState::Floating => WindowPlace::Floating,
            livspeil_desk::WindowState::Tiled => WindowPlace::Tiled,
            livspeil_desk::WindowState::Filled { .. } => WindowPlace::Filled,
            livspeil_desk::WindowState::Fullscreen { .. } => WindowPlace::Fullscreen,
        },
        attention: surface.wants_attention(),
    }
}

fn workspaces(desktop: &Desktop) -> (Vec<Workspace>, WorkspaceId) {
    let all: Vec<Workspace> = (desktop.workspaces().iter())
        .map(|w| Workspace {
            id: w.id(),
            layout: w.layout(),
        })
        .collect();
    let shown = desktop.workspaces()[desktop.shown_workspace()].id();
    (all, shown)
}

fn screen(desktop: &Desktop) -> Screen {
    Screen {
        output: desktop.output(),
        area: desktop.area(),
        fullscreen: desktop.stack().find(|s| s.is_fullscreen()).map(Surface::id),
    }
}

/// The command that does `ask`; `None` when it is so already.
fn command(desktop: &Desktop, ask: Ask) -> Result<Option<Command>, Refusal> {
    let position = |id: WorkspaceId| {
        let position = desktop.workspaces().iter().position(|w| w.id() == id);
        position.ok_or(Refusal::Gone)
    };
    let shown = |id: WorkspaceId| match position(id)? {
        index if index == desktop.shown_workspace() => Ok(()),
        _ => Err(Refusal::NotShown),
    };
    Ok(Some(match ask {
        Ask::ShowWorkspace(id) => Command::ShowWorkspace(position(id)?),
        Ask::AddWorkspace => Command::AddWorkspace,
        Ask::RemoveWorkspace(id) => {
            shown(id)?;
            Command::RemoveWorkspace
        }
        Ask::SetLayout(id, layout) => {
            shown(id)?;
            Command::SetLayout(layout)
        }
        Ask::Window(id, ask) => {
            let now = window(desktop.surface(id).ok_or(Refusal::Gone)?).place;
            match ask {
                WindowAsk::Focus => Command::Focus(id),
                WindowAsk::Fill(on) if on == (now == WindowPlace::Filled) => return Ok(None),
                WindowAsk::Fill(true) => Command::Fill(id),
                WindowAsk::Fill(false) => Command::Restore(id),
                WindowAsk::Float(true) if now == WindowPlace::Floating => return Ok(None),
                WindowAsk::Float(false) if now == WindowPlace::Tiled => return Ok(None),
                WindowAsk::Float(_) => Command::ToggleFloat(id),
                WindowAsk::Fullscreen(on) if on == (now == WindowPlace::Fullscreen) => {
                    return Ok(None);
                }
                WindowAsk::Fullscreen(_) => Command::ToggleFullscreen(id),
                WindowAsk::Arrange(to) => Command::Arrange { surface: id, to },
                WindowAsk::SendTo(workspace) => Command::ToWorkspace {
                    surface: id,
                    index: position(workspace)?,
                },
                WindowAsk::Close => Command::Close(id),
            }
        }
    }))
}

impl Live {
    /// Connect the shell: it hears of the desktop as it is now, and then of
    /// what changes. One that was connected before hears nothing more.
    #[must_use]
    pub fn connect_shell(&mut self) -> ShellEnd {
        let (port, shell) = Port::connect(&self.desktop);
        self.shell = Some(port);
        shell
    }

    /// Do what the shell asked, each answered after what it changed is told.
    pub fn hear_shell(&mut self) {
        while let Some((id, ask)) = self.shell.as_mut().and_then(|p| p.end.next_ask()) {
            let result = match command(&self.desktop, ask) {
                Ok(Some(command)) => self
                    .command_by(Actor::Shell, command)
                    .map_err(Refusal::Desk),
                Ok(None) => Ok(()),
                Err(refusal) => Err(refusal),
            };
            if let Err(refusal) = &result {
                tracing::debug!(%refusal, ?ask, "the shell's request is refused");
            }
            if let Some(port) = &mut self.shell {
                port.end.answer(id, result);
            }
        }
    }
}

#[cfg(test)]
mod tests;
