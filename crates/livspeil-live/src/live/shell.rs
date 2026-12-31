// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The core's side of the messages with the shell (D121,
//! `livspeil-shell-messages`): the desktop in, changes out; asks in, desktop
//! commands out.

use std::collections::BTreeSet;

use livspeil_desk::{Actor, Command, Desktop, Event, Surface, SurfaceId, WorkspaceId};
use livspeil_shell::Shell;
use livspeil_shell_messages::{
    Ask, Change, CoreEnd, Edge, Entry, Refusal, Screen, ShellEnd, State, Window, WindowAsk,
    WindowPlace, Workspace, arrange_entries, channel,
};
use livspeil_ui_core::{App, Model};

use super::Live;

/// What is to be told to the shell, and the end it goes through.
pub(super) struct Port {
    end: CoreEnd,
    /// Windows that may be different since the shell was last told.
    windows: BTreeSet<SurfaceId>,
    /// So may the workspaces, and which window is on which.
    workspaces: bool,
    /// The room it keeps at the top and at the bottom of the screen.
    rooms: Rooms,
    /// The edge the pointer went to over a fullscreen window, while it is
    /// still in the room there.
    revealed: Option<Edge>,
    /// The launcher is open.
    launcher: bool,
}

/// What is kept free of windows at the edges of the screen.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Rooms {
    pub(crate) top: f32,
    pub(crate) bottom: f32,
}

impl Rooms {
    fn at(&mut self, edge: Edge) -> &mut f32 {
        match edge {
            Edge::Top => &mut self.top,
            Edge::Bottom => &mut self.bottom,
        }
    }

    /// The edge whose room a pointer at `y` of a screen `height` high is in.
    fn edge_at(self, y: f32, height: f32) -> Option<Edge> {
        if y < self.top {
            Some(Edge::Top)
        } else if self.bottom > 0.0 && y >= height - self.bottom {
            Some(Edge::Bottom)
        } else {
            None
        }
    }
}

impl Port {
    fn connect(desktop: &Desktop, starts_apps: bool) -> (Port, ShellEnd) {
        let state = State {
            starts_apps,
            ..state(desktop)
        };
        let (end, shell) = channel(state);
        let port = Port {
            end,
            windows: BTreeSet::new(),
            workspaces: false,
            rooms: Rooms::default(),
            revealed: None,
            launcher: false,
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
            // The focus itself is told as it is, whatever happened.
            Event::Focus(Some(id)) => {
                self.windows.insert(id);
            }
            Event::Focus(None) | Event::CloseRequested { .. } => {}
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
        let mut screen = screen(desktop);
        self.revealed = self.revealed.filter(|_| screen.fullscreen.is_some());
        screen.revealed = self.revealed;
        changes.push(Change::Screen(screen));
        self.end.tell(changes);
    }
}

/// The desktop as the shell knows it, but for what is not the desktop's: the
/// pointer, the launcher and the apps that can be started.
fn state(desktop: &Desktop) -> State {
    let (all, shown) = workspaces(desktop);
    State {
        screen: screen(desktop),
        windows: all_windows(desktop).map(window).collect(),
        workspaces: all,
        shown,
        focus: desktop.focus(),
        launcher: false,
        starts_apps: false,
    }
}

/// Every window, in the order they were opened.
pub(super) fn all_windows(desktop: &Desktop) -> impl Iterator<Item = &Surface> {
    let shown = (0..desktop.workspaces().len()).flat_map(|index| desktop.stack_on(index));
    let mut all: Vec<&Surface> = shown.chain(desktop.minimized()).collect();
    all.sort_by_key(|s| s.opened());
    all.into_iter()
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
        minimized: surface.is_minimized(),
        last_used: surface.last_used(),
        attention: surface.wants_attention(),
        menu: surface.menu().cloned(),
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
        revealed: None,
    }
}

/// The desktop command that does `ask`; `None` when it is so already, or
/// not the desktop's to do.
fn command(desktop: &Desktop, ask: &Ask) -> Result<Option<Command>, Refusal> {
    let position = |id: WorkspaceId| {
        let position = desktop.workspaces().iter().position(|w| w.id() == id);
        position.ok_or(Refusal::Gone)
    };
    let shown = |id: WorkspaceId| match position(id)? {
        index if index == desktop.shown_workspace() => Ok(()),
        _ => Err(Refusal::NotShown),
    };
    Ok(Some(match *ask {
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
        Ask::Reserve(..)
        | Ask::CloseApp(_)
        | Ask::ShowLauncher(_)
        | Ask::Start(_)
        | Ask::LogOut => return Ok(None),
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
                WindowAsk::Minimize => Command::Minimize(id),
                WindowAsk::Close => Command::Close(id),
            }
        }
    }))
}

/// Open the launcher, or close it, and whether it was open. What the shell
/// asked before comes first, and it hears of this at once: the next key is
/// already the launcher's, or the desktop's again.
pub(crate) fn show_launcher(app: &mut App, live: Model<Live>, shell: Shell, open: bool) -> bool {
    let was = live.update(app, |l, _| {
        l.hear_shell();
        l.set_launcher(open)
    });
    shell.hear(app);
    was
}

impl Live {
    /// Connect the shell: it hears of the desktop as it is now, and then of
    /// what changes. One that was connected before hears nothing more.
    #[must_use]
    pub fn connect_shell(&mut self) -> ShellEnd {
        let (port, shell) = Port::connect(&self.desktop, self.starter.can());
        self.shell = Some(port);
        shell
    }

    /// Do what the shell asked, each answered after what it changed is told.
    pub fn hear_shell(&mut self) {
        while let Some((id, ask)) = self.shell.as_mut().and_then(|p| p.end.next_ask()) {
            let result = self.do_ask(Actor::Shell, &ask);
            if let Err(refusal) = &result {
                tracing::debug!(%refusal, ?ask, "the shell's request is refused");
            }
            if let Some(port) = &mut self.shell {
                port.end.answer(id, result);
            }
        }
    }

    /// Do `ask` for `actor`: the shell, or the person through a menu of the
    /// core's own that offers the same.
    pub(crate) fn do_ask(&mut self, actor: Actor, ask: &Ask) -> Result<(), Refusal> {
        match ask {
            Ask::Reserve(edge, room) => {
                if let Some(port) = &mut self.shell {
                    *port.rooms.at(*edge) = f32::from(*room);
                }
            }
            Ask::CloseApp(id) => self.close_app(actor, *id)?,
            Ask::ShowLauncher(open) => {
                self.set_launcher(*open);
            }
            Ask::Start(app) => self.start_app(app)?,
            Ask::LogOut => self.request_quit(),
            _ => {}
        }
        match command(&self.desktop, ask)? {
            Some(command) => self.command_by(actor, command).map_err(Refusal::Desk),
            None => Ok(()),
        }
    }

    /// Ask every window of the app of `id` to close. Without an id of its
    /// own an app has the one window.
    fn close_app(&mut self, actor: Actor, id: SurfaceId) -> Result<(), Refusal> {
        let app = self.desktop.surface(id).ok_or(Refusal::Gone)?.app_id();
        let its = all_windows(&self.desktop)
            .filter(|s| s.id() == id || (!app.is_empty() && s.app_id() == app));
        let its: Vec<SurfaceId> = its.map(Surface::id).collect();
        for id in its {
            // One may close another with it.
            if self.desktop.surface(id).is_some() {
                let closed = self.command_by(actor, Command::Close(id));
                closed.map_err(Refusal::Desk)?;
            }
        }
        Ok(())
    }

    /// Whether the launcher is open: the core's word, which the shell follows.
    #[must_use]
    pub fn launcher_is_open(&self) -> bool {
        self.shell.as_ref().is_some_and(|port| port.launcher)
    }

    /// Open the launcher, or close it, and whether it was open. Without a
    /// shell there is none.
    fn set_launcher(&mut self, open: bool) -> bool {
        let Some(port) = &mut self.shell else {
            return false;
        };
        port.end.tell(vec![Change::Launcher(open)]);
        std::mem::replace(&mut port.launcher, open)
    }

    /// Tell the shell that apps can be started, or no longer.
    pub(super) fn tell_starts_apps(&mut self) {
        let can = self.starter.can();
        if let Some(port) = &mut self.shell {
            port.end.tell(vec![Change::StartsApps(can)]);
        }
    }

    /// What the arrange button of window `id` offers.
    pub(crate) fn arrange_entries(&self, id: SurfaceId) -> Vec<Entry> {
        let window = self.desktop.surface(id).map(window);
        window.map_or_else(Vec::new, |w| arrange_entries(&state(&self.desktop), &w))
    }

    /// The room the shell keeps at the edges of a screen `height` high: at
    /// most a quarter of it at each, and none without a shell.
    pub(crate) fn reserved(&self, height: f32) -> Rooms {
        let most = height.max(0.0) / 4.0;
        let rooms = self.shell.as_ref().map_or_else(Rooms::default, |p| p.rooms);
        Rooms {
            top: rooms.top.min(most),
            bottom: rooms.bottom.min(most),
        }
    }

    /// Whether a window covers the whole screen.
    pub(crate) fn is_covered(&self) -> bool {
        screen(&self.desktop).fullscreen.is_some()
    }

    /// The pointer is at `y` of the screen, or gone, or an app holds it (a game
    /// that scrolls at the edges). At the top or the bottom edge over a
    /// fullscreen window it calls out what the shell keeps there, until it
    /// leaves that room again. Whether that is different now, and the desktop
    /// to be drawn again.
    pub(crate) fn reveal(&mut self, y: Option<f32>) -> bool {
        let height = self.desktop.output().bottom();
        let Some(port) = &mut self.shell else {
            return false;
        };
        let was = port.revealed;
        // The last pixel of the screen calls it out, and all of its room keeps
        // it there.
        let line = Rooms {
            top: port.rooms.top.min(1.0),
            bottom: port.rooms.bottom.min(1.0),
        };
        let now = y.filter(|_| screen(&self.desktop).fullscreen.is_some());
        port.revealed = now.and_then(|y| {
            let stays = port.rooms.edge_at(y, height).filter(|e| Some(*e) == was);
            stays.or_else(|| line.edge_at(y, height))
        });
        let new = port.revealed != was;
        if new {
            port.tell(&self.desktop);
        }
        new
    }
}

#[cfg(test)]
mod tests;
