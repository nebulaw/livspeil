// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The desktop and its clients, run together: commands go in, events are
//! carried to the clients, their requests come back through policy.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;
use std::rc::Rc;

use livspeil_desk::{
    Actor, ClientId, Command, Desktop, Event, Launch, Rect, Refused, Size, Surface, SurfaceId,
};
use livspeil_ui_core::{Element, GrabEvent, KeyEvent, div, text};
use livspeil_ui_theme::Theme;

use crate::client::{Client, ClientEvent, Configure, Outbox};
use crate::debug::{Category, EventLog, HostSnapshot, Severity, Snapshot, Target, snapshot};
use crate::frame::TITLE_BAR;

/// Rounds of events and requests carried per change before the rest waits
/// for the next one, so two clients cannot keep the desktop busy forever.
const ROUNDS: usize = 32;

/// Rounds of requests one client may send per [`Live::poll`].
const POLL_ROUNDS: usize = 256;

struct Slot {
    client: Box<dyn Client>,
    /// Why it stopped, once it failed. A failed client is never called
    /// again; its windows close without asking it.
    failed: Option<String>,
}

/// The desktop of Live Mode with its clients.
pub struct Live {
    desktop: Desktop,
    clients: HashMap<ClientId, Slot>,
    changes: Changes,
    notices: Vec<Notice>,
    /// What each window's client was last told of how it is shown.
    configured: HashMap<SurfaceId, Configure>,
    /// The focused window, as the clients were last told.
    focus: Option<SurfaceId>,
    /// The clients' overlays, oldest first (drawn in this order).
    overlays: Vec<Overlay>,
    /// Asked to leave the session.
    quit: bool,
    /// The seat's cursor plane shows the pointer.
    hardware_pointer: bool,
    /// Bounded causal history for the in-system debugger.  This is kept on
    /// Live's side of the client boundary; host/GPU diagnostics join later
    /// as separate snapshot adapters.
    debug_events: EventLog,
    /// Host/Floor diagnostics are published through a small value-only
    /// adapter.  Keeping the adapter shared avoids coupling the Live model to
    /// Linux GPU or Wayland types while still making host state observable.
    host_diagnostics: Option<Rc<RefCell<HostSnapshot>>>,
    /// Where the desktop's places are kept between sessions, and the
    /// generation last written there.
    places_file: Option<(PathBuf, u64)>,
}

/// The largest places file read.
const MAX_PLACES_FILE: u64 = 256 * 1024;

/// Where Live keeps where each app's windows last floated:
/// `livspeil/places.toml` under `$XDG_STATE_HOME` (default
/// `~/.local/state`). `env` reads an environment variable.
pub fn places_path(env: impl Fn(&str) -> Option<String>) -> Option<PathBuf> {
    crate::state_file::state_path(env, "places.toml")
}

/// The compositor layer used by an unframed client surface.
///
/// Lower layers are rendered first, and equal-layer surfaces retain insertion
/// order. `External` keeps X11 override-redirect windows above the Wayland
/// shell layers.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum OverlayLayer {
    /// A wallpaper or background surface.
    Background,
    /// A surface below ordinary application windows.
    Bottom,
    /// A surface above ordinary application windows.
    Top,
    /// A layer-shell overlay surface.
    Overlay,
    /// An externally positioned surface such as an X11 menu.
    #[default]
    External,
    /// An input-method candidate window. It must remain above every
    /// client-owned external overlay and never participates in hit testing.
    InputMethod,
    /// A client drag icon. It is the topmost visual surface and never
    /// participates in hit testing or focus.
    DragIcon,
}

impl OverlayLayer {
    /// Whether an overlay may become the UI pointer target. Protocol-owned
    /// candidate surfaces are visual-only: their input is handled by the
    /// focused application/IME path and must pass through to the desktop.
    #[must_use]
    pub const fn hit_testable(self) -> bool {
        !matches!(self, Self::InputMethod | Self::DragIcon)
    }
}

/// A client's unframed surface outside the desktop window model. The client
/// draws it ([`Client::overlay`]); Live places it at `rect` of the output.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Overlay {
    /// Its client.
    pub client: ClientId,
    /// The client's name for it.
    pub key: u64,
    /// Where it is on the output (logical pixels).
    pub rect: Rect,
    /// Where it sits in the compositor stack.
    pub layer: OverlayLayer,
}

/// What a system notice is about. Notices of one kind do not stack: a
/// second one while the first is shown is the same notice.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Topic {
    /// No tile has room for another window.
    TilesFull,
    /// As many workspaces as the desktop allows.
    Workspaces,
    /// As many apps, or windows of one app, as the desktop allows.
    Clients,
    /// `rules.toml` could not be read, or parts of it cannot apply.
    Rules,
    /// The launcher could not start an app.
    Launcher,
}

/// A system notice for the person, shown by the view.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Notice {
    /// Show `text` about `topic`; a `sticky` one stays until it is
    /// cleared or dismissed.
    Show {
        topic: Topic,
        title: Option<&'static str>,
        text: String,
        sticky: bool,
    },
    /// What was said about `topic` no longer holds.
    Clear(Topic),
}

/// The notice a refusal deserves, if the person must be told in words.
/// Refusals that only mean a key had nothing to do (a filled window
/// cannot move, there is no workspace 7, the last workspace stays) get
/// none; the window bumps instead. Refusals of a client's request that
/// come from its own mistakes (a foreign or stale handle, a title too
/// long, a size that is not valid) are for the terminal only.
pub(crate) fn notice_for(refused: &Refused) -> Option<Notice> {
    let (topic, text) = match refused {
        Refused::TilesFull => (
            Topic::TilesFull,
            "Maximum number of windows in tiling mode reached",
        ),
        Refused::TooManyWorkspaces => (Topic::Workspaces, "Maximum number of workspaces reached"),
        Refused::TooManyClients => (Topic::Clients, "Maximum number of apps reached"),
        Refused::TooManySurfaces(_) => (
            Topic::Clients,
            "Maximum number of windows for this app reached",
        ),
        _ => return None,
    };
    Some(Notice::Show {
        topic,
        title: None,
        text: text.to_owned(),
        sticky: false,
    })
}

/// How `surface` is shown, for its client.
fn configure_of(surface: &Surface, focused: bool) -> Configure {
    let rect = surface.rect();
    let fullscreen = surface.is_fullscreen();
    // A fullscreen window has no frame: its content is all of it.
    let bar = if fullscreen { 0.0 } else { TITLE_BAR };
    Configure {
        position: livspeil_desk::Point::new(rect.x, rect.y + bar),
        size: Size::new(rect.width, (rect.height - bar).max(1.0)),
        focused,
        filled: surface.is_filled(),
        tiled: surface.is_tiled(),
        resizing: false,
        fullscreen,
    }
}

/// What changed on the desktop since the view last looked, from its
/// events.
#[derive(Debug, Default)]
pub(crate) struct Changes {
    /// Windows opened, closed, or whose place, state, title, marks or
    /// focus changed.
    pub(crate) surfaces: HashSet<SurfaceId>,
    /// Another workspace is shown, workspaces were added or removed, or a
    /// window went to another one.
    pub(crate) workspaces: bool,
    /// Windows whose content is to be built again (it changed shape).
    pub(crate) redraw: HashSet<SurfaceId>,
}

impl std::fmt::Debug for Live {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Live")
            .field("desktop", &self.desktop)
            .field("clients", &self.clients.len())
            .finish()
    }
}

impl Live {
    /// An empty desktop over `area`.
    #[must_use]
    pub fn new(area: Rect) -> Self {
        Live {
            desktop: Desktop::new(area),
            clients: HashMap::new(),
            overlays: Vec::new(),
            changes: Changes::default(),
            notices: Vec::new(),
            configured: HashMap::new(),
            focus: None,
            quit: false,
            hardware_pointer: false,
            debug_events: EventLog::default(),
            host_diagnostics: None,
            places_file: None,
        }
    }

    /// A point-in-time, immutable view of Live's scene and protocol-owned
    /// overlays for the debugger.  Host and GPU stages are intentionally
    /// separate so a missing host adapter cannot be mistaken for a healthy
    /// client surface.
    #[must_use]
    pub(crate) fn debug_snapshot(&self) -> Snapshot {
        let host = self
            .host_diagnostics
            .as_ref()
            .map(|diagnostics| diagnostics.borrow().clone());
        snapshot(&self.desktop, &self.overlays, &self.debug_events, host)
    }

    /// Attach a value-only host diagnostics adapter.  The host owns the
    /// mutable side; Live only clones it when a debugger snapshot is read.
    #[cfg(target_os = "linux")]
    pub(crate) fn attach_host_diagnostics(&mut self, diagnostics: Rc<RefCell<HostSnapshot>>) {
        self.host_diagnostics = Some(diagnostics);
    }

    /// Enable or disable the bounded evidence collection used by the open
    /// forensic trace. The default is off: the debugger remains mounted and
    /// cheap, while the host renderer does no scene tracing or pixel sampling
    /// unless requested.
    pub(crate) fn set_debug_capture(&mut self, enabled: bool) {
        if let Some(diagnostics) = &self.host_diagnostics {
            let mut diagnostics = diagnostics.borrow_mut();
            diagnostics.capture_scene_evidence = enabled;
            diagnostics.capture_pixel_samples = enabled;
            if !enabled {
                diagnostics.scene.clear();
            }
        }
    }

    /// Record a bounded diagnostic event.  Callers provide a stable category
    /// and a short, non-sensitive message; detailed client payloads stay out
    /// of the retained UI history.
    pub(crate) fn debug_event(
        &mut self,
        category: Category,
        severity: Severity,
        target: Option<Target>,
        message: impl Into<String>,
    ) {
        self.debug_events.push(category, severity, target, message);
    }

    /// Start from the places kept at `path` (none if it is missing or
    /// cannot be read), and keep them there: they are written when a
    /// window closes and they changed.
    pub fn keep_places(&mut self, path: PathBuf) {
        let places = crate::state_file::read_bounded(&path, MAX_PLACES_FILE)
            .map(|text| livspeil_desk::Places::parse(&text))
            .unwrap_or_default();
        let generation = places.generation();
        self.desktop.set_places(places);
        self.places_file = Some((path, generation));
    }

    /// Write the places if they changed since they were last written.
    fn save_places(&mut self) {
        let Some((path, saved)) = &mut self.places_file else {
            return;
        };
        let places = self.desktop.places();
        if places.generation() == *saved {
            return;
        }
        match crate::state_file::write_atomically(path, &places.to_toml()) {
            Ok(()) => *saved = places.generation(),
            Err(e) => {
                tracing::warn!(path = %path.display(), error = %e, "could not keep window places");
                // Not tried again until they change again.
                *saved = places.generation();
            }
        }
    }

    /// The seat's cursor plane shows the pointer: Live draws no arrow.
    #[must_use]
    pub fn hardware_pointer(&self) -> bool {
        self.hardware_pointer
    }

    /// The cursor plane shows the pointer, or no longer does.
    pub fn set_hardware_pointer(&mut self, on: bool) {
        self.hardware_pointer = on;
    }

    /// The person asked to leave the session (mod+Shift+Q on the seat):
    /// the session host ends, the apps with it.
    #[must_use]
    pub fn quit_requested(&self) -> bool {
        self.quit
    }

    pub(crate) fn request_quit(&mut self) {
        self.quit = true;
    }

    /// Notices for the person since the last call.
    pub(crate) fn take_notices(&mut self) -> Vec<Notice> {
        std::mem::take(&mut self.notices)
    }

    /// Tell the person something (shown with the next drawing).
    pub(crate) fn notify(&mut self, notice: Notice) {
        self.notices.push(notice);
    }

    /// Note `refused`: logged, and told to the person when it needs words.
    fn refused(&mut self, what: &str, refused: &Refused) {
        tracing::warn!(reason = %refused, "desktop request refused: {what}");
        self.debug_event(
            Category::Desktop,
            Severity::Warn,
            None,
            format!("{what}: {refused}"),
        );
        if let Some(n) = notice_for(refused) {
            self.notices.push(n);
        }
    }

    /// The desktop, to read.
    #[must_use]
    pub fn desktop(&self) -> &Desktop {
        &self.desktop
    }

    /// What changed since the last call.
    pub(crate) fn take_changes(&mut self) -> Changes {
        std::mem::take(&mut self.changes)
    }

    /// The workspace changed size.
    pub fn set_area(&mut self, area: Rect) {
        if self.desktop.set_area(area).is_ok() {
            self.pump();
        }
    }

    /// The whole output changed: the area and the strip above it, what a
    /// fullscreen window covers.
    pub fn set_output(&mut self, output: Rect) {
        if self.desktop.set_output(output).is_ok() {
            self.pump();
        }
    }

    /// Replace the window rules; returns what in them cannot apply.
    pub fn set_rules(&mut self, rules: livspeil_desk::Rules) -> Vec<String> {
        let problems = self.desktop.set_rules(rules);
        self.pump();
        problems
    }

    /// Connect `client` and start it.
    pub fn launch(&mut self, launch: Launch, client: Box<dyn Client>) -> Result<ClientId, Refused> {
        let id = match self.desktop.connect(launch) {
            Ok(id) => id,
            Err(e) => {
                self.refused("refused to start an app", &e);
                return Err(e);
            }
        };
        self.clients.insert(
            id,
            Slot {
                client,
                failed: None,
            },
        );
        self.debug_event(
            Category::Desktop,
            Severity::Info,
            None,
            format!("client {id:?} connected ({launch:?})"),
        );
        self.call(id, |c, out| c.start(out));
        self.pump();
        Ok(id)
    }

    /// Apply a command from the person.
    pub fn command(&mut self, command: Command) -> Result<(), Refused> {
        let done = self.desktop.command(Actor::User, command);
        if let Err(e) = &done {
            self.refused("refused", e);
        }
        self.pump();
        done
    }

    /// What the client of `surface` shows in it, or what is shown instead
    /// when that client failed.
    pub fn content(&mut self, surface: SurfaceId, theme: &Theme) -> Element {
        let Some(owner) = self.desktop.surface(surface).map(|s| s.owner()) else {
            return div();
        };
        let shown = self.clients.get_mut(&owner).and_then(|slot| {
            if slot.failed.is_some() {
                return None;
            }
            match catch_unwind(AssertUnwindSafe(|| slot.client.content(surface, theme))) {
                Ok(el) => Some(el),
                Err(_) => {
                    slot.failed = Some("it stopped while drawing".to_owned());
                    None
                }
            }
        });
        shown.unwrap_or_else(|| {
            let colors = theme.colors();
            div()
                .w_full()
                .h_full()
                .flex_col()
                .items_center()
                .justify_center()
                .child(
                    text("This window stopped responding.")
                        .font_size(13.0)
                        .text_color(colors.text_secondary),
                )
        })
    }

    /// Call `f` on the client `id` with a fresh outbox, then send what it
    /// put there. A client that panics is marked failed and never called
    /// again.
    /// The desktop's answers go back to it ([`Client::answered`]).
    /// Returns how many requests it sent.
    fn call(&mut self, id: ClientId, f: impl FnOnce(&mut dyn Client, &mut Outbox)) -> usize {
        let Some(slot) = self.clients.get_mut(&id) else {
            return 0;
        };
        if slot.failed.is_some() {
            return 0;
        }
        let mut out = Outbox::default();
        let client = slot.client.as_mut();
        if catch_unwind(AssertUnwindSafe(|| f(client, &mut out))).is_err() {
            slot.failed = Some("it stopped while handling an event".to_owned());
            return 0;
        }
        let requests = out.take();
        let sent = requests.len();
        let mut answers = Vec::with_capacity(sent);
        for request in requests {
            let answer = self.desktop.request(id, request);
            if let Err(e) = &answer {
                self.refused(&format!("refused a request from {id}"), e);
            }
            answers.push(answer);
        }
        if !answers.is_empty()
            && let Some(slot) = self.clients.get_mut(&id)
        {
            let client = slot.client.as_mut();
            if catch_unwind(AssertUnwindSafe(|| client.answered(&answers))).is_err() {
                slot.failed = Some("it stopped while reading an answer".to_owned());
            }
        }
        sent
    }

    /// Messages arrived for the client `id` from outside: let it send what
    /// they ask for, then carry the desktop's events.
    pub fn poll(&mut self, id: ClientId) {
        for _ in 0..POLL_ROUNDS {
            if self.call(id, |c, out| c.poll(out)) == 0 {
                break;
            }
        }
        self.pump();
    }

    /// The client `id` is gone (its program quit or was cut off): its
    /// windows close without asking it.
    pub fn disconnect(&mut self, id: ClientId) {
        self.debug_event(
            Category::Protocol,
            Severity::Info,
            None,
            format!("client {id:?} disconnected"),
        );
        self.overlays.retain(|o| o.client != id);
        self.desktop.disconnect(id);
        self.pump();
        self.clients.remove(&id);
    }

    /// Show `client`'s overlay `key` at `rect` of the output, or move it
    /// there. This is the legacy external-overlay path used by X11 menus.
    pub fn set_overlay(&mut self, client: ClientId, key: u64, rect: Rect) {
        self.set_layer_overlay(client, key, rect, OverlayLayer::External);
    }

    /// Show or move an unframed surface in an explicit compositor layer.
    ///
    /// Updating an existing surface does not change its insertion order
    /// within the layer; changing its layer reorders it at the next stable
    /// sort. This makes repeated geometry commits deterministic while still
    /// allowing a layer-shell client to change `set_layer`.
    pub fn set_layer_overlay(
        &mut self,
        client: ClientId,
        key: u64,
        rect: Rect,
        layer: OverlayLayer,
    ) {
        let o = Overlay {
            client,
            key,
            rect,
            layer,
        };
        let target = Target::Overlay { client, key };
        match self
            .overlays
            .iter_mut()
            .find(|x| x.client == client && x.key == key)
        {
            Some(x) => *x = o,
            None => self.overlays.push(o),
        }
        self.overlays.sort_by_key(|overlay| overlay.layer);
        self.debug_event(
            Category::Composition,
            Severity::Info,
            Some(target),
            format!("overlay {target:?} placed at {rect:?}"),
        );
    }

    /// `client`'s overlay `key` is gone. Notify the model after.
    pub fn remove_overlay(&mut self, client: ClientId, key: u64) {
        let before = self.overlays.len();
        self.overlays
            .retain(|o| !(o.client == client && o.key == key));
        if self.overlays.len() != before {
            self.debug_event(
                Category::Composition,
                Severity::Info,
                Some(Target::Overlay { client, key }),
                "overlay removed",
            );
        }
    }

    /// The overlays, in the order they are drawn.
    #[must_use]
    pub fn overlays(&self) -> &[Overlay] {
        &self.overlays
    }

    /// What `overlay` shows, drawn by its client; nothing when the client
    /// is gone or failed.
    pub fn overlay_content(&mut self, overlay: Overlay, theme: &Theme) -> Element {
        let Some(slot) = self.clients.get_mut(&overlay.client) else {
            return div();
        };
        if slot.failed.is_some() {
            return div();
        }
        let client = slot.client.as_mut();
        match catch_unwind(AssertUnwindSafe(|| client.overlay(overlay.key, theme))) {
            Ok(el) => el,
            Err(_) => {
                slot.failed = Some("it stopped while drawing".to_owned());
                div()
            }
        }
    }

    /// A key Live's own keys did not take: the focused window's client may
    /// take it. Returns whether it did.
    pub fn key(&mut self, key: &KeyEvent) -> bool {
        let Some((surface, owner)) = self
            .desktop
            .focus()
            .and_then(|f| self.desktop.surface(f))
            .map(|s| (s.id(), s.owner()))
        else {
            return false;
        };
        let Some(slot) = self.clients.get_mut(&owner) else {
            return false;
        };
        if slot.failed.is_some() {
            return false;
        }
        let client = slot.client.as_mut();
        match catch_unwind(AssertUnwindSafe(|| client.key(surface, key))) {
            Ok(taken) => taken,
            Err(_) => {
                slot.failed = Some("it stopped while handling a key".to_owned());
                false
            }
        }
    }

    /// While the host holds the pointer: the focused window's client hears
    /// its raw motion, or that the hold ended.
    pub fn grab(&mut self, event: &GrabEvent) {
        let Some((surface, owner)) = self
            .desktop
            .focus()
            .and_then(|f| self.desktop.surface(f))
            .map(|s| (s.id(), s.owner()))
        else {
            return;
        };
        let Some(slot) = self.clients.get_mut(&owner) else {
            return;
        };
        if slot.failed.is_some() {
            return;
        }
        let client = slot.client.as_mut();
        if catch_unwind(AssertUnwindSafe(|| client.grab(surface, event))).is_err() {
            slot.failed = Some("it stopped while following the pointer".to_owned());
        }
    }

    /// The pointer moved on the desktop: every client hears of it before
    /// (`before`) and after the content under it saw the move.
    pub fn pointer_moved(&mut self, before: bool) {
        for slot in self.clients.values_mut() {
            if slot.failed.is_some() {
                continue;
            }
            let client = slot.client.as_mut();
            if catch_unwind(AssertUnwindSafe(|| client.pointer_moved(before))).is_err() {
                slot.failed = Some("it stopped while following the pointer".to_owned());
            }
        }
    }

    /// Tell clients the host's absolute logical pointer position. This is a
    /// separate notification from enter/leave and motion dispatch because a
    /// visual-only protocol surface must follow the pointer over the whole
    /// desktop without becoming an input target.
    pub fn pointer_position(&mut self, x: f32, y: f32) {
        for slot in self.clients.values_mut() {
            if slot.failed.is_some() {
                continue;
            }
            let client = slot.client.as_mut();
            if catch_unwind(AssertUnwindSafe(|| client.pointer_position(x, y))).is_err() {
                slot.failed = Some("it stopped while following the pointer position".to_owned());
            }
        }
    }

    /// The host lost the pointer without a final motion event. Forward the
    /// boundary to every client so protocol-backed clients can send their
    /// `wl_pointer.leave` through the Floor.
    pub fn pointer_left(&mut self) {
        for slot in self.clients.values_mut() {
            if slot.failed.is_some() {
                continue;
            }
            let client = slot.client.as_mut();
            if catch_unwind(AssertUnwindSafe(|| client.pointer_left())).is_err() {
                slot.failed = Some("it stopped while following the pointer".to_owned());
            }
        }
    }

    /// While `surface` is resized by hand, tell its client the size the
    /// pointer gives it (`rect`, its frame included, in whole pixels), so
    /// it draws at that size before the desktop places it there.
    pub fn resizing(&mut self, surface: SurfaceId, rect: Rect) {
        self.reconfigure_as(surface, |c| {
            c.size = Size::new(
                rect.width.round(),
                (rect.height - TITLE_BAR).round().max(1.0),
            );
            c.resizing = true;
        });
    }

    /// The content of `surface` changed shape (a client's picture of
    /// another size): its window builds it again on the next frame.
    /// Notify the model after.
    pub fn redraw(&mut self, surface: SurfaceId) {
        self.changes.redraw.insert(surface);
    }

    /// A resize by hand of `surface` ended or was cancelled: tell its
    /// client how it is shown now.
    pub fn resized(&mut self, surface: SurfaceId) {
        self.reconfigure(surface);
    }

    /// Tell the client of `surface` how it is shown, if that changed.
    fn reconfigure(&mut self, surface: SurfaceId) {
        self.reconfigure_as(surface, |_| {});
    }

    /// Tell the client of `surface` how it is shown, changed by `change`,
    /// if that is not what it was last told.
    fn reconfigure_as(&mut self, surface: SurfaceId, change: impl FnOnce(&mut Configure)) {
        let focus = self.desktop.focus();
        let Some((owner, mut configure)) = self
            .desktop
            .surface(surface)
            .map(|s| (s.owner(), configure_of(s, focus == Some(surface))))
        else {
            return;
        };
        change(&mut configure);
        if self.configured.get(&surface) == Some(&configure) {
            return;
        }
        self.configured.insert(surface, configure);
        self.call(owner, |c, out| {
            c.event(ClientEvent::Configure(surface, configure), out);
        });
    }

    /// Carry the desktop's events to the clients until nothing is left (or
    /// the round limit is reached).
    fn pump(&mut self) {
        for _ in 0..ROUNDS {
            let events = self.desktop.take_events();
            if events.is_empty() {
                return;
            }
            for event in events {
                self.deliver(event);
            }
        }
    }

    fn note(&mut self, event: &Event) {
        let changes = &mut self.changes;
        match *event {
            Event::Opened(s) | Event::Changed(s) | Event::Closed { surface: s, .. } => {
                changes.surfaces.insert(s);
            }
            Event::Focus(s) => changes.surfaces.extend(s),
            Event::Workspaces => changes.workspaces = true,
            Event::CloseRequested { .. } => {}
        }
    }

    fn deliver(&mut self, event: Event) {
        self.note(&event);
        match event {
            Event::Changed(s) => return self.reconfigure(s),
            Event::Focus(now) => {
                // The window that loses the focus hears first.
                let was = std::mem::replace(&mut self.focus, now);
                for s in [was.filter(|&w| Some(w) != now), now].into_iter().flatten() {
                    self.reconfigure(s);
                }
                return;
            }
            Event::Closed { surface, .. } => {
                self.configured.remove(&surface);
                self.save_places();
            }
            _ => {}
        }
        let (client, event) = match event {
            Event::Opened(s) => match self.desktop.surface(s) {
                Some(surface) => (surface.owner(), ClientEvent::Opened(s)),
                None => return,
            },
            Event::CloseRequested { client, surface } => {
                let failed = self
                    .clients
                    .get(&client)
                    .is_none_or(|slot| slot.failed.is_some());
                if failed {
                    // Nobody to ask: the window goes.
                    let _ = self
                        .desktop
                        .command(Actor::User, Command::ForceClose(surface));
                    return;
                }
                (client, ClientEvent::CloseRequested(surface))
            }
            Event::Closed { client, surface } => (client, ClientEvent::Closed(surface)),
            Event::Focus(_) | Event::Changed(_) | Event::Workspaces => return,
        };
        self.call(client, |c, out| c.event(event, out));
        if let ClientEvent::Opened(s) = event {
            self.reconfigure(s);
        }
        // A client that failed while asked to close cannot answer: the
        // window goes now rather than at the next press.
        if let ClientEvent::CloseRequested(surface) = event
            && self
                .clients
                .get(&client)
                .is_some_and(|s| s.failed.is_some())
        {
            let _ = self
                .desktop
                .command(Actor::User, Command::ForceClose(surface));
        }
    }
}

#[cfg(test)]
mod overlay_tests {
    use super::{Live, OverlayLayer};
    use crate::client::Blank;
    use livspeil_desk::{Launch, Rect};

    #[test]
    fn ordered_layers_are_stable_within_each_layer() {
        let mut live = Live::new(Rect::new(0.0, 0.0, 800.0, 600.0));
        let first = live
            .launch(Launch::User, Box::new(Blank::new("first")))
            .unwrap();
        let second = live
            .launch(Launch::User, Box::new(Blank::new("second")))
            .unwrap();

        live.set_layer_overlay(
            first,
            10,
            Rect::new(0.0, 0.0, 10.0, 10.0),
            OverlayLayer::Top,
        );
        live.set_layer_overlay(
            second,
            20,
            Rect::new(0.0, 0.0, 10.0, 10.0),
            OverlayLayer::Background,
        );
        live.set_layer_overlay(
            first,
            11,
            Rect::new(0.0, 0.0, 10.0, 10.0),
            OverlayLayer::Top,
        );

        let overlays = live.overlays();
        assert_eq!(
            overlays
                .iter()
                .map(|overlay| overlay.key)
                .collect::<Vec<_>>(),
            [20, 10, 11]
        );
        assert_eq!(overlays[0].layer, OverlayLayer::Background);
        assert_eq!(overlays[1].layer, OverlayLayer::Top);
        assert_eq!(overlays[2].layer, OverlayLayer::Top);
    }

    #[test]
    fn moving_a_surface_between_layers_does_not_duplicate_it() {
        let mut live = Live::new(Rect::new(0.0, 0.0, 800.0, 600.0));
        let client = live
            .launch(Launch::User, Box::new(Blank::new("layered")))
            .unwrap();
        let rect = Rect::new(0.0, 0.0, 10.0, 10.0);

        live.set_layer_overlay(client, 7, rect, OverlayLayer::Bottom);
        live.set_layer_overlay(client, 7, rect, OverlayLayer::Overlay);

        assert_eq!(live.overlays().len(), 1);
        assert_eq!(live.overlays()[0].layer, OverlayLayer::Overlay);
    }

    #[test]
    fn input_method_surfaces_are_always_above_external_overlays() {
        let mut live = Live::new(Rect::new(0.0, 0.0, 800.0, 600.0));
        let client = live
            .launch(Launch::Background, Box::new(Blank::new("input-method")))
            .unwrap();
        let rect = Rect::new(0.0, 0.0, 10.0, 10.0);

        live.set_layer_overlay(client, 1, rect, OverlayLayer::InputMethod);
        live.set_layer_overlay(client, 2, rect, OverlayLayer::External);

        assert_eq!(
            live.overlays()
                .iter()
                .map(|overlay| overlay.layer)
                .collect::<Vec<_>>(),
            [OverlayLayer::External, OverlayLayer::InputMethod]
        );
    }

    #[test]
    fn input_method_surfaces_are_pointer_transparent() {
        assert!(!OverlayLayer::InputMethod.hit_testable());
        assert!(OverlayLayer::External.hit_testable());
        assert!(OverlayLayer::Overlay.hit_testable());
    }

    #[test]
    fn drag_icons_are_topmost_and_pointer_transparent() {
        assert!(OverlayLayer::DragIcon > OverlayLayer::InputMethod);
        assert!(!OverlayLayer::DragIcon.hit_testable());
    }

    #[test]
    fn where_an_apps_window_floated_is_kept_for_the_next_session() {
        use crate::client::Blank;
        use livspeil_desk::{Command, Launch};
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("livspeil").join("places.toml");
        let place = Rect::new(40.0, 30.0, 500.0, 400.0);

        let mut live = Live::new(Rect::new(0.0, 0.0, 1200.0, 800.0));
        live.keep_places(path.clone());
        live.launch(Launch::User, Box::new(Blank::new("a")))
            .expect("launch");
        let id = live.desktop().focus().expect("the window");
        live.command(Command::Place {
            surface: id,
            rect: place,
        })
        .expect("place");
        assert!(!path.exists(), "written when a window closes, not per move");
        live.command(Command::Close(id)).expect("close");
        assert!(path.exists(), "the places were not written");

        let mut next = Live::new(Rect::new(0.0, 0.0, 1200.0, 800.0));
        next.keep_places(path);
        next.launch(Launch::User, Box::new(Blank::new("b")))
            .expect("launch");
        let id = next.desktop().focus().expect("the window");
        let rect = next.desktop().surface(id).expect("surface").rect();
        assert_eq!(rect.size(), place.size());
    }
}
