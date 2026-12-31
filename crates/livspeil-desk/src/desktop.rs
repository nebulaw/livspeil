// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The desktop: its layers, workspaces, clients, surfaces and focus,
//! changed only by commands and requests that policy has checked.

use std::collections::VecDeque;

use crate::arrange::{self, Direction, GAP};
use crate::command::{Actor, Change, Command, Entry, Event, Launch, Origin, Reply, Request};
use crate::dwindle::{Dwindle, Full, Side};
use crate::error::Refused;
use crate::geometry::{Point, Rect, Size};
use crate::id::{ClientId, Handle, Slab, SurfaceId};
use crate::layer::{Layer, LayerId, LayerKind, default_stack};
use crate::places::Places;
use crate::rules::{Actions, OpenPosition, Placement, Rules};
use crate::surface::{MenuPlace, Role, Surface, WindowState, WindowStyle};
use crate::text::clean_text;
use crate::workspace::{Layout, Workspace, WorkspaceId};

/// Limits that keep one client from exhausting the desktop.
pub mod limits {
    use crate::geometry::Size;

    /// Clients connected at once.
    pub const CLIENTS: usize = 256;
    /// Surfaces one client may have at once.
    pub const SURFACES_PER_CLIENT: usize = 64;
    /// Bytes in a title or an application id.
    pub const TEXT: usize = 256;
    /// The smallest window, frame included.
    pub const MIN_WINDOW: Size = Size::new(200.0, 120.0);
    /// How much of a window stays on the workspace sideways, so it can
    /// always be grabbed again.
    pub const KEEP_VISIBLE: f32 = 64.0;
    /// How much of a window's top stays above the workspace's bottom edge
    /// (its title bar).
    pub const KEEP_TITLE: f32 = 36.0;
    /// Journal entries kept; older ones are dropped.
    pub const JOURNAL: usize = 1024;
    /// Workspaces at once.
    pub const WORKSPACES: usize = 32;
    /// Windows of one client that may still take the focus as they open
    /// (launches not yet spent: see [`super::Desktop::launched`]).
    pub const FOCUS_GRANTS: u8 = 8;
}

/// How far one nudge moves a floating window.
const NUDGE: f32 = 64.0;
/// Offset between windows opened one after another.
const CASCADE: f32 = 28.0;
/// Steps of the cascade before it starts over.
const CASCADE_STEPS: f32 = 6.0;
/// A window smaller than this share of the area (a quarter of its width
/// by a quarter of its height) is tiny: it opens at [`DEFAULT_OPEN`]
/// instead (an app that remembers a tile's size, say). Small dialogs above
/// it keep their size.
const TINY: f32 = 1.0 / 16.0;
/// The share of the area's width and height a tiny window opens at.
const DEFAULT_OPEN: f32 = 0.6;

struct Client {
    /// How many of its next windows may take the focus: one for each
    /// launch (the person started it, or a new app behind it) not spent
    /// by a window yet. At most [`limits::FOCUS_GRANTS`].
    focus_grants: u8,
    surfaces: Vec<SurfaceId>,
}

/// The desktop of one output.
pub struct Desktop {
    area: Rect,
    /// The whole output: the area and what the backend keeps around it
    /// (the workspace strip). Fullscreen windows cover it.
    output: Rect,
    layers: Vec<Layer>,
    workspaces: Vec<Workspace>,
    /// The position of the shown workspace.
    shown: usize,
    next_workspace: u32,
    clients: Slab<ClientId, Client>,
    surfaces: Slab<SurfaceId, Surface>,
    focus: Option<SurfaceId>,
    /// Counts openings and focus changes, to tell which came last.
    clock: u64,
    rules: Rules,
    /// Where each app's windows last floated.
    places: Places,
    events: VecDeque<Event>,
    journal: VecDeque<Entry>,
    /// While set, commands that change the layout are refused.
    layout_locked: bool,
}

impl std::fmt::Debug for Desktop {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Desktop")
            .field("area", &self.area)
            .field("workspaces", &self.workspaces.len())
            .field("shown", &self.shown)
            .field("clients", &self.clients.len())
            .field("surfaces", &self.surfaces.len())
            .field("focus", &self.focus)
            .finish_non_exhaustive()
    }
}

impl Desktop {
    /// An empty desktop whose workspace is `area`, with the default layers
    /// and one workspace.
    #[must_use]
    pub fn new(area: Rect) -> Self {
        Desktop {
            area,
            output: area,
            layers: default_stack(),
            workspaces: vec![Workspace::new(WorkspaceId(0))],
            shown: 0,
            next_workspace: 1,
            clients: Slab::default(),
            surfaces: Slab::default(),
            focus: None,
            clock: 0,
            rules: Rules::default(),
            places: Places::default(),
            events: VecDeque::new(),
            journal: VecDeque::new(),
            layout_locked: false,
        }
    }

    /// Where each app's windows last floated: the host keeps them between
    /// sessions.
    #[must_use]
    pub fn places(&self) -> &Places {
        &self.places
    }

    /// Start from `places` (what an earlier session remembered).
    pub fn set_places(&mut self, places: Places) {
        self.places = places;
    }

    /// The area windows are placed in.
    #[must_use]
    pub fn area(&self) -> Rect {
        self.area
    }

    /// Lock or unlock the layout: while locked, a person's commands that
    /// change it ([`Command::changes_layout`]) are refused with
    /// [`Refused::LayoutLocked`]. Clients' own requests still apply.
    pub fn set_layout_locked(&mut self, locked: bool) {
        self.layout_locked = locked;
    }

    /// Whether the layout is locked.
    #[must_use]
    pub fn layout_locked(&self) -> bool {
        self.layout_locked
    }

    /// Change the area (the output was resized). Tiles are laid out again,
    /// filled windows fill the new area and floating ones stay reachable.
    /// Tiles keep their splits even where a smaller area makes some of them
    /// smaller than [`limits::MIN_WINDOW`]; they grow back with the area,
    /// and no tile is added until one has room.
    pub fn set_area(&mut self, area: Rect) -> Result<(), Refused> {
        if !area.is_valid() {
            return Err(Refused::InvalidGeometry);
        }
        if area == self.area {
            return Ok(());
        }
        self.area = area;
        let ids: Vec<SurfaceId> = self.surfaces.iter().map(|(id, _)| id).collect();
        for id in ids {
            let Some(s) = self.surfaces.get(id) else {
                continue;
            };
            match s.state {
                WindowState::Filled { .. } => self.set_rect(id, area, None),
                // It covers the output, which did not change.
                WindowState::Fullscreen { .. } => {}
                WindowState::Floating => {
                    let size = fit(s.rect.size(), area);
                    let rect = Rect::from_parts(keep_reachable(s.rect.origin(), size, area), size);
                    self.set_rect(id, rect, None);
                }
                WindowState::Tiled => {}
            }
        }
        for i in 0..self.workspaces.len() {
            self.relayout(i);
        }
        Ok(())
    }

    /// The whole output, the area and what the backend keeps around it (a
    /// strip at the top): what a fullscreen window covers. The area until
    /// it is set.
    #[must_use]
    pub fn output(&self) -> Rect {
        self.output
    }

    /// Change the output (it was resized, or the backend keeps another
    /// strip): fullscreen windows cover the new one.
    pub fn set_output(&mut self, output: Rect) -> Result<(), Refused> {
        if !output.is_valid() {
            return Err(Refused::InvalidGeometry);
        }
        if output == self.output {
            return Ok(());
        }
        self.output = output;
        let full: Vec<SurfaceId> = self
            .surfaces
            .iter()
            .filter(|(_, s)| s.is_fullscreen())
            .map(|(id, _)| id)
            .collect();
        for id in full {
            self.set_rect(id, output, None);
        }
        Ok(())
    }

    /// The window rules.
    #[must_use]
    pub fn rules(&self) -> &Rules {
        &self.rules
    }

    /// Replace the window rules. They apply to windows as they open and as
    /// their titles and application ids change, not to windows already
    /// open; where the windows' buttons are changes every window, which is
    /// told ([`Event::Changed`]). Returns what in them cannot apply here (layers that do not
    /// exist or hold no windows).
    pub fn set_rules(&mut self, rules: Rules) -> Vec<String> {
        let problems = rules
            .rules
            .iter()
            .filter_map(|r| r.actions.layer.as_deref())
            .filter(|name| {
                !self
                    .layers
                    .iter()
                    .any(|l| l.name == *name && l.kind == LayerKind::Windows)
            })
            .map(|name| format!("no window layer is called `{name}`"))
            .collect();
        let redrawn = rules.window_buttons != self.rules.window_buttons;
        self.rules = rules;
        // Every window's buttons moved to the other end of its bar.
        if redrawn {
            let windows: Vec<SurfaceId> = self.surfaces.iter().map(|(id, _)| id).collect();
            for id in windows {
                self.emit(Event::Changed(id));
            }
        }
        problems
    }

    /// The layers, from back to front.
    #[must_use]
    pub fn layers(&self) -> &[Layer] {
        &self.layers
    }

    /// The layer `id`.
    #[must_use]
    pub fn layer(&self, id: LayerId) -> Option<&Layer> {
        self.layers.iter().find(|l| l.id == id)
    }

    /// The workspaces, in order.
    #[must_use]
    pub fn workspaces(&self) -> &[Workspace] {
        &self.workspaces
    }

    /// The position of the shown workspace.
    #[must_use]
    pub fn shown_workspace(&self) -> usize {
        self.shown
    }

    /// Every shown surface, from back to front: those on the shown
    /// workspace that are not minimized.
    pub fn stack(&self) -> impl Iterator<Item = &Surface> {
        self.stack_on(self.shown)
    }

    /// The surfaces on the workspace at `index`, from back to front (none
    /// for a position past the last).
    /// A fullscreen window comes last, in front of the others of its
    /// workspace whatever their layers.
    pub fn stack_on(&self, index: usize) -> impl Iterator<Item = &Surface> {
        let ws = self.workspaces.get(index).map(|w| w.id);
        let on = move |s: &&Surface| Some(s.workspace) == ws && !s.minimized;
        let all = self
            .layers
            .iter()
            .flat_map(|l| l.surfaces.iter())
            .filter_map(|&id| self.surfaces.get(id))
            .filter(on);
        let full = all.clone().filter(|s| s.is_fullscreen());
        all.filter(|s| !s.is_fullscreen()).chain(full)
    }

    /// The windows that are put away, of every workspace.
    pub fn minimized(&self) -> impl Iterator<Item = &Surface> {
        let all = self.surfaces.iter().map(|(_, s)| s);
        all.filter(|s| s.minimized)
    }

    /// The surface `id`, if it exists.
    #[must_use]
    pub fn surface(&self, id: SurfaceId) -> Option<&Surface> {
        self.surfaces.get(id)
    }

    /// The window that has the keyboard.
    #[must_use]
    pub fn focus(&self) -> Option<SurfaceId> {
        self.focus
    }

    /// Whether `client` is connected.
    #[must_use]
    pub fn is_connected(&self, client: ClientId) -> bool {
        self.clients.get(client).is_some()
    }

    /// The applied changes, oldest first (at most [`limits::JOURNAL`]).
    pub fn journal(&self) -> impl Iterator<Item = &Entry> {
        self.journal.iter()
    }

    /// What happened since the last call, in order.
    pub fn take_events(&mut self) -> Vec<Event> {
        self.events.drain(..).collect()
    }

    /// Connect a client. Only the backend calls this; the client gets the
    /// handle and nothing else.
    pub fn connect(&mut self, launch: Launch) -> Result<ClientId, Refused> {
        if self.clients.len() >= limits::CLIENTS {
            return Err(Refused::TooManyClients);
        }
        self.clients
            .insert(Client {
                focus_grants: u8::from(launch == Launch::User),
                surfaces: Vec::new(),
            })
            .ok_or(Refused::TooManyClients)
    }

    /// A new app started behind `client`, a client that hosts several
    /// (XWayland is one client for every X11 app): its first window may
    /// take the focus, as a launched client's does. Only the backend calls
    /// this, so no client can grant itself the focus.
    pub fn launched(&mut self, client: ClientId) -> Result<(), Refused> {
        let c = self
            .clients
            .get_mut(client)
            .ok_or(Refused::UnknownClient(client))?;
        c.focus_grants = (c.focus_grants + 1).min(limits::FOCUS_GRANTS);
        Ok(())
    }

    /// Disconnect a client (it quit or failed): its surfaces go with it.
    pub fn disconnect(&mut self, client: ClientId) {
        let Some(c) = self.clients.remove(client) else {
            return;
        };
        for id in c.surfaces {
            self.remove_surface(id);
        }
        self.settle_focus();
    }

    /// Where a floating window's corner ends up if moved to `to`: the
    /// position [`Command::Move`] would give it. `None` for an unknown
    /// surface or a position that is not finite.
    #[must_use]
    pub fn reachable(&self, surface: SurfaceId, to: Point) -> Option<Point> {
        let s = self.surfaces.get(surface)?;
        to.is_finite()
            .then(|| keep_reachable(to, s.rect.size(), self.area))
    }

    /// Where a floating window would be put if placed at `rect`: the
    /// rectangle [`Command::Place`] would give it. `None` for an unknown
    /// surface or a rectangle that is not finite.
    #[must_use]
    pub fn fitted(&self, surface: SurfaceId, rect: Rect) -> Option<Rect> {
        self.surfaces.get(surface)?;
        let finite = rect.origin().is_finite()
            && rect.size().width.is_finite()
            && rect.size().height.is_finite();
        finite.then(|| {
            let size = fit(rect.size(), self.area);
            Rect::from_parts(keep_reachable(rect.origin(), size, self.area), size)
        })
    }

    /// The frontmost shown window at `point`.
    #[must_use]
    pub fn window_at(&self, point: Point) -> Option<SurfaceId> {
        self.window_at_except(point, None)
    }

    /// The frontmost shown window at `point` other than `except`.
    #[must_use]
    pub fn window_at_except(
        &self,
        point: Point,
        except: impl Into<Option<SurfaceId>>,
    ) -> Option<SurfaceId> {
        let except = except.into();
        let inside = |r: Rect| {
            point.x >= r.x && point.x < r.right() && point.y >= r.y && point.y < r.bottom()
        };
        self.shown_windows()
            .into_iter()
            .rev()
            .find(|&id| Some(id) != except && self.surfaces.get(id).is_some_and(|s| inside(s.rect)))
    }

    /// Apply a command from a trusted actor.
    pub fn command(&mut self, actor: Actor, command: Command) -> Result<(), Refused> {
        if self.layout_locked && command.changes_layout() {
            return Err(Refused::LayoutLocked);
        }
        if let Some(id) = command.needs_shown()
            && self.window(id)?.minimized
        {
            return Err(Refused::Minimized(id));
        }
        match command {
            Command::Focus(id) => {
                // A window on another workspace is shown there, as macOS
                // does when an application is chosen.
                let s = self.window(id)?;
                let (ws, away) = (s.workspace, s.minimized);
                if away && self.layout_locked {
                    return Err(Refused::LayoutLocked);
                }
                let index = self.index_of(ws);
                if index != self.shown {
                    self.show_workspace(index)?;
                }
                if away {
                    self.unminimize(id);
                }
                self.set_focus(Some(id));
            }
            Command::Raise(id) => {
                self.window(id)?;
                self.raise(id);
            }
            Command::Move { surface, to } => {
                let s = self.window(surface)?;
                match s.state {
                    WindowState::Filled { .. } => return Err(Refused::Filled(surface)),
                    WindowState::Tiled => return Err(Refused::Tiled(surface)),
                    WindowState::Fullscreen { .. } => return Err(Refused::Fullscreen(surface)),
                    WindowState::Floating => {}
                }
                if !to.is_finite() {
                    return Err(Refused::InvalidGeometry);
                }
                let size = s.rect.size();
                let origin = keep_reachable(to, size, self.area);
                self.set_rect(surface, Rect::from_parts(origin, size), None);
            }
            Command::Place { surface, rect } => self.place(surface, rect)?,
            Command::Arrange { surface, to } => {
                let s = self.window(surface)?;
                let current = match s.state {
                    WindowState::Filled { restore, .. } => restore,
                    WindowState::Fullscreen { .. } => return Err(Refused::Fullscreen(surface)),
                    WindowState::Floating | WindowState::Tiled => s.rect,
                };
                let rect = arrange::place(to, current, self.area);
                let rect = self.fitted(surface, rect).ok_or(Refused::InvalidGeometry)?;
                self.untile(surface);
                self.set_rect(surface, rect, Some(WindowState::Floating));
            }
            Command::Resize { surface, side, by } => self.resize(surface, side, by)?,
            Command::Nudge { surface, direction } => self.nudge(surface, direction)?,
            Command::FocusToward(direction) => self.focus_toward(direction),
            Command::Cycle { back } => self.cycle(back),
            Command::Swap(a, b) => self.swap(a, b)?,
            Command::ToggleFloat(id) => self.toggle_float(id)?,
            Command::SetLayout(layout) => self.set_layout(layout)?,
            Command::AddWorkspace => self.add_workspace()?,
            Command::RemoveWorkspace => self.remove_workspace()?,
            Command::ShowWorkspace(index) => self.show_workspace(index)?,
            Command::StepWorkspace { back } => {
                let n = self.workspaces.len();
                let index = if back {
                    (self.shown + n - 1) % n
                } else {
                    (self.shown + 1) % n
                };
                self.show_workspace(index)?;
            }
            Command::ToWorkspace { surface, index } => self.send_to_workspace(surface, index)?,
            Command::Fill(id) => self.fill(id)?,
            Command::Restore(id) => self.restore(id)?,
            Command::ToggleFill(id) => {
                if self.window(id)?.is_filled() {
                    self.restore(id)?;
                } else {
                    self.fill(id)?;
                }
            }
            Command::ToggleFullscreen(id) => {
                if self.window(id)?.is_fullscreen() {
                    self.leave_fullscreen(id);
                } else {
                    // As a click would: its workspace is shown, it takes
                    // the focus, then it covers the output.
                    let ws = self.window(id)?.workspace;
                    let index = self.index_of(ws);
                    if index != self.shown {
                        self.show_workspace(index)?;
                    }
                    self.set_focus(Some(id));
                    self.enter_fullscreen(id);
                }
            }
            Command::Minimize(id) => {
                self.window(id)?;
                self.minimize(id);
            }
            Command::Close(id) => {
                let s = self.window(id)?;
                let client = s.owner;
                if let Some(s) = self.surfaces.get_mut(id) {
                    s.closing = true;
                }
                self.emit(Event::CloseRequested {
                    client,
                    surface: id,
                });
                self.emit(Event::Changed(id));
            }
            Command::ForceClose(id) => {
                self.window(id)?;
                self.remove_surface(id);
            }
        }
        self.record(Origin::Actor(actor), Change::Command(command));
        self.settle_focus();
        Ok(())
    }

    /// Keep the focus rule after any change: the focus is on a shown
    /// window, and when windows are shown one of them has it (the front
    /// one, if the focus had to move).
    fn settle_focus(&mut self) {
        let shown = self.shown_id();
        let valid = self
            .focus
            .and_then(|f| self.surfaces.get(f))
            .is_some_and(|s| s.workspace == shown && !s.minimized);
        if valid {
            return;
        }
        let front = self.shown_windows().last().copied();
        if front.is_some() || self.focus.is_some() {
            self.focus = None;
            match front {
                Some(f) => self.set_focus(Some(f)),
                None => self.emit(Event::Focus(None)),
            }
        }
    }

    /// Apply a request from `client`. A client may only name its own
    /// surfaces, and never moves focus or other windows.
    pub fn request(&mut self, client: ClientId, request: Request) -> Result<Reply, Refused> {
        if self.clients.get(client).is_none() {
            return Err(Refused::UnknownClient(client));
        }
        let mut opened = None;
        let reply = match &request {
            Request::OpenWindow {
                title,
                app_id,
                size,
                style,
            } => {
                let (id, may_focus) = self.open_window(client, title, app_id, *size, *style)?;
                opened = Some((id, may_focus));
                Reply::Opened(id)
            }
            Request::SetTitle { surface, title } => {
                check_text(title)?;
                self.owned(client, *surface)?;
                if let Some(s) = self.surfaces.get_mut(*surface) {
                    s.title = clean_text(title);
                }
                self.emit(Event::Changed(*surface));
                Reply::Done
            }
            Request::SetAppId { surface, app_id } => {
                check_text(app_id)?;
                self.owned(client, *surface)?;
                if let Some(s) = self.surfaces.get_mut(*surface) {
                    s.app_id = clean_text(app_id);
                }
                self.emit(Event::Changed(*surface));
                Reply::Done
            }
            Request::SetMenu { surface, menu } => {
                if let Some(MenuPlace::Address { service, path }) = menu {
                    check_text(service)?;
                    check_text(path)?;
                }
                self.owned(client, *surface)?;
                if let Some(s) = self.surfaces.get_mut(*surface) {
                    s.menu.clone_from(menu);
                }
                self.emit(Event::Changed(*surface));
                Reply::Done
            }
            Request::AskSize { surface, size } => {
                if !size.is_valid() {
                    return Err(Refused::InvalidGeometry);
                }
                let s = self.owned(client, *surface)?;
                let size = fit(*size, self.area);
                match s.state {
                    WindowState::Floating => {
                        let origin = keep_reachable(s.rect.origin(), size, self.area);
                        self.set_rect(*surface, Rect::from_parts(origin, size), None);
                    }
                    // A filled floating window takes the size when it is
                    // restored.
                    WindowState::Filled {
                        restore,
                        tiled: false,
                    } => {
                        let restore = Rect::from_parts(
                            keep_reachable(restore.origin(), size, self.area),
                            size,
                        );
                        let state = WindowState::Filled {
                            restore,
                            tiled: false,
                        };
                        self.set_rect(*surface, self.area, Some(state));
                    }
                    // So does a fullscreen floating window.
                    WindowState::Fullscreen {
                        restore,
                        tiled: false,
                        filled,
                    } => {
                        let restore = Rect::from_parts(
                            keep_reachable(restore.origin(), size, self.area),
                            size,
                        );
                        let state = WindowState::Fullscreen {
                            restore,
                            tiled: false,
                            filled,
                        };
                        self.set_state(*surface, state);
                    }
                    // A tile's size is its layout's.
                    WindowState::Tiled
                    | WindowState::Filled { tiled: true, .. }
                    | WindowState::Fullscreen { tiled: true, .. } => {}
                }
                Reply::Done
            }
            Request::SetFullscreen {
                surface,
                fullscreen,
            } => {
                let s = self.owned(client, *surface)?;
                if *fullscreen && !s.is_fullscreen() {
                    // A client never takes the focus, so a window behind
                    // others cannot cover them.
                    if self.focus != Some(*surface) {
                        return Err(Refused::NotFocused(*surface));
                    }
                    self.enter_fullscreen(*surface);
                } else if !*fullscreen {
                    self.leave_fullscreen(*surface);
                }
                Reply::Done
            }
            Request::AskAttention(surface) => {
                self.owned(client, *surface)?;
                if self.focus != Some(*surface) {
                    if let Some(s) = self.surfaces.get_mut(*surface) {
                        s.attention = true;
                    }
                    self.emit(Event::Changed(*surface));
                }
                Reply::Done
            }
            Request::SetMinimized { surface, minimized } => {
                let s = self.owned(client, *surface)?;
                if s.is_fullscreen() {
                    return Err(Refused::Fullscreen(*surface));
                }
                if *minimized {
                    self.minimize(*surface);
                } else if s.minimized {
                    if let Some(s) = self.surfaces.get_mut(*surface) {
                        s.attention = true;
                    }
                    self.emit(Event::Changed(*surface));
                }
                Reply::Done
            }
            Request::Destroy(surface) => {
                self.owned(client, *surface)?;
                self.remove_surface(*surface);
                Reply::Done
            }
        };
        let renamed = match &request {
            Request::SetTitle { surface, .. } | Request::SetAppId { surface, .. } => Some(*surface),
            _ => None,
        };
        self.record(Origin::Client(client), Change::Request(request));
        // Rules follow the request that made them apply.
        if let Some((id, may_focus)) = opened {
            self.apply_rules(id);
            self.focus_opened(id, may_focus);
        }
        // A new title or application id can make other rules match.
        if let Some(surface) = renamed {
            self.apply_rules(surface);
        }
        self.settle_focus();
        Ok(reply)
    }

    fn open_window(
        &mut self,
        client: ClientId,
        title: &str,
        app_id: &str,
        size: Size,
        style: WindowStyle,
    ) -> Result<(SurfaceId, bool), Refused> {
        check_text(title)?;
        check_text(app_id)?;
        if !size.is_valid() {
            return Err(Refused::InvalidGeometry);
        }
        let c = self
            .clients
            .get(client)
            .ok_or(Refused::UnknownClient(client))?;
        if c.surfaces.len() >= limits::SURFACES_PER_CLIENT {
            return Err(Refused::TooManySurfaces(client));
        }
        let may_focus = c.focus_grants > 0 || self.focus.is_none();
        let layer = self
            .layers
            .iter()
            .position(|l| l.kind == LayerKind::Windows)
            .ok_or(Refused::NoWindowLayer)?;
        let (title, app_id) = (clean_text(title), clean_text(app_id));
        // Where its rules will put it decides whether it needs a tile, and
        // without room for one it is not opened.
        let actions = self.rules.actions(&self.rules.matching(&app_id, &title));
        let floats = actions.state == Some(Placement::Floating);
        let target = match actions.workspace {
            Some(i) if i < self.workspaces.len() => Some(i),
            // A workspace the rule makes, floating.
            Some(_) => None,
            None => Some(self.shown),
        };
        if let Some(t) = target
            && !floats
            && !self.has_room(t, &[SurfaceId::from_parts(u32::MAX, u32::MAX)])
        {
            return Err(Refused::TilesFull);
        }
        let tiling = self.workspaces[self.shown].layout == Layout::Dwindle;
        let tile_here = tiling && !floats && target == Some(self.shown);
        // Its floating place, a tile or not: where it goes when it floats.
        let floating = self.opening_place(&app_id, size, tiling && floats);
        let (origin, size) = (floating.origin(), floating.size());
        let (layer_id, workspace) = (self.layers[layer].id, self.shown_id());
        let born = self.clock + 1;
        let id = self
            .surfaces
            .insert_with(|id| Surface {
                id,
                owner: client,
                role: Role::Window,
                layer: layer_id,
                workspace,
                rect: Rect::from_parts(origin, size),
                state: if tile_here {
                    WindowState::Tiled
                } else {
                    WindowState::Floating
                },
                title,
                app_id,
                style,
                menu: None,
                attention: false,
                closing: false,
                minimized: false,
                ruled: Vec::new(),
                floated: floating,
                born,
                focused: 0,
            })
            .ok_or(Refused::TooManySurfaces(client))?;
        self.clock = born;
        self.layers[layer].surfaces.push(id);
        if let Some(c) = self.clients.get_mut(client) {
            c.surfaces.push(id);
            c.focus_grants = c.focus_grants.saturating_sub(1);
        }
        if tile_here {
            self.add_tile(self.shown, id);
        }
        self.emit(Event::Opened(id));
        Ok((id, may_focus))
    }

    /// Give a window that just opened (and had its rules applied) the
    /// focus if it may take it and is shown; else it asks for attention.
    fn focus_opened(&mut self, id: SurfaceId, may_focus: bool) {
        // A window a rule sent to another workspace waits there.
        let here = self
            .surfaces
            .get(id)
            .is_some_and(|s| s.workspace == self.shown_id());
        if may_focus && here {
            self.set_focus(Some(id));
        } else if let Some(s) = self.surfaces.get_mut(id) {
            s.attention = true;
        }
    }

    /// Apply the rules that match window `id` and did not match it when
    /// rules last ran on it.
    fn apply_rules(&mut self, id: SurfaceId) {
        let Some(s) = self.surfaces.get(id) else {
            return;
        };
        let matching = self.rules.matching(&s.app_id, &s.title);
        let new: Vec<usize> = matching
            .iter()
            .copied()
            .filter(|i| !s.ruled.contains(i))
            .collect();
        if let Some(s) = self.surfaces.get_mut(id) {
            s.ruled = matching;
        }
        if new.is_empty() {
            return;
        }
        let actions = self.rules.actions(&new);
        self.apply_actions(id, &actions);
        self.record(
            Origin::Actor(Actor::Rule),
            Change::Rule {
                surface: id,
                rules: new,
            },
        );
    }

    /// Do what `a` asks for window `id`: its layer, workspace, size and
    /// placement, in that order.
    fn apply_actions(&mut self, id: SurfaceId, a: &Actions) {
        if let Some(name) = &a.layer {
            self.move_to_layer(id, name);
        }
        let floats = a.state == Some(Placement::Floating);
        if let Some(index) = a.workspace {
            self.ensure_workspaces(index + 1);
            if index < self.workspaces.len() {
                let on = self.surfaces.get(id).map(|s| s.workspace);
                // A move that needs a tile where none has room is left out;
                // one the rule floats goes there floating.
                let room = self.has_room(index, &[id]);
                if on != Some(self.workspaces[index].id) && (room || floats) {
                    let was_focused = self.focus == Some(id);
                    self.move_to(id, index, !room);
                    if was_focused {
                        let front = self.shown_windows().last().copied();
                        self.focus = None;
                        match front {
                            Some(f) => self.set_focus(Some(f)),
                            None => self.emit(Event::Focus(None)),
                        }
                    }
                    self.emit(Event::Workspaces);
                }
            }
        }
        if let Some(size) = a.size
            && let Some(s) = self.surfaces.get(id)
        {
            let size = fit(size, self.area);
            match s.state {
                WindowState::Floating => {
                    let rect = Rect::from_parts(
                        keep_reachable(self.area.centre(size).origin(), size, self.area),
                        size,
                    );
                    self.set_rect(id, rect, None);
                }
                // A filled window takes the size when it is restored.
                WindowState::Filled { tiled: false, .. } => {
                    let state = WindowState::Filled {
                        restore: self.area.centre(size),
                        tiled: false,
                    };
                    self.set_state(id, state);
                }
                WindowState::Fullscreen {
                    tiled: false,
                    filled,
                    ..
                } => {
                    let state = WindowState::Fullscreen {
                        restore: self.area.centre(size),
                        tiled: false,
                        filled,
                    };
                    self.set_state(id, state);
                }
                // A tile's size is its layout's.
                WindowState::Tiled
                | WindowState::Filled { tiled: true, .. }
                | WindowState::Fullscreen { tiled: true, .. } => {}
            }
        }
        // A fullscreen window keeps covering the output: its app chose it.
        let full = self.surfaces.get(id).is_some_and(Surface::is_fullscreen);
        if let Some(placement) = a.state
            && !full
        {
            self.place_as(id, placement, a.size);
        }
    }

    /// Make window `id` floating, a tile or filling, as a rule asks.
    fn place_as(&mut self, id: SurfaceId, placement: Placement, size: Option<Size>) {
        let Some(s) = self.surfaces.get(id) else {
            return;
        };
        let (state, rect) = (s.state, s.rect);
        let i = self.index_of(s.workspace);
        match placement {
            Placement::Filled => {
                let _ = self.fill(id);
            }
            Placement::Floating => {
                if matches!(state, WindowState::Filled { .. }) {
                    let _ = self.restore(id);
                }
                // Also one that is minimized, and waits for its tile.
                let state = self.surfaces.get(id).map(|s| s.state);
                if state == Some(WindowState::Tiled) {
                    self.untile(id);
                    // A size the rule gives is centred; else where it last
                    // floated, or centred at its size.
                    let centred = self
                        .area
                        .centre(fit(size.unwrap_or(rect.size()), self.area));
                    let place = match size {
                        Some(_) => centred,
                        None => self.floated_place(id),
                    };
                    self.set_rect(id, place, Some(WindowState::Floating));
                }
            }
            Placement::Tiled => {
                if matches!(state, WindowState::Filled { .. }) {
                    let _ = self.restore(id);
                }
                let floating = self
                    .surfaces
                    .get(id)
                    .is_some_and(|s| s.state == WindowState::Floating);
                // Without room for a tile it stays floating.
                if floating
                    && self.workspaces[i].layout == Layout::Dwindle
                    && self.has_room(i, &[id])
                {
                    self.set_state(id, WindowState::Tiled);
                    // One that is minimized has its tile when it is shown.
                    if !self.surfaces.get(id).is_some_and(|s| s.minimized) {
                        self.add_tile(i, id);
                    }
                }
            }
        }
    }

    /// Move window `id` to the window layer called `name`, at its front.
    fn move_to_layer(&mut self, id: SurfaceId, name: &str) {
        let Some(to) = self
            .layers
            .iter()
            .position(|l| l.name == name && l.kind == LayerKind::Windows)
        else {
            return;
        };
        let Some(from) = self.surfaces.get(id).map(|s| s.layer) else {
            return;
        };
        if self.layers[to].id == from {
            return;
        }
        if let Some(l) = self.layers.iter_mut().find(|l| l.id == from) {
            l.remove(id);
        }
        self.layers[to].surfaces.push(id);
        let layer = self.layers[to].id;
        if let Some(s) = self.surfaces.get_mut(id) {
            s.layer = layer;
        }
        self.emit(Event::Changed(id));
    }

    /// Add workspaces at the end until there are `count` (within the
    /// limit), without showing them.
    fn ensure_workspaces(&mut self, count: usize) {
        let count = count.min(limits::WORKSPACES);
        while self.workspaces.len() < count {
            let id = WorkspaceId(self.next_workspace);
            self.next_workspace += 1;
            self.workspaces.push(Workspace::new(id));
            self.emit(Event::Workspaces);
        }
    }

    fn place(&mut self, id: SurfaceId, rect: Rect) -> Result<(), Refused> {
        let s = self.window(id)?;
        match s.state {
            WindowState::Fullscreen { .. } => return Err(Refused::Fullscreen(id)),
            WindowState::Tiled => {
                let i = self.index_of(s.workspace);
                let tiles = self.resized_tiles(i, s.rect, id, rect);
                self.workspaces[i].tiles = tiles;
                self.relayout(i);
            }
            WindowState::Floating | WindowState::Filled { .. } => {
                let rect = self.fitted(id, rect).ok_or(Refused::InvalidGeometry)?;
                self.untile(id);
                self.set_rect(id, rect, Some(WindowState::Floating));
            }
        }
        Ok(())
    }

    /// Where every tile of its workspace would go if tile `surface` were
    /// placed at `rect`: the layout [`Command::Place`] would give them.
    /// `None` when `surface` is not a tile.
    #[must_use]
    pub fn placed_tiles(&self, surface: SurfaceId, rect: Rect) -> Option<Vec<(SurfaceId, Rect)>> {
        let s = self.surfaces.get(surface).filter(|s| s.is_tiled())?;
        let i = self.index_of(s.workspace);
        Some(
            self.resized_tiles(i, s.rect, surface, rect)
                .layout(self.area, GAP),
        )
    }

    /// Where each tile of the workspace at `index` is laid out, the tiles
    /// of filled windows included (none for a position past the last or a
    /// workspace that does not tile).
    #[must_use]
    pub fn tiles_on(&self, index: usize) -> Vec<(SurfaceId, Rect)> {
        self.workspaces
            .get(index)
            .filter(|w| w.layout == Layout::Dwindle)
            .map(|w| w.tiles.layout(self.area, GAP))
            .unwrap_or_default()
    }

    /// The tiles of the workspace at `index` with tile `id`, now at `old`,
    /// resized to `rect`: a tile's sides are its splits, so those move.
    fn resized_tiles(&self, index: usize, old: Rect, id: SurfaceId, rect: Rect) -> Dwindle {
        let mut tiles = self.workspaces[index].tiles.clone();
        let sides = [
            (Side::Left, old.x, rect.x),
            (Side::Right, old.right(), rect.right()),
            (Side::Top, old.y, rect.y),
            (Side::Bottom, old.bottom(), rect.bottom()),
        ];
        for (side, was, now) in sides {
            if (was - now).abs() > 0.5 && now.is_finite() {
                tiles.move_side(self.area, GAP, id, side, now);
            }
        }
        tiles
    }

    fn resize(&mut self, id: SurfaceId, side: Direction, by: f32) -> Result<(), Refused> {
        let s = self.window(id)?;
        if !by.is_finite() {
            return Err(Refused::InvalidGeometry);
        }
        let r = s.rect;
        let rect = match s.state {
            WindowState::Filled { .. } => return Err(Refused::Filled(id)),
            WindowState::Fullscreen { .. } => return Err(Refused::Fullscreen(id)),
            // The edge moves as a resize by the pointer would move it.
            WindowState::Tiled => match side {
                Direction::Left => Rect::new(r.x - by, r.y, r.width + by, r.height),
                Direction::Right => Rect::new(r.x, r.y, r.width + by, r.height),
                Direction::Up => Rect::new(r.x, r.y - by, r.width, r.height + by),
                Direction::Down => Rect::new(r.x, r.y, r.width, r.height + by),
            },
            // The size is fitted first, so the other edge stays put.
            WindowState::Floating => {
                let grown = match side {
                    Direction::Left | Direction::Right => Size::new(r.width + by, r.height),
                    Direction::Up | Direction::Down => Size::new(r.width, r.height + by),
                };
                let size = fit(grown, self.area);
                let x = match side {
                    Direction::Left => r.right() - size.width,
                    _ => r.x,
                };
                let y = match side {
                    Direction::Up => r.bottom() - size.height,
                    _ => r.y,
                };
                Rect::from_parts(Point::new(x, y), size)
            }
        };
        self.place(id, rect)
    }

    fn nudge(&mut self, id: SurfaceId, direction: Direction) -> Result<(), Refused> {
        let s = self.window(id)?;
        match s.state {
            WindowState::Filled { .. } => Err(Refused::Filled(id)),
            WindowState::Fullscreen { .. } => Err(Refused::Fullscreen(id)),
            // A tile trades places with its neighbour that way.
            WindowState::Tiled => {
                let from = s.rect;
                let candidates = self
                    .shown_windows()
                    .into_iter()
                    .filter(|&w| w != id)
                    .filter_map(|w| self.surfaces.get(w).filter(|s| s.is_tiled()))
                    .map(|s| (s.id, s.rect))
                    .collect::<Vec<_>>();
                if let Some(other) = arrange::toward(from, direction, candidates) {
                    self.swap(id, other)?;
                }
                Ok(())
            }
            WindowState::Floating => {
                let step = direction.step(NUDGE);
                let rect = s.rect;
                let to = Point::new(rect.x + step.x, rect.y + step.y);
                let origin = keep_reachable(to, rect.size(), self.area);
                self.set_rect(id, Rect::from_parts(origin, rect.size()), None);
                Ok(())
            }
        }
    }

    fn swap(&mut self, a: SurfaceId, b: SurfaceId) -> Result<(), Refused> {
        let (sa, sb) = (self.window(a)?, self.window(b)?);
        if !sa.is_tiled() {
            return Err(Refused::UnknownSurface(a));
        }
        if !sb.is_tiled() || sa.workspace != sb.workspace {
            return Err(Refused::UnknownSurface(b));
        }
        let i = self.index_of(sa.workspace);
        self.workspaces[i].tiles.swap(a, b);
        self.relayout(i);
        Ok(())
    }

    fn toggle_float(&mut self, id: SurfaceId) -> Result<(), Refused> {
        let s = self.window(id)?;
        let (state, workspace, rect) = (s.state, s.workspace, s.rect);
        let i = self.index_of(workspace);
        match state {
            WindowState::Filled { .. } => return Err(Refused::Filled(id)),
            WindowState::Fullscreen { .. } => return Err(Refused::Fullscreen(id)),
            WindowState::Tiled => {
                // It floats where it last floated, or where it would have
                // opened floating.
                self.untile(id);
                let place = self.floated_place(id);
                self.set_rect(id, place, Some(WindowState::Floating));
                self.raise(id);
            }
            WindowState::Floating => {
                if self.workspaces[i].layout != Layout::Dwindle {
                    return Ok(());
                }
                if !self.has_room(i, &[id]) {
                    return Err(Refused::TilesFull);
                }
                self.set_rect(id, rect, Some(WindowState::Tiled));
                self.add_tile(i, id);
            }
        }
        Ok(())
    }

    fn set_layout(&mut self, layout: Layout) -> Result<(), Refused> {
        let i = self.shown;
        if self.workspaces[i].layout == layout {
            return Ok(());
        }
        let ws = self.workspaces[i].id;
        // Back to front, so the front window ends up last.
        let windows: Vec<SurfaceId> = self
            .windows()
            .into_iter()
            .filter(|&w| self.surfaces.get(w).is_some_and(|s| s.workspace == ws))
            .collect();
        // Every window becomes a tile, or the layout stays.
        if layout == Layout::Dwindle {
            let mut tiles = self.workspaces[i].tiles.clone();
            let surfaces = &self.surfaces;
            let shown = |w: &&SurfaceId| !surfaces.get(**w).is_some_and(|s| s.minimized);
            for &w in windows.iter().filter(shown) {
                tiles
                    .insert(self.area, GAP, w, |x| rank(surfaces, x))
                    .map_err(|Full| Refused::TilesFull)?;
            }
            self.workspaces[i].tiles = tiles;
        }
        self.workspaces[i].layout = layout;
        match layout {
            Layout::Dwindle => {
                for w in windows {
                    let Some(state) = self.surfaces.get(w).map(|s| s.state) else {
                        continue;
                    };
                    match state {
                        WindowState::Floating => {
                            self.set_state(w, WindowState::Tiled);
                        }
                        WindowState::Filled { restore, .. } => {
                            self.set_state(
                                w,
                                WindowState::Filled {
                                    restore,
                                    tiled: true,
                                },
                            );
                        }
                        // It returns to its tile.
                        WindowState::Fullscreen {
                            restore, filled, ..
                        } => {
                            self.set_state(
                                w,
                                WindowState::Fullscreen {
                                    restore,
                                    tiled: true,
                                    filled,
                                },
                            );
                        }
                        WindowState::Tiled => {}
                    }
                }
                self.relayout(i);
            }
            Layout::Floating => {
                self.workspaces[i].tiles.clear();
                for w in windows {
                    let Some(s) = self.surfaces.get(w) else {
                        continue;
                    };
                    match s.state {
                        // Back where it last floated, or where it would
                        // have opened floating.
                        WindowState::Tiled => {
                            let place = self.floated_place(w);
                            self.set_rect(w, place, Some(WindowState::Floating));
                        }
                        WindowState::Filled { tiled: true, .. } => {
                            let restore = self.area.centre(fit(
                                Size::new(
                                    self.area.width * DEFAULT_OPEN,
                                    self.area.height * DEFAULT_OPEN,
                                ),
                                self.area,
                            ));
                            self.set_state(
                                w,
                                WindowState::Filled {
                                    restore,
                                    tiled: false,
                                },
                            );
                        }
                        // It returns to where it floated, or filling a
                        // floating workspace.
                        WindowState::Fullscreen {
                            tiled: true,
                            filled,
                            ..
                        } => {
                            let restore = if filled {
                                self.area.centre(fit(
                                    Size::new(
                                        self.area.width * DEFAULT_OPEN,
                                        self.area.height * DEFAULT_OPEN,
                                    ),
                                    self.area,
                                ))
                            } else {
                                self.floated_place(w)
                            };
                            self.set_state(
                                w,
                                WindowState::Fullscreen {
                                    restore,
                                    tiled: false,
                                    filled,
                                },
                            );
                        }
                        WindowState::Floating
                        | WindowState::Filled { .. }
                        | WindowState::Fullscreen { .. } => {}
                    }
                }
            }
        }
        self.emit(Event::Workspaces);
        Ok(())
    }

    fn add_workspace(&mut self) -> Result<(), Refused> {
        if self.workspaces.len() >= limits::WORKSPACES {
            return Err(Refused::TooManyWorkspaces);
        }
        let id = WorkspaceId(self.next_workspace);
        self.next_workspace += 1;
        self.workspaces.insert(self.shown + 1, Workspace::new(id));
        self.show_workspace(self.shown + 1)
    }

    fn remove_workspace(&mut self) -> Result<(), Refused> {
        if self.workspaces.len() <= 1 {
            return Err(Refused::LastWorkspace);
        }
        let gone = self.shown;
        // Its neighbour: the one before, or after for the first.
        let to = if gone == 0 { 1 } else { gone - 1 };
        let from = self.workspaces[gone].id;
        // Its tiles are dropped first, so none closes up as the others go;
        // each floats where it last floated or would have opened.
        let moving: Vec<(SurfaceId, Rect)> = self
            .windows()
            .into_iter()
            .filter_map(|w| self.surfaces.get(w).filter(|s| s.workspace == from))
            .map(|s| (s.id, s.rect))
            .collect();
        let ids: Vec<SurfaceId> = moving.iter().map(|&(w, _)| w).collect();
        if !self.has_room(to, &ids) {
            return Err(Refused::TilesFull);
        }
        self.workspaces[gone].tiles.clear();
        for &(w, _) in &moving {
            self.move_to(w, to, false);
        }
        self.show_workspace(to)?;
        self.workspaces.remove(gone);
        if self.shown > gone {
            self.shown -= 1;
        }
        self.emit(Event::Workspaces);
        Ok(())
    }

    fn show_workspace(&mut self, index: usize) -> Result<(), Refused> {
        if index >= self.workspaces.len() {
            return Err(Refused::UnknownWorkspace(index));
        }
        if index == self.shown {
            return Ok(());
        }
        self.workspaces[self.shown].last_focus = self.focus;
        self.shown = index;
        let ws = self.workspaces[index].id;
        // A fullscreen window there has the focus back.
        let back = self
            .fullscreen_on(ws)
            .or(self.workspaces[index].last_focus)
            .filter(|&f| {
                let s = self.surfaces.get(f);
                s.is_some_and(|s| s.workspace == ws && !s.minimized)
            })
            .or_else(|| self.shown_windows().last().copied());
        self.focus = None;
        match back {
            Some(f) => self.set_focus(Some(f)),
            None => self.emit(Event::Focus(None)),
        }
        self.emit(Event::Workspaces);
        Ok(())
    }

    fn send_to_workspace(&mut self, id: SurfaceId, index: usize) -> Result<(), Refused> {
        let s = self.window(id)?;
        if index >= self.workspaces.len() {
            return Err(Refused::UnknownWorkspace(index));
        }
        if self.workspaces[index].id == s.workspace {
            return Ok(());
        }
        if !self.has_room(index, &[id]) {
            return Err(Refused::TilesFull);
        }
        let was_focused = self.focus == Some(id);
        self.move_to(id, index, false);
        if was_focused {
            let front = self.shown_windows().last().copied();
            self.focus = None;
            match front {
                Some(f) => self.set_focus(Some(f)),
                None => self.emit(Event::Focus(None)),
            }
        }
        self.emit(Event::Workspaces);
        Ok(())
    }

    /// Put window `id` on the workspace at `index`, tiled there if that
    /// workspace tiles (and it is not to `float`). The caller has checked
    /// that a tile has room.
    fn move_to(&mut self, id: SurfaceId, index: usize, float: bool) {
        // A window that goes elsewhere is no longer fullscreen.
        self.leave_fullscreen(id);
        let Some(s) = self.surfaces.get(id) else {
            return;
        };
        let (state, away, from) = (s.state, s.minimized, self.index_of(s.workspace));
        self.workspaces[from].tiles.remove(id);
        let tiling = self.workspaces[index].layout == Layout::Dwindle && !float;
        let target = self.workspaces[index].id;
        if let Some(s) = self.surfaces.get_mut(id) {
            s.workspace = target;
        }
        let was_tiled = state == WindowState::Tiled;
        // Without room (which callers check first) it floats there. One that
        // is minimized has its tile when it is shown again.
        let tiled = tiling && (away || self.insert_tile(index, id));
        let state = match (state, tiled) {
            (WindowState::Filled { restore, .. }, t) => WindowState::Filled { restore, tiled: t },
            (
                WindowState::Fullscreen {
                    restore, filled, ..
                },
                t,
            ) => WindowState::Fullscreen {
                restore,
                tiled: t,
                filled,
            },
            (_, true) => WindowState::Tiled,
            (_, false) => WindowState::Floating,
        };
        if was_tiled && state == WindowState::Floating {
            let place = self.floated_place(id);
            self.set_rect(id, place, Some(state));
        } else {
            self.set_state(id, state);
        }
        self.relayout(from);
        self.relayout(index);
    }

    fn focus_toward(&mut self, direction: Direction) {
        let windows = self.shown_windows();
        let Some(from) = self.focus.and_then(|f| self.surfaces.get(f)) else {
            // Nothing focused: the front window takes it.
            if let Some(&front) = windows.last() {
                self.set_focus(Some(front));
            }
            return;
        };
        let (from_id, from_rect) = (from.id, from.rect);
        let candidates = windows
            .iter()
            .filter(|&&id| id != from_id)
            .filter_map(|&id| self.surfaces.get(id).map(|s| (id, s.rect)));
        if let Some(next) = arrange::toward(from_rect, direction, candidates) {
            self.set_focus(Some(next));
        }
    }

    fn cycle(&mut self, back: bool) {
        let windows = self.shown_windows();
        if windows.len() < 2 {
            return;
        }
        if back {
            // The focused window goes to the back (out of fullscreen); the
            // new front one takes the focus.
            if let Some(f) = self.focus {
                self.leave_fullscreen(f);
            }
            if let Some(f) = self.focus
                && let Some(layer) = self.surfaces.get(f).map(|s| s.layer)
                && let Some(l) = self.layers.iter_mut().find(|l| l.id == layer)
                && l.lower(f)
            {
                self.emit(Event::Changed(f));
            }
            let front = self.shown_windows().last().copied();
            self.set_focus(front);
        } else {
            let backmost = windows.first().copied();
            self.set_focus(backmost);
        }
    }

    fn fill(&mut self, id: SurfaceId) -> Result<(), Refused> {
        let s = self.window(id)?;
        let state = match s.state {
            WindowState::Fullscreen { .. } => return Err(Refused::Fullscreen(id)),
            WindowState::Floating => WindowState::Filled {
                restore: s.rect,
                tiled: false,
            },
            WindowState::Tiled => WindowState::Filled {
                restore: s.rect,
                tiled: true,
            },
            WindowState::Filled { .. } => return Ok(()),
        };
        self.set_rect(id, self.area, Some(state));
        self.raise(id);
        Ok(())
    }

    fn restore(&mut self, id: SurfaceId) -> Result<(), Refused> {
        let s = self.window(id)?;
        match s.state {
            WindowState::Filled {
                restore,
                tiled: false,
            } => {
                let size = fit(restore.size(), self.area);
                let rect =
                    Rect::from_parts(keep_reachable(restore.origin(), size, self.area), size);
                self.set_rect(id, rect, Some(WindowState::Floating));
            }
            WindowState::Filled { tiled: true, .. } => {
                let i = self.index_of(s.workspace);
                self.set_state(id, WindowState::Tiled);
                self.relayout(i);
            }
            WindowState::Fullscreen { .. } => self.leave_fullscreen(id),
            WindowState::Floating | WindowState::Tiled => {}
        }
        Ok(())
    }

    /// The fullscreen window on workspace `ws`, if there is one.
    fn fullscreen_on(&self, ws: WorkspaceId) -> Option<SurfaceId> {
        self.surfaces
            .iter()
            .find(|(_, s)| s.workspace == ws && s.is_fullscreen())
            .map(|(id, _)| id)
    }

    /// Make window `id` cover the output, in front of its workspace; one
    /// fullscreen window per workspace, so another one there leaves.
    fn enter_fullscreen(&mut self, id: SurfaceId) {
        let Some(s) = self.surfaces.get(id) else {
            return;
        };
        if s.is_fullscreen() {
            return;
        }
        let (ws, state, rect, floated) = (s.workspace, s.state, s.rect, s.floated);
        if let Some(other) = self.fullscreen_on(ws) {
            self.leave_fullscreen(other);
        }
        let state = match state {
            WindowState::Floating => WindowState::Fullscreen {
                restore: rect,
                tiled: false,
                filled: false,
            },
            WindowState::Tiled => WindowState::Fullscreen {
                restore: floated,
                tiled: true,
                filled: false,
            },
            WindowState::Filled { restore, tiled } => WindowState::Fullscreen {
                restore,
                tiled,
                filled: true,
            },
            WindowState::Fullscreen { .. } => return,
        };
        // A tile keeps its tile, empty under it, as a filled tile does.
        self.set_rect(id, self.output, Some(state));
        self.raise(id);
    }

    /// Return a fullscreen window `id` to the state it left.
    fn leave_fullscreen(&mut self, id: SurfaceId) {
        let Some(s) = self.surfaces.get(id) else {
            return;
        };
        let WindowState::Fullscreen {
            restore,
            tiled,
            filled,
        } = s.state
        else {
            return;
        };
        let i = self.index_of(s.workspace);
        if filled {
            self.set_rect(id, self.area, Some(WindowState::Filled { restore, tiled }));
        } else if tiled {
            self.set_state(id, WindowState::Tiled);
            self.relayout(i);
        } else {
            let size = fit(restore.size(), self.area);
            let rect = Rect::from_parts(keep_reachable(restore.origin(), size, self.area), size);
            self.set_rect(id, rect, Some(WindowState::Floating));
        }
    }

    /// Take `id` out of its workspace's tiles, if it is one.
    fn untile(&mut self, id: SurfaceId) {
        let Some(s) = self.surfaces.get(id) else {
            return;
        };
        let i = self.index_of(s.workspace);
        if self.workspaces[i].tiles.contains(id) {
            self.workspaces[i].tiles.remove(id);
            self.relayout(i);
        }
    }

    /// Whether the windows `new` can all become tiles of the workspace at
    /// `index`; always on a workspace that does not tile.
    fn has_room(&self, index: usize, new: &[SurfaceId]) -> bool {
        let Some(ws) = self.workspaces.get(index) else {
            return true;
        };
        // What is minimized takes no room.
        let shown = |id: &SurfaceId| !self.surfaces.get(*id).is_some_and(|s| s.minimized);
        let new: Vec<SurfaceId> = new.iter().copied().filter(shown).collect();
        ws.layout != Layout::Dwindle
            || ws
                .tiles
                .has_room(self.area, GAP, &new, |x| rank(&self.surfaces, x))
    }

    /// Tile window `id` on the workspace at `index`, whose room the caller
    /// has checked, and lay the tiles out. Without room it floats.
    fn add_tile(&mut self, index: usize, id: SurfaceId) {
        if !self.insert_tile(index, id) {
            self.set_state(id, WindowState::Floating);
        }
        self.relayout(index);
    }

    /// Make room for window `id` among the tiles of the workspace at `index`,
    /// and whether there was some.
    fn insert_tile(&mut self, index: usize, id: SurfaceId) -> bool {
        let (area, surfaces) = (self.area, &self.surfaces);
        let tiles = &mut self.workspaces[index].tiles;
        tiles.insert(area, GAP, id, |x| rank(surfaces, x)).is_ok()
    }

    /// Put window `id` away: its tile closes up, and the front window has the
    /// keyboard if it had it.
    fn minimize(&mut self, id: SurfaceId) {
        if self.surfaces.get(id).is_none_or(|s| s.minimized) {
            return;
        }
        self.leave_fullscreen(id);
        self.untile(id);
        if let Some(s) = self.surfaces.get_mut(id) {
            s.minimized = true;
        }
        self.emit(Event::Changed(id));
        // Who has the keyboard now is settled with every change.
    }

    /// Show window `id` again, as it was placed. A tile is a tile again, next
    /// to the one used last; without room for it, it floats.
    fn unminimize(&mut self, id: SurfaceId) {
        let Some(s) = self.surfaces.get_mut(id) else {
            return;
        };
        s.minimized = false;
        let (state, workspace) = (s.state, s.workspace);
        let index = self.index_of(workspace);
        self.emit(Event::Changed(id));
        match state {
            WindowState::Tiled => {
                if self.insert_tile(index, id) {
                    self.relayout(index);
                } else {
                    let place = self.floated_place(id);
                    self.set_rect(id, place, Some(WindowState::Floating));
                }
            }
            WindowState::Filled {
                restore,
                tiled: true,
            } => {
                if self.insert_tile(index, id) {
                    self.relayout(index);
                } else {
                    let tiled = false;
                    self.set_state(id, WindowState::Filled { restore, tiled });
                }
            }
            WindowState::Floating | WindowState::Filled { .. } | WindowState::Fullscreen { .. } => {
            }
        }
    }

    /// Put the tiles of the workspace at `index` where its layout says.
    fn relayout(&mut self, index: usize) {
        let Some(ws) = self.workspaces.get(index) else {
            return;
        };
        if ws.layout != Layout::Dwindle {
            return;
        }
        for (id, rect) in ws.tiles.layout(self.area, GAP) {
            if self.surfaces.get(id).is_some_and(Surface::is_tiled) {
                self.set_rect(id, rect, None);
            }
        }
    }

    fn shown_id(&self) -> WorkspaceId {
        self.workspaces[self.shown].id
    }

    /// The position of the workspace `id` (the shown one if it is gone,
    /// which policy does not let happen).
    fn index_of(&self, id: WorkspaceId) -> usize {
        self.workspaces
            .iter()
            .position(|w| w.id == id)
            .unwrap_or(self.shown)
    }

    /// The windows of every window layer, from back to front.
    fn windows(&self) -> Vec<SurfaceId> {
        self.layers
            .iter()
            .filter(|l| l.kind == LayerKind::Windows)
            .flat_map(|l| l.surfaces.iter().copied())
            .collect()
    }

    /// The windows shown on the shown workspace, from back to front (a
    /// fullscreen one in front).
    fn shown_windows(&self) -> Vec<SurfaceId> {
        let shown = self.shown_id();
        let (mut windows, full): (Vec<SurfaceId>, Vec<SurfaceId>) = self
            .windows()
            .into_iter()
            .filter(|&w| {
                let s = self.surfaces.get(w);
                s.is_some_and(|s| s.workspace == shown && !s.minimized)
            })
            .partition(|&w| !self.surfaces.get(w).is_some_and(Surface::is_fullscreen));
        windows.extend(full);
        windows
    }

    /// The window `id`.
    fn window(&self, id: SurfaceId) -> Result<&Surface, Refused> {
        self.surfaces
            .get(id)
            .filter(|s| s.role == Role::Window)
            .ok_or(Refused::UnknownSurface(id))
    }

    /// The surface `id`, if `client` owns it.
    fn owned(&self, client: ClientId, id: SurfaceId) -> Result<&Surface, Refused> {
        let s = self.surfaces.get(id).ok_or(Refused::UnknownSurface(id))?;
        if s.owner == client {
            Ok(s)
        } else {
            Err(Refused::NotOwner {
                client,
                surface: id,
            })
        }
    }

    fn set_state(&mut self, id: SurfaceId, state: WindowState) {
        if let Some(rect) = self.surfaces.get(id).map(|s| s.rect) {
            self.set_rect(id, rect, Some(state));
        }
    }

    fn set_rect(&mut self, id: SurfaceId, rect: Rect, state: Option<WindowState>) {
        let Some(s) = self.surfaces.get_mut(id) else {
            return;
        };
        let state = state.unwrap_or(s.state);
        // Whatever put it there, a floating window has a size that fits and
        // stays within reach.
        let rect = if state == WindowState::Floating {
            let size = fit(rect.size(), self.area);
            let rect = Rect::from_parts(keep_reachable(rect.origin(), size, self.area), size);
            s.floated = rect;
            self.places.remember(&s.app_id, rect);
            rect
        } else {
            rect
        };
        if s.rect != rect || s.state != state {
            s.rect = rect;
            s.state = state;
            self.emit(Event::Changed(id));
        }
    }

    /// Where window `id` floats: where it last floated, or where it would
    /// have opened floating, fitted to the area now and kept reachable.
    fn floated_place(&self, id: SurfaceId) -> Rect {
        let r = self.surfaces.get(id).map_or(self.area, |s| s.floated);
        let size = fit(r.size(), self.area);
        Rect::from_parts(keep_reachable(r.origin(), size, self.area), size)
    }

    /// Where a new window of `app_id` that asked for `asked` floats: its
    /// app's last floating size if the rules remember sizes, else what it
    /// asked for unless that is tiny (then [`DEFAULT_OPEN`] of the area).
    /// Centred, each next window a step down and right of the last so none
    /// hides another exactly (one a rule floats among tiles is centred), or
    /// where its app's last window floated if the rules say so.
    fn opening_place(&self, app_id: &str, asked: Size, among_tiles: bool) -> Rect {
        let remembered = self.places.get(app_id);
        let size = match remembered {
            Some(r) if self.rules.remember_size => r.size(),
            _ if asked.width * asked.height < self.area.width * self.area.height * TINY => {
                Size::new(
                    self.area.width * DEFAULT_OPEN,
                    self.area.height * DEFAULT_OPEN,
                )
            }
            _ => asked,
        };
        let size = fit(size, self.area);
        let origin = match (self.rules.open_position, remembered) {
            (OpenPosition::Remembered, Some(r)) => r.origin(),
            _ => {
                let centred = self.area.centre(size);
                let step = if among_tiles {
                    0.0
                } else {
                    (self.shown_windows().len() as f32) % CASCADE_STEPS * CASCADE
                };
                Point::new(centred.x + step, centred.y + step)
            }
        };
        Rect::from_parts(keep_reachable(origin, size, self.area), size)
    }

    fn raise(&mut self, id: SurfaceId) {
        let Some(layer) = self.surfaces.get(id).map(|s| s.layer) else {
            return;
        };
        if let Some(l) = self.layers.iter_mut().find(|l| l.id == layer)
            && l.surfaces.last() != Some(&id)
            && l.raise(id)
        {
            self.emit(Event::Changed(id));
        }
    }

    /// Give `focus` the keyboard. Another window of its workspace that is
    /// fullscreen leaves fullscreen: what has the keyboard is always seen.
    fn set_focus(&mut self, focus: Option<SurfaceId>) {
        if let Some(ws) = focus
            .and_then(|f| self.surfaces.get(f))
            .map(|s| s.workspace)
            && let Some(full) = self.fullscreen_on(ws)
            && Some(full) != focus
        {
            self.leave_fullscreen(full);
        }
        if let Some(id) = focus {
            self.raise(id);
            // Who has the keyboard already was the last to get it.
            if self.focus != focus {
                self.clock += 1;
            }
            let clock = self.clock;
            if let Some(s) = self.surfaces.get_mut(id) {
                if self.focus != focus {
                    s.focused = clock;
                }
                if s.attention {
                    s.attention = false;
                    self.emit(Event::Changed(id));
                }
            }
        }
        if self.focus != focus {
            self.focus = focus;
            self.emit(Event::Focus(focus));
        }
    }

    fn remove_surface(&mut self, id: SurfaceId) {
        let Some(s) = self.surfaces.remove(id) else {
            return;
        };
        if let Some(l) = self.layers.iter_mut().find(|l| l.id == s.layer) {
            l.remove(id);
        }
        if let Some(c) = self.clients.get_mut(s.owner) {
            c.surfaces.retain(|&x| x != id);
        }
        let i = self.index_of(s.workspace);
        self.workspaces[i].tiles.remove(id);
        for ws in &mut self.workspaces {
            if ws.last_focus == Some(id) {
                ws.last_focus = None;
            }
        }
        self.relayout(i);
        self.emit(Event::Closed {
            client: s.owner,
            surface: id,
        });
        if self.focus == Some(id) {
            // The front window of the shown workspace takes over.
            let next = self.shown_windows().last().copied();
            self.focus = None;
            match next {
                Some(n) => self.set_focus(Some(n)),
                None => self.emit(Event::Focus(None)),
            }
        }
    }

    fn emit(&mut self, event: Event) {
        // A burst of changes to one window is one event, so a client that
        // retitles in a loop cannot grow the queue without bound.
        let coalesce = matches!(event, Event::Changed(_) | Event::Workspaces);
        if coalesce && self.events.contains(&event) {
            return;
        }
        self.events.push_back(event);
    }

    fn record(&mut self, origin: Origin, change: Change) {
        if self.journal.len() >= limits::JOURNAL {
            self.journal.pop_front();
        }
        self.journal.push_back(Entry { origin, change });
    }
}

/// Which of two tiles of one size a new window splits: the one focused
/// last, then the newest.
fn rank(surfaces: &Slab<SurfaceId, Surface>, id: SurfaceId) -> (u64, u64) {
    surfaces.get(id).map_or((0, 0), |s| (s.focused, s.born))
}

fn check_text(text: &str) -> Result<(), Refused> {
    if text.len() > limits::TEXT {
        Err(Refused::TextTooLong {
            len: text.len(),
            max: limits::TEXT,
        })
    } else {
        Ok(())
    }
}

/// `size` kept between the smallest window and the workspace.
fn fit(size: Size, area: Rect) -> Size {
    let w = size.width.max(limits::MIN_WINDOW.width).min(area.width);
    let h = size.height.max(limits::MIN_WINDOW.height).min(area.height);
    Size::new(w, h)
}

/// `origin` moved so a window of `size` there can still be grabbed: some
/// of it stays inside sideways, and its top stays on the workspace.
fn keep_reachable(origin: Point, size: Size, area: Rect) -> Point {
    let keep = limits::KEEP_VISIBLE.min(size.width);
    let x = origin
        .x
        .max(area.x + keep - size.width)
        .min(area.right() - keep);
    let y = origin.y.max(area.y).min(area.bottom() - limits::KEEP_TITLE);
    Point::new(x, y)
}
