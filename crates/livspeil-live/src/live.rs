// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The desktop and its clients, run together: commands go in, events are
//! carried to the clients, their requests come back through policy.

mod shell;
mod start;

pub(crate) use shell::show_launcher;

use std::collections::{BTreeSet, HashMap, HashSet};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;

use livspeil_desk::{
    Actor, ClientId, Command, Desktop, Event, Launch, Rect, Refused, Size, Surface, SurfaceId,
    WindowButtons, WindowState,
};
use livspeil_ui_core::{Element, GrabEvent, KeyEvent, MouseButton, div, text};
use livspeil_ui_theme::Theme;
use livspeil_ui_widgets::ToastTone;

use crate::HostMode;
use crate::client::{Client, ClientEvent, Configure, Outbox};
use crate::frame;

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
    /// Keys go to Live's own interface, and not to the desktop.
    interface_has_keyboard: bool,
    /// What each window on a stage is asked to draw for ([`Live::ask`]).
    asked: HashMap<SurfaceId, Asked>,
    /// Windows on a stage that the desktop gave another size, whose clients
    /// have not been told: the stage follows the desktop in this turn, and
    /// then says how they are seen.
    untold: BTreeSet<SurfaceId>,
    /// The focused window, as the clients were last told.
    focus: Option<SurfaceId>,
    /// The clients' overlays, oldest first (drawn in this order).
    overlays: Vec<Overlay>,
    /// The clients' popups, parents first (drawn in this order).
    popups: Vec<Popup>,
    /// Asked to leave the session.
    quit: bool,
    /// The seat's cursor plane shows the pointer.
    hardware_pointer: bool,
    /// Where the desktop's places are kept between sessions, and the
    /// generation last written there.
    places_file: Option<(PathBuf, u64)>,
    /// The screen emulated instead of the real one (the Debug mode).
    emulated: Option<crate::screen::Emulated>,
    /// While set, Live's own keys go to the focused app instead (the Debug
    /// mode's lock; its own keys still work).
    keys_locked: bool,
    /// The core's end of what is told to the shell, once it is connected.
    shell: Option<shell::Port>,
    /// How apps are started.
    starter: start::Starter,
    /// The host Live runs in, as it was mounted.
    host: HostMode,
    /// Whether a font family can draw, asked of the fonts Live draws with
    /// (D128); none before it is mounted.
    families: Option<crate::config::FamilyCheck>,
}

/// The largest places file read.
const MAX_PLACES_FILE: u64 = 256 * 1024;

/// Where Live keeps where each app's windows last floated:
/// `livspeil/places.toml` under `$XDG_STATE_HOME` (default
/// `~/.local/state`). `env` reads an environment variable.
pub fn places_path(env: impl Fn(&str) -> Option<String>) -> Option<PathBuf> {
    livspeil_state_file::state_path(env, "places.toml")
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

/// What a client's popup belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PopupOver {
    /// A window of the desktop: the popup is in its workspace, above every
    /// window there, and hidden while the window is.
    Window(SurfaceId),
    /// An overlay of the same client, by its key: above it.
    Overlay(u64),
}

/// A client's popup (a menu, a tooltip): a surface with no frame, shown whole
/// wherever it is on the output. Its client draws it ([`Client::overlay`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Popup {
    /// Its client.
    pub client: ClientId,
    /// The client's name for it, among its overlays'.
    pub key: u64,
    /// What it belongs to.
    pub over: PopupOver,
    /// Where it is from the content of that (logical pixels), and its size.
    pub rect: Rect,
}

impl Popup {
    /// It as an overlay, on what is at `over` on the output.
    fn placed(&self, over: Rect) -> Overlay {
        Overlay {
            client: self.client,
            key: self.key,
            rect: Rect::new(
                over.x + self.rect.x,
                over.y + self.rect.y,
                self.rect.width,
                self.rect.height,
            ),
            layer: OverlayLayer::default(),
        }
    }
}

/// What a system notice is about. Notices of one kind do not stack: a
/// second one while the first is shown is the same notice.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Topic {
    /// No tile has room for another window.
    TilesFull,
    /// As many workspaces as the desktop allows.
    Workspaces,
    /// As many apps, or windows of one app, as the desktop allows.
    Clients,
    /// `rules.toml` could not be read, or parts of it cannot apply.
    Rules,
    /// A settings file (named) could not be applied (D100).
    Settings(&'static str),
    /// The settings files were exported, imported or reset (Settings,
    /// About).
    Exports,
    /// There is no room for a window in the memory apps may have (A77, A93).
    /// Only the Floor, which is Linux only, tells it.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    Memory,
}

impl Topic {
    /// What its toast is about ([`livspeil_ui_widgets::Toast::about`]).
    pub(crate) fn subject(self) -> String {
        format!("{self:?}")
    }

    /// The icon that says what it is about.
    pub(crate) fn icon(self) -> &'static str {
        match self {
            Topic::TilesFull => "filled/bx-layout",
            Topic::Workspaces => "filled/bx-layers",
            Topic::Clients => "filled/bx-windows",
            Topic::Rules | Topic::Settings(_) | Topic::Exports => "filled/bx-file-cog",
            Topic::Memory => "filled/bx-circuit-board",
        }
    }

    /// Neutral, but a warning when something the person did had no effect:
    /// an app that did not start, a file that was refused, a window there
    /// is no memory for.
    pub(crate) fn tone(self) -> ToastTone {
        match self {
            Topic::Rules | Topic::Settings(_) | Topic::Memory => ToastTone::Warning,
            _ => ToastTone::Info,
        }
    }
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

/// Where `surface`'s client content is, in output coordinates: below the
/// title bar, or all of it when it has none (fullscreen, or an app that
/// draws the bar).
pub(crate) fn content_rect(surface: &Surface) -> livspeil_desk::Rect {
    let rect = surface.rect();
    let bar = frame::title_bar(surface);
    livspeil_desk::Rect::new(
        rect.x,
        rect.y + bar,
        rect.width,
        (rect.height - bar).max(1.0),
    )
}

/// How `surface` is shown, for its client, with Live's buttons at `end`.
fn configure_of(surface: &Surface, focused: bool, end: WindowButtons) -> Configure {
    let content = content_rect(surface);
    let fullscreen = surface.is_fullscreen();
    Configure {
        position: livspeil_desk::Point::new(content.x, content.y),
        size: Size::new(content.width, content.height),
        focused,
        keyboard: focused,
        filled: surface.is_filled(),
        // Put away it is still what it was placed as.
        tiled: surface.state() == WindowState::Tiled,
        resizing: false,
        fullscreen,
        minimized: surface.is_minimized(),
        buttons: frame::buttons_place(surface, end),
    }
}

/// What a stage asks a window's app to draw for: the size of its whole rect,
/// and whether the pointer has it at that size.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Asked {
    size: Size,
    by_hand: bool,
}

/// How `surface` is shown, for its client: as the desktop has it, and where a
/// stage asks for another size than it is placed at (`asked`), at that one.
fn configure_as(
    surface: &Surface,
    focused: bool,
    end: WindowButtons,
    asked: Option<Asked>,
) -> Configure {
    let mut configure = configure_of(surface, focused, end);
    let Some(asked) = asked else {
        return configure;
    };
    let rect = surface.rect();
    if asked.size != Size::new(rect.width, rect.height) {
        configure.size = frame::content_size(asked.size, frame::title_bar(surface));
    }
    configure.resizing = asked.by_hand;
    configure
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
    /// Windows whose apps were told Live's buttons moved: one in process
    /// draws its view again ([`crate::Client::content_view`]).
    pub(crate) buttons: HashSet<SurfaceId>,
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
            popups: Vec::new(),
            changes: Changes::default(),
            notices: Vec::new(),
            configured: HashMap::new(),
            interface_has_keyboard: false,
            asked: HashMap::new(),
            untold: BTreeSet::new(),
            focus: None,
            quit: false,
            hardware_pointer: false,
            places_file: None,
            emulated: None,
            keys_locked: false,
            shell: None,
            starter: start::Starter::default(),
            host: HostMode::Augmented,
            families: None,
        }
    }

    /// Lay the desktop out for `emulated` instead of the real screen, or
    /// for the real one again (`None`); bounded (see [`crate::screen`]).
    pub fn set_emulated(&mut self, emulated: Option<crate::screen::Emulated>) {
        let emulated = emulated.and_then(crate::screen::Emulated::bounded);
        if emulated != self.emulated {
            tracing::info!(?emulated, "emulated screen changed");
            self.emulated = emulated;
        }
    }

    /// The screen emulated, if any.
    #[must_use]
    pub fn emulated(&self) -> Option<crate::screen::Emulated> {
        self.emulated
    }

    /// Lock or unlock the layout (the Debug mode's lock): while locked the
    /// desktop refuses the person's layout changes and frames cannot be
    /// dragged or resized.
    pub fn set_layout_locked(&mut self, locked: bool) {
        if locked != self.desktop.layout_locked() {
            tracing::info!(locked, "layout lock changed");
            self.desktop.set_layout_locked(locked);
        }
    }

    /// Lock or unlock Live's own keys (the Debug mode's lock): while
    /// locked they reach the focused app, all but the Debug mode's own.
    pub fn set_keys_locked(&mut self, locked: bool) {
        if locked != self.keys_locked {
            tracing::info!(locked, "desktop keys lock changed");
            self.keys_locked = locked;
        }
    }

    /// Whether Live's own keys are locked.
    #[must_use]
    pub fn keys_locked(&self) -> bool {
        self.keys_locked
    }

    /// The desktop's screen, logical size and scale, given the real one's:
    /// the one rule ([`crate::screen::screen`]).
    #[must_use]
    pub fn screen(
        &self,
        viewport: livspeil_ui_layout::Size,
        scale: f32,
    ) -> (livspeil_ui_layout::Size, f32) {
        crate::screen::screen(self.emulated, viewport, scale)
    }

    /// Start from the places kept at `path` (none if it is missing or
    /// cannot be read), and keep them there: they are written when a
    /// window closes and they changed.
    pub fn keep_places(&mut self, path: PathBuf) {
        let places = livspeil_state_file::read_bounded(&path, MAX_PLACES_FILE)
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
        match livspeil_state_file::write_atomically(path, &places.to_toml()) {
            Ok(()) => *saved = places.generation(),
            Err(e) => {
                tracing::warn!(path = %path.display(), error = %e, "could not keep window places");
                // Not tried again until they change again.
                *saved = places.generation();
            }
        }
    }

    /// The host Live runs in ([`crate::mount_for_mode`]'s mode; augmented
    /// until it is mounted), so a client can say what that host cannot
    /// apply.
    #[must_use]
    pub fn host(&self) -> HostMode {
        self.host
    }

    /// Ask `check` whether a family the theme names can draw.
    pub(crate) fn set_family_check(&mut self, check: crate::config::FamilyCheck) {
        self.families = Some(check);
    }

    /// What says whether a family the theme names can draw.
    pub(crate) fn family_check(&self) -> Option<&crate::config::FamilyCheck> {
        self.families.as_ref()
    }

    pub(crate) fn set_host(&mut self, host: HostMode) {
        self.host = host;
        self.offer_builtins();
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

    /// A new app started behind `client`, which hosts several (XWayland):
    /// its first window may take the focus (see
    /// [`livspeil_desk::Desktop::launched`]).
    pub fn launched(&mut self, client: ClientId) {
        if let Err(e) = self.desktop.launched(client) {
            self.refused("a new app could not take the focus", &e);
        }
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
        self.call(id, |c, out| c.start(out));
        self.pump();
        Ok(id)
    }

    /// Apply a command from the person.
    pub fn command(&mut self, command: Command) -> Result<(), Refused> {
        self.command_by(Actor::User, command)
    }

    fn command_by(&mut self, actor: Actor, command: Command) -> Result<(), Refused> {
        let done = self.desktop.command(actor, command);
        if let Err(e) = &done {
            self.refused("refused", e);
        }
        self.pump();
        done
    }

    /// The view the content of `surface` is, when its client runs in
    /// process and has not failed ([`Client::content_view`]).
    #[must_use]
    pub fn content_view(&self, surface: SurfaceId) -> Option<livspeil_ui_core::EntityId> {
        let owner = self.desktop.surface(surface)?.owner();
        let slot = self
            .clients
            .get(&owner)
            .filter(|slot| slot.failed.is_none())?;
        slot.client.content_view(surface)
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
        self.overlays.retain(|o| o.client != id);
        self.popups.retain(|p| p.client != id);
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
        match self
            .overlays
            .iter_mut()
            .find(|x| x.client == client && x.key == key)
        {
            Some(x) => *x = o,
            None => self.overlays.push(o),
        }
        self.overlays.sort_by_key(|overlay| overlay.layer);
    }

    /// `client`'s overlay or popup `key` is gone. Notify the model after.
    pub fn remove_overlay(&mut self, client: ClientId, key: u64) {
        self.overlays
            .retain(|o| !(o.client == client && o.key == key));
        self.popups
            .retain(|p| !(p.client == client && p.key == key));
    }

    /// Show a client's popup, or move it. Notify the model after.
    pub fn set_popup(&mut self, popup: Popup) {
        let same = |p: &&mut Popup| p.client == popup.client && p.key == popup.key;
        match self.popups.iter_mut().find(same) {
            Some(shown) => *shown = popup,
            None => self.popups.push(popup),
        }
    }

    /// The popups, in the order they are drawn.
    #[must_use]
    pub fn popups(&self) -> &[Popup] {
        &self.popups
    }

    /// The popups over windows of `stack` that are shown, each with its place
    /// on the output, in the order they are drawn.
    pub(crate) fn popups_over(&self, stack: &[SurfaceId]) -> Vec<Overlay> {
        let over_window = |popup: &Popup| {
            let PopupOver::Window(id) = popup.over else {
                return None;
            };
            let window = stack.contains(&id).then(|| self.desktop.surface(id))??;
            Some(popup.placed(content_rect(window)))
        };
        self.popups.iter().filter_map(over_window).collect()
    }

    /// The popups over `overlay`, as [`Self::popups_over`].
    pub(crate) fn popups_over_overlay(&self, overlay: Overlay) -> Vec<Overlay> {
        let over = PopupOver::Overlay(overlay.key);
        let popups = self.popups.iter();
        popups
            .filter(|p| p.client == overlay.client && p.over == over)
            .map(|p| p.placed(overlay.rect))
            .collect()
    }

    /// The overlays, in the order they are drawn.
    #[must_use]
    pub fn overlays(&self) -> &[Overlay] {
        &self.overlays
    }

    /// What `overlay` (or a popup in its place) shows, drawn by its client; nothing when the client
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

    /// A key was pressed and Live did not take it for itself: the focused
    /// window's client may. Returns whether it did.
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

    /// `key` was let go, wherever it was pressed and whoever has the keyboard
    /// now.
    pub fn key_released(&mut self, key: &KeyEvent) {
        self.tell_clients("following a key", |c| c.key_released(key));
    }

    /// Whether keys go to Live's own interface now (a menu, the launcher) and
    /// not to the desktop: then no app has the keyboard, and none can hold the
    /// pointer. The focused window stays the one in use.
    pub fn interface_has_keyboard(&mut self, has: bool) {
        if std::mem::replace(&mut self.interface_has_keyboard, has) != has
            && let Some(focused) = self.desktop.focus()
        {
            self.tell(focused);
        }
    }

    /// Live took a key for itself: every client's menus close.
    pub fn close_menus(&mut self) {
        self.tell_clients("closing its menus", |c| c.close_menus());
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
        self.tell_clients("following the pointer", |c| c.pointer_moved(before));
    }

    /// Tell clients the host's absolute logical pointer position. This is a
    /// separate notification from enter/leave and motion dispatch because a
    /// visual-only protocol surface must follow the pointer over the whole
    /// desktop without becoming an input target.
    pub fn pointer_position(&mut self, x: f32, y: f32) {
        self.tell_clients("following the pointer position", |c| {
            c.pointer_position(x, y);
        });
    }

    /// The host lost the pointer without a final motion event. Forward the
    /// boundary to every client so protocol-backed clients can send their
    /// `wl_pointer.leave` through the Floor.
    pub fn pointer_left(&mut self) {
        self.tell_clients("following the pointer", |c| c.pointer_left());
    }

    /// The pointer pressed on the stage, after the content under it saw
    /// the press: a client whose windows it missed closes their menus.
    pub fn pointer_pressed(&mut self) {
        self.tell_clients("following a press", |c| c.pointer_pressed());
    }

    /// `button` was let go, wherever it was pressed.
    pub fn pointer_released(&mut self, button: MouseButton) {
        self.tell_clients("following a release", |c| c.pointer_released(button));
    }

    /// Tell every working client something about the pointer or the keys; one
    /// that panics is marked failed (`while` says what it was doing).
    fn tell_clients(&mut self, while_: &str, mut tell: impl FnMut(&mut dyn Client)) {
        for slot in self.clients.values_mut() {
            if slot.failed.is_some() {
                continue;
            }
            let client = slot.client.as_mut();
            if catch_unwind(AssertUnwindSafe(|| tell(client))).is_err() {
                slot.failed = Some(format!("it stopped while {while_}"));
            }
        }
    }

    /// The stage says that the client of `surface` is to draw for a window of
    /// `size` (its frame included), which is not always the size it is placed
    /// at (D119): one that covers the window on its way to another size, or,
    /// `by_hand`, the size the pointer has it at, with more to follow. A
    /// window on no stage is asked for the size it is placed at.
    ///
    /// One the desktop has just given another size is told by
    /// [`Self::settle_sizes`], when the stage has followed the desktop: what
    /// it says before that is of where the window was going.
    pub(crate) fn ask(&mut self, surface: SurfaceId, size: Size, by_hand: bool) {
        if self.desktop.surface(surface).is_none() {
            return;
        }
        let asked = Asked { size, by_hand };
        let new = self.asked.insert(surface, asked) != Some(asked);
        if new && !self.untold.contains(&surface) {
            self.tell(surface);
        }
    }

    /// The stage has followed the desktop: the clients of the windows that
    /// got another size are told how they are seen now, once, with whatever
    /// else changed of them.
    pub(crate) fn settle_sizes(&mut self) {
        for surface in std::mem::take(&mut self.untold) {
            self.tell(surface);
        }
    }

    /// The content of `surface` changed shape (a client's picture of
    /// another size): its window builds it again on the next frame.
    /// Notify the model after.
    pub fn redraw(&mut self, surface: SurfaceId) {
        self.changes.redraw.insert(surface);
    }

    /// The desktop changed how `surface` is shown: its client is told. One on
    /// a stage that got another size waits for the stage, which says in this
    /// turn how it is seen: one message then carries both.
    fn reconfigure(&mut self, surface: SurfaceId) {
        let placed = self.desktop.surface(surface).map(|s| s.rect());
        let asked = self.asked.get(&surface).map(|asked| asked.size);
        match (placed, asked) {
            (Some(rect), Some(size)) if size != Size::new(rect.width, rect.height) => {
                self.untold.insert(surface);
            }
            _ => self.tell(surface),
        }
    }

    /// Tell the client of `surface` how it is shown, if that is not what it was
    /// last told: at the size the stage last said, which for one the desktop
    /// has just given another is the one it had.
    fn tell(&mut self, surface: SurfaceId) {
        let focus = self.desktop.focus();
        let Some(s) = self.desktop.surface(surface) else {
            return;
        };
        let owner = s.owner();
        let asked = self.asked.get(&surface).copied();
        let end = self.desktop.rules().window_buttons;
        let mut configure = configure_as(s, focus == Some(surface), end, asked);
        configure.keyboard &= !self.interface_has_keyboard;
        let was = self.configured.insert(surface, configure);
        if was == Some(configure) {
            return;
        }
        // An app in process draws its view again to keep them free.
        if was.map(|c| c.buttons) != Some(configure.buttons) {
            self.changes.buttons.insert(surface);
        }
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
                break;
            }
            for event in events {
                self.deliver(event);
            }
        }
        if let Some(port) = &mut self.shell {
            port.tell(&self.desktop);
        }
    }

    fn note(&mut self, event: &Event) {
        if let Some(port) = &mut self.shell {
            port.note(event);
        }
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
                // The window that loses the focus hears first, and both at
                // once, also on their way to another size: the keyboard goes
                // with the press that brought it (A99).
                let was = std::mem::replace(&mut self.focus, now);
                for s in [was.filter(|&w| Some(w) != now), now].into_iter().flatten() {
                    self.tell(s);
                }
                return;
            }
            Event::Closed { surface, .. } => {
                self.configured.remove(&surface);
                self.asked.remove(&surface);
                self.untold.remove(&surface);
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
mod ask_tests;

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

#[cfg(test)]
mod tests {
    use super::*;

    /// A87: every notice has an icon that is in the set, by its topic; a
    /// refused file is a warning.
    #[test]
    fn a_topic_says_what_it_is_about_with_an_icon_of_the_set() {
        let topics = [
            (Topic::TilesFull, "filled/bx-layout"),
            (Topic::Workspaces, "filled/bx-layers"),
            (Topic::Clients, "filled/bx-windows"),
            (Topic::Rules, "filled/bx-file-cog"),
            (Topic::Settings("theme.toml"), "filled/bx-file-cog"),
            (Topic::Memory, "filled/bx-circuit-board"),
        ];
        for (topic, icon) in topics {
            assert_eq!(topic.icon(), icon);
            let known = livspeil_ui_icons::IconId::from_name(icon);
            assert!(known.is_some(), "{icon}");
            let warns = topic.tone() == ToastTone::Warning;
            let refused = matches!(topic, Topic::Rules | Topic::Settings(_) | Topic::Memory);
            assert_eq!(warns, refused);
        }
    }
}
