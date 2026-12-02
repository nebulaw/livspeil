// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The desktop: its layers, clients, surfaces and focus, changed only by
//! commands and requests that policy has checked.

use std::collections::VecDeque;

use crate::arrange::{self, Direction};
use crate::command::{Actor, Change, Command, Entry, Event, Launch, Origin, Reply, Request};
use crate::error::Refused;
use crate::geometry::{Point, Rect, Size};
use crate::id::{ClientId, Slab, SurfaceId};
use crate::layer::{Layer, LayerId, LayerKind, default_stack};
use crate::surface::{Role, Surface, WindowState};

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
}

/// How far one nudge moves a window.
const NUDGE: f32 = 64.0;
/// Offset between windows opened one after another.
const CASCADE: f32 = 28.0;
/// Steps of the cascade before it starts over.
const CASCADE_STEPS: f32 = 6.0;

struct Client {
    /// Whether its next window may take the focus (it was started by the
    /// person and has not used that yet).
    may_focus: bool,
    surfaces: Vec<SurfaceId>,
}

/// The desktop of one output.
pub struct Desktop {
    area: Rect,
    layers: Vec<Layer>,
    clients: Slab<ClientId, Client>,
    surfaces: Slab<SurfaceId, Surface>,
    focus: Option<SurfaceId>,
    events: VecDeque<Event>,
    journal: VecDeque<Entry>,
}

impl std::fmt::Debug for Desktop {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Desktop")
            .field("area", &self.area)
            .field("clients", &self.clients.len())
            .field("surfaces", &self.surfaces.len())
            .field("focus", &self.focus)
            .finish_non_exhaustive()
    }
}

impl Desktop {
    /// An empty desktop whose workspace is `area`, with the default layers.
    #[must_use]
    pub fn new(area: Rect) -> Self {
        Desktop {
            area,
            layers: default_stack(),
            clients: Slab::default(),
            surfaces: Slab::default(),
            focus: None,
            events: VecDeque::new(),
            journal: VecDeque::new(),
        }
    }

    /// The workspace windows are placed in.
    #[must_use]
    pub fn area(&self) -> Rect {
        self.area
    }

    /// Change the workspace (the output was resized). Filled windows fill
    /// the new one; floating windows are kept reachable.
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
            let Some(s) = self.surfaces.get_mut(id) else {
                continue;
            };
            let rect = match s.state {
                WindowState::Filled { .. } => area,
                WindowState::Floating => {
                    let size = fit(s.rect.size(), area);
                    Rect::from_parts(keep_reachable(s.rect.origin(), size, area), size)
                }
            };
            if rect != s.rect {
                s.rect = rect;
                self.emit(Event::Changed(id));
            }
        }
        Ok(())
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

    /// Every surface, from back to front.
    pub fn stack(&self) -> impl Iterator<Item = &Surface> {
        self.layers
            .iter()
            .flat_map(|l| l.surfaces.iter())
            .filter_map(|&id| self.surfaces.get(id))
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
                may_focus: launch == Launch::User,
                surfaces: Vec::new(),
            })
            .ok_or(Refused::TooManyClients)
    }

    /// Disconnect a client (it quit or failed): its surfaces go with it.
    pub fn disconnect(&mut self, client: ClientId) {
        let Some(c) = self.clients.remove(client) else {
            return;
        };
        for id in c.surfaces {
            self.remove_surface(id);
        }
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

    /// Where a window would be put if placed at `rect`: the rectangle
    /// [`Command::Place`] would give it. `None` for an unknown surface or a
    /// rectangle that is not finite.
    #[must_use]
    pub fn fitted(&self, surface: SurfaceId, rect: Rect) -> Option<Rect> {
        self.surfaces.get(surface)?;
        (rect.origin().is_finite()
            && rect.size().width.is_finite()
            && rect.size().height.is_finite())
        .then(|| {
            let size = fit(rect.size(), self.area);
            Rect::from_parts(keep_reachable(rect.origin(), size, self.area), size)
        })
    }

    /// The windows of every window layer, from back to front.
    fn windows(&self) -> Vec<SurfaceId> {
        self.layers
            .iter()
            .filter(|l| l.kind == LayerKind::Windows)
            .flat_map(|l| l.surfaces.iter().copied())
            .collect()
    }

    /// Apply a command from a trusted actor.
    pub fn command(&mut self, actor: Actor, command: Command) -> Result<(), Refused> {
        match command {
            Command::Focus(id) => {
                self.window(id)?;
                self.set_focus(Some(id));
            }
            Command::Raise(id) => {
                self.window(id)?;
                self.raise(id);
            }
            Command::Move { surface, to } => {
                let s = self.window(surface)?;
                if s.is_filled() {
                    return Err(Refused::Filled(surface));
                }
                if !to.is_finite() {
                    return Err(Refused::InvalidGeometry);
                }
                let size = s.rect.size();
                let origin = keep_reachable(to, size, self.area);
                self.set_rect(surface, Rect::from_parts(origin, size), None);
            }
            Command::Place { surface, rect } => {
                self.window(surface)?;
                let rect = self.fitted(surface, rect).ok_or(Refused::InvalidGeometry)?;
                self.set_rect(surface, rect, Some(WindowState::Floating));
            }
            Command::Arrange { surface, to } => {
                let s = self.window(surface)?;
                let current = match s.state {
                    WindowState::Filled { restore } => restore,
                    WindowState::Floating => s.rect,
                };
                let rect = arrange::place(to, current, self.area);
                let rect = self.fitted(surface, rect).ok_or(Refused::InvalidGeometry)?;
                self.set_rect(surface, rect, Some(WindowState::Floating));
            }
            Command::Nudge { surface, direction } => {
                let s = self.window(surface)?;
                if s.is_filled() {
                    return Err(Refused::Filled(surface));
                }
                let step = direction.step(NUDGE);
                let rect = s.rect;
                let to = Point::new(rect.x + step.x, rect.y + step.y);
                let origin = keep_reachable(to, rect.size(), self.area);
                self.set_rect(surface, Rect::from_parts(origin, rect.size()), None);
            }
            Command::FocusToward(direction) => self.focus_toward(direction),
            Command::Cycle { back } => self.cycle(back),
            Command::Fill(id) => self.fill(id)?,
            Command::Restore(id) => self.restore(id)?,
            Command::ToggleFill(id) => {
                if self.window(id)?.is_filled() {
                    self.restore(id)?;
                } else {
                    self.fill(id)?;
                }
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
        Ok(())
    }

    /// Apply a request from `client`. A client may only name its own
    /// surfaces, and never moves focus or other windows.
    pub fn request(&mut self, client: ClientId, request: Request) -> Result<Reply, Refused> {
        if self.clients.get(client).is_none() {
            return Err(Refused::UnknownClient(client));
        }
        let reply = match &request {
            Request::OpenWindow {
                title,
                app_id,
                size,
            } => Reply::Opened(self.open_window(client, title, app_id, *size)?),
            Request::SetTitle { surface, title } => {
                check_text(title)?;
                self.owned(client, *surface)?;
                if let Some(s) = self.surfaces.get_mut(*surface) {
                    title.clone_into(&mut s.title);
                }
                self.emit(Event::Changed(*surface));
                Reply::Done
            }
            Request::SetAppId { surface, app_id } => {
                check_text(app_id)?;
                self.owned(client, *surface)?;
                if let Some(s) = self.surfaces.get_mut(*surface) {
                    app_id.clone_into(&mut s.app_id);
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
                    // Filled: the size applies when it is restored.
                    WindowState::Filled { restore } => {
                        let restore = Rect::from_parts(
                            keep_reachable(restore.origin(), size, self.area),
                            size,
                        );
                        let state = WindowState::Filled { restore };
                        self.set_rect(*surface, self.area, Some(state));
                    }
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
            Request::Destroy(surface) => {
                self.owned(client, *surface)?;
                self.remove_surface(*surface);
                Reply::Done
            }
        };
        self.record(Origin::Client(client), Change::Request(request));
        Ok(reply)
    }

    fn open_window(
        &mut self,
        client: ClientId,
        title: &str,
        app_id: &str,
        size: Size,
    ) -> Result<SurfaceId, Refused> {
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
        let may_focus = c.may_focus || self.focus.is_none();
        let layer = self
            .layers
            .iter()
            .position(|l| l.kind == LayerKind::Windows)
            .ok_or(Refused::NoWindowLayer)?;
        let size = fit(size, self.area);
        // Each window opens a step down and right of the last, so none
        // hides another exactly.
        let step = (self.layers[layer].surfaces.len() as f32) % CASCADE_STEPS * CASCADE;
        let centred = self.area.centre(size);
        let origin = keep_reachable(
            Point::new(centred.x + step, centred.y + step),
            size,
            self.area,
        );
        let layer_id = self.layers[layer].id;
        let id = self
            .surfaces
            .insert_with(|id| Surface {
                id,
                owner: client,
                role: Role::Window,
                layer: layer_id,
                rect: Rect::from_parts(origin, size),
                state: WindowState::Floating,
                title: title.to_owned(),
                app_id: app_id.to_owned(),
                attention: false,
                closing: false,
            })
            .ok_or(Refused::TooManySurfaces(client))?;
        self.layers[layer].surfaces.push(id);
        if let Some(c) = self.clients.get_mut(client) {
            c.surfaces.push(id);
            c.may_focus = false;
        }
        self.emit(Event::Opened(id));
        if may_focus {
            self.set_focus(Some(id));
        } else if let Some(s) = self.surfaces.get_mut(id) {
            s.attention = true;
        }
        Ok(id)
    }

    fn focus_toward(&mut self, direction: Direction) {
        let windows = self.windows();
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
        let windows = self.windows();
        if windows.len() < 2 {
            return;
        }
        if back {
            // The focused window goes to the back; the new front one
            // takes the focus.
            if let Some(f) = self.focus
                && let Some(layer) = self.surfaces.get(f).map(|s| s.layer)
                && let Some(l) = self.layers.iter_mut().find(|l| l.id == layer)
                && l.lower(f)
            {
                self.emit(Event::Changed(f));
            }
            let front = self.windows().last().copied();
            self.set_focus(front);
        } else {
            let backmost = windows.first().copied();
            self.set_focus(backmost);
        }
    }

    fn fill(&mut self, id: SurfaceId) -> Result<(), Refused> {
        let s = self.window(id)?;
        if let WindowState::Floating = s.state {
            let restore = s.rect;
            self.set_rect(id, self.area, Some(WindowState::Filled { restore }));
        }
        Ok(())
    }

    fn restore(&mut self, id: SurfaceId) -> Result<(), Refused> {
        let s = self.window(id)?;
        if let WindowState::Filled { restore } = s.state {
            let size = fit(restore.size(), self.area);
            let rect = Rect::from_parts(keep_reachable(restore.origin(), size, self.area), size);
            self.set_rect(id, rect, Some(WindowState::Floating));
        }
        Ok(())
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

    fn set_rect(&mut self, id: SurfaceId, rect: Rect, state: Option<WindowState>) {
        let Some(s) = self.surfaces.get_mut(id) else {
            return;
        };
        let state = state.unwrap_or(s.state);
        if s.rect != rect || s.state != state {
            s.rect = rect;
            s.state = state;
            self.emit(Event::Changed(id));
        }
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

    fn set_focus(&mut self, focus: Option<SurfaceId>) {
        if let Some(id) = focus {
            self.raise(id);
            if let Some(s) = self.surfaces.get_mut(id)
                && s.attention
            {
                s.attention = false;
                self.emit(Event::Changed(id));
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
        self.emit(Event::Closed {
            client: s.owner,
            surface: id,
        });
        if self.focus == Some(id) {
            // The front window of the topmost window layer takes over.
            let next = self
                .layers
                .iter()
                .rev()
                .filter(|l| l.kind == LayerKind::Windows)
                .find_map(|l| l.surfaces.last().copied());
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
        if matches!(event, Event::Changed(_)) && self.events.contains(&event) {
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
