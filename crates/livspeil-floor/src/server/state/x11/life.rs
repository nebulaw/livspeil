// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! XWayland's life in a session (A78): one owner, one state. Whether it
//! runs, its process, display and window manager are recorded here and
//! nowhere else; every change of state goes through this module.
//!
//! A server that dies is buried at the end of the turn that saw it die,
//! outside Smithay's callbacks: its window manager and reader go, its
//! process is stopped, its windows close through the removal path of any
//! client, and its loop source goes, which disconnects its Wayland client
//! and removes its display's lock and sockets. A new one starts after the
//! policy's wait, normally on the same display number.

use std::os::unix::net::UnixStream;
use std::sync::Arc;
use std::time::{Duration, Instant};

use smithay::{
    reexports::{
        calloop::{
            RegistrationToken,
            timer::{TimeoutAction, Timer},
        },
        wayland_server::{Client, DisplayHandle, backend::ClientId},
    },
    wayland::xwayland_shell::XWaylandShellState,
    xwayland::{X11Wm, XWaylandEvent, xwm::XwmId},
};

use super::super::super::bounded_server_diagnostic;
use super::super::super::xwayland::{AfterDeath, XwaylandDown, XwaylandExit, XwaylandPolicy};
use super::display::spawn;
use super::process::{own_xwayland_process, stop_private_xwayland};
use super::reader::Reader;
use super::watchdog::{Cutoff, Limits, TurnClock, Turns, Watchdog, cut_off};
use super::{ClientKey, Data, Focus, FromFloor, ServerState};
use smithay::reexports::wayland_server::Resource as _;
use smithay::utils::IsAlive as _;

/// XWayland's life in this session, and what is left of its last server.
#[derive(Debug)]
pub(in crate::server::state) struct Keeper {
    life: Life,
    /// The loop sources of ended servers, until their Wayland clients are
    /// forgotten by the backend (see [`Grave`]).
    graves: Vec<Grave>,
    policy: XwaylandPolicy,
    /// The Floor's turns, once a watchdog needs them.
    turns: Option<Arc<Turns>>,
    /// Starts to refuse, as a full system would (tests).
    #[cfg(test)]
    pub(in crate::server::state) fail_spawns: u32,
    /// Window managers of ended servers whose event source has not yet
    /// delivered its last event. Smithay asks for a manager by its id for
    /// every event its source delivers, so a manager lives until then; its
    /// connection is shut down when it retires, so that comes soon.
    retired: Vec<X11Wm>,
}

/// Where XWayland is in its life.
#[derive(Debug, Default)]
enum Life {
    /// Live has not asked for it.
    #[default]
    Off,
    /// Its process runs; it has not said it is ready.
    Starting(Xwayland),
    /// Ready: the Floor is its window manager.
    Running(Box<Running>),
    /// It died; a new one starts when the timer fires.
    Waiting {
        timer: RegistrationToken,
        /// Quick deaths in a row so far.
        streak: u32,
    },
    /// It is not started again in this session: why.
    Down(XwaylandDown),
}

/// XWayland, once started.
#[derive(Debug)]
pub(in crate::server::state) struct Xwayland {
    /// The private X display and its lock-owned process.
    display: u32,
    /// Its client key: every X11 window is its.
    key: ClientKey,
    /// Its Wayland client: disconnected when its source goes.
    client: Client,
    /// Its loop source: it holds the display's lock and sockets, and
    /// disconnects the client when it is removed.
    source: RegistrationToken,
    /// The timer that stops it if it is not ready in time.
    start_limit: Option<RegistrationToken>,
    /// Quick deaths in a row before it.
    streak: u32,
    /// Why it died, once it did: it is buried at the end of the turn.
    dead: Option<XwaylandExit>,
}

/// XWayland that is ready.
///
/// Fields drop in declaration order: the window manager and the reader
/// release their X11 connections before the server's client handle goes.
#[derive(Debug)]
struct Running {
    wm: X11Wm,
    /// The Floor's own connection: a window's initial state and its app.
    /// `None` when it could not be made (X11 windows still open).
    reader: Option<Reader>,
    /// Its watchdog: `None` when its thread could not start.
    watchdog: Option<Watchdog>,
    /// What stops it if it does not answer.
    cutoff: Arc<Cutoff>,
    /// Whether the manager's event source delivered its last event.
    closed: bool,
    server: Xwayland,
    ready_at: Instant,
}

/// A buried server's loop source, kept until its Wayland client is
/// forgotten. Removing the source kills the client, and Smithay takes the
/// process from its client data when it is told of the disconnection;
/// a client already killed and not yet forgotten would be told twice, so
/// the source waits for the backend to forget it.
#[derive(Debug)]
struct Grave {
    source: RegistrationToken,
    client: ClientId,
}

/// Where the backend is with a client.
#[derive(Debug, PartialEq, Eq)]
enum ClientLife {
    Connected,
    Killed,
    Forgotten,
}

fn client_life(dh: &DisplayHandle, id: &ClientId) -> ClientLife {
    let backend = dh.backend_handle();
    if backend.get_client_data(id.clone()).is_err() {
        return ClientLife::Forgotten;
    }
    let mut connected = false;
    backend.with_all_clients(|client| connected |= client == *id);
    if connected {
        ClientLife::Connected
    } else {
        ClientLife::Killed
    }
}

impl Keeper {
    pub(in crate::server::state) fn new(policy: XwaylandPolicy) -> Self {
        Keeper {
            life: Life::Off,
            graves: Vec::new(),
            policy,
            turns: None,
            #[cfg(test)]
            fail_spawns: 0,
            retired: Vec::new(),
        }
    }

    /// The server, starting or running.
    fn server(&self) -> Option<&Xwayland> {
        match &self.life {
            Life::Starting(x) => Some(x),
            Life::Running(r) => Some(&r.server),
            Life::Off | Life::Waiting { .. } | Life::Down(_) => None,
        }
    }

    fn server_mut(&mut self) -> Option<&mut Xwayland> {
        match &mut self.life {
            Life::Starting(x) => Some(x),
            Life::Running(r) => Some(&mut r.server),
            Life::Off | Life::Waiting { .. } | Life::Down(_) => None,
        }
    }

    /// The window manager, once it runs.
    pub(in crate::server::state) fn wm_mut(&mut self) -> Option<&mut X11Wm> {
        match &mut self.life {
            Life::Running(r) => Some(&mut r.wm),
            _ => None,
        }
    }

    /// Whether `id` is the running server's window manager (and not one
    /// of an ended server).
    pub(in crate::server::state) fn serves(&self, id: XwmId) -> bool {
        matches!(&self.life, Life::Running(r) if r.wm.id() == id)
    }

    /// Window manager `id`: the running one, or one that retired and still
    /// has events to deliver.
    pub(in crate::server::state) fn wm_for(&mut self, id: XwmId) -> Option<&mut X11Wm> {
        if let Life::Running(r) = &mut self.life
            && r.wm.id() == id
        {
            return Some(&mut r.wm);
        }
        self.retired.iter_mut().find(|wm| wm.id() == id)
    }

    /// The event source of window manager `id` delivered its last event:
    /// a retired manager goes. Returns whether it was the running one's.
    pub(in crate::server::state) fn source_closed(&mut self, id: XwmId) -> bool {
        if let Life::Running(r) = &mut self.life
            && r.wm.id() == id
        {
            r.closed = true;
            return true;
        }
        self.retired.retain(|wm| wm.id() != id);
        false
    }

    /// A running server ends: its manager is kept until its source's last
    /// event, and its connection is shut down so that comes soon.
    fn retire(&mut self, wm: X11Wm, closed: bool, cutoff: &Cutoff) {
        cutoff.disconnect();
        if !closed {
            self.retired.push(wm);
        }
    }

    /// The Floor's own connection, once it runs and could be made.
    pub(in crate::server::state) fn reader(&self) -> Option<&Reader> {
        match &self.life {
            Life::Running(r) => r.reader.as_ref(),
            _ => None,
        }
    }

    /// The running server did not answer the Floor's own question within
    /// the reply limit: it is cut off if the rule says so ([`cut_off`]).
    pub(in crate::server::state) fn unanswered(&self) {
        if let Life::Running(running) = &self.life
            && cut_off(
                running.cutoff.activity(),
                self.policy.reply_limit,
                self.limits(),
            )
        {
            running.cutoff.fire();
        }
    }

    fn limits(&self) -> Limits {
        Limits {
            reply: self.policy.reply_limit,
            stuck: self.policy.stuck_limit,
        }
    }

    /// Its client key: every X11 window is its.
    pub(in crate::server::state) fn key(&self) -> Option<ClientKey> {
        self.server().map(|x| x.key)
    }

    /// Its Wayland client.
    pub(in crate::server::state) fn client_id(&self) -> Option<ClientId> {
        self.server().map(|x| x.client.id())
    }

    /// Its private display number.
    pub(in crate::server::state) fn display(&self) -> Option<u32> {
        self.server().map(|x| x.display)
    }

    /// Whether a buried server's source still waits (tests).
    #[cfg(test)]
    pub(in crate::server::state) fn has_grave(&self) -> bool {
        !self.graves.is_empty()
    }

    /// What the Floor report says of it.
    pub(in crate::server::state) fn describe(&self) -> String {
        match &self.life {
            Life::Off => "not started".to_owned(),
            Life::Starting(x) => format!("starting on display :{}", x.display),
            Life::Running(r) => {
                format!("display :{}, client {}", r.server.display, r.server.key.0)
            }
            Life::Waiting { streak, .. } => {
                format!("stopped; starting again ({streak} quick deaths in a row)")
            }
            Life::Down(why) => why.to_string(),
        }
    }
}

impl ServerState {
    /// Start XWayland (once); Live is told how it went.
    pub(in crate::server::state) fn start_xwayland(&mut self) {
        if matches!(self.xwayland.life, Life::Off) {
            self.spawn_xwayland(0);
        }
    }

    /// Start a server, `streak` quick deaths after the last that served.
    fn spawn_xwayland(&mut self, streak: u32) {
        let key = ClientKey(self.next_client);
        self.next_client += 1;
        #[cfg(test)]
        if self.xwayland.fail_spawns > 0 {
            self.xwayland.fail_spawns -= 1;
            return self.xwayland_spawn_failed(streak, "Xwayland: refused by the test".to_owned());
        }
        let (xwayland, client) = match spawn(&self.dh, key) {
            Ok(started) => started,
            Err(e) => return self.xwayland_spawn_failed(streak, format!("Xwayland: {e}")),
        };
        let display = xwayland.display_number();
        let inserted =
            self.handle
                .insert_source(xwayland, |event, (), data: &mut Data| match event {
                    XWaylandEvent::Ready {
                        x11_socket,
                        display_number,
                    } => data.state.xwayland_ready(x11_socket, display_number),
                    XWaylandEvent::Error => data.state.xwayland_died(XwaylandExit::Failed(
                        "Xwayland stopped while starting".to_owned(),
                    )),
                });
        let source = match inserted {
            Ok(source) => source,
            Err(e) => {
                // The source is dropped with the error: the client is
                // disconnected and the display's files removed.
                stop_private_xwayland(display);
                return self.xwayland_spawn_failed(streak, format!("Xwayland source: {e}"));
            }
        };
        let limit = self.xwayland.policy.start_limit;
        let start_limit = self
            .handle
            .insert_source(
                Timer::from_duration(limit),
                move |_, (), data: &mut Data| {
                    if let Some(x) = data.state.xwayland.server_mut() {
                        x.start_limit = None;
                    }
                    data.state.xwayland_died(XwaylandExit::Failed(format!(
                        "not ready within {} ms",
                        limit.as_millis()
                    )));
                    TimeoutAction::Drop
                },
            )
            .inspect_err(|e| tracing::warn!("floor server: no XWayland start limit: {e}"))
            .ok();
        self.xwayland.life = Life::Starting(Xwayland {
            display,
            key,
            client,
            source,
            start_limit,
            streak,
            dead: None,
        });
    }

    /// A server could not be started. The first start gives X11 up (the
    /// system has no working XWayland); a restart's failure (no memory or
    /// descriptors just after a crash) is one more quick death, under the
    /// policy.
    fn xwayland_spawn_failed(&mut self, streak: u32, why: String) {
        if streak == 0 {
            return self.cannot_start_xwayland(why);
        }
        let why = XwaylandExit::Failed(bounded_server_diagnostic(why));
        self.after_xwayland_death(None, why, streak, None);
    }

    fn cannot_start_xwayland(&mut self, why: String) {
        let why = XwaylandDown::CannotStart(bounded_server_diagnostic(why));
        tracing::warn!(reason = %why, "floor server: no X11");
        self.xwayland.life = Life::Down(why.clone());
        self.out.send(FromFloor::Xwayland(Err(why)));
    }

    /// XWayland is ready: become its window manager, watch it, and tell
    /// Live.
    fn xwayland_ready(&mut self, socket: UnixStream, number: u32) {
        let Life::Starting(x) = &self.xwayland.life else {
            return;
        };
        let client = x.client.clone();
        // A second descriptor of the window manager's connection, to end
        // its waits if the server stops answering.
        let wm_socket = match socket.try_clone() {
            Ok(copy) => copy,
            Err(e) => {
                let why = format!("X11 window manager socket: {e}");
                return self.xwayland_died(XwaylandExit::Failed(why));
            }
        };
        // Watched from before the window manager starts: it asks the
        // server and waits as it starts.
        let limits = self.xwayland.limits();
        let cutoff = Arc::new(Cutoff::new(own_xwayland_process(number), wm_socket));
        let watchdog = self.turn_clock().and_then(|turns| {
            Watchdog::start(number, limits, turns, cutoff.clone())
                .inspect_err(|e| tracing::warn!("floor server: no X11 watchdog: {e}"))
                .ok()
        });
        let wm = match X11Wm::start_wm(self.handle.clone(), socket, client) {
            Ok(wm) => wm,
            Err(_) if cutoff.fired() => return self.xwayland_died(XwaylandExit::Unresponsive),
            Err(e) => {
                let why = bounded_server_diagnostic(format!("X11 window manager: {e}"));
                return self.xwayland_died(XwaylandExit::Failed(why));
            }
        };
        let limit = limits.reply;
        // Without it X11 windows still open, as before A34: none starts
        // fullscreen, and only XWayland's first takes the focus.
        let reader = Reader::connect(number, limit)
            .inspect_err(|e| tracing::warn!("floor server: X11 window states not read: {e}"))
            .ok();
        let Life::Starting(mut server) = std::mem::take(&mut self.xwayland.life) else {
            return;
        };
        if let Some(timer) = server.start_limit.take() {
            self.handle.remove(timer);
        }
        self.xwayland.life = Life::Running(Box::new(Running {
            wm,
            reader,
            watchdog,
            cutoff,
            closed: false,
            server,
            ready_at: Instant::now(),
        }));
        tracing::info!("floor server: X11 on DISPLAY=:{number}");
        self.out.send(FromFloor::Xwayland(Ok(number)));
    }

    /// What marks the Floor's turns for the watchdogs: its source is
    /// added to the loop once.
    fn turn_clock(&mut self) -> Option<Arc<Turns>> {
        if self.xwayland.turns.is_none() {
            let (clock, turns) = TurnClock::new();
            match self.handle.insert_source(clock, |(), (), _: &mut Data| {}) {
                Ok(_) => self.xwayland.turns = Some(turns),
                Err(e) => tracing::warn!("floor server: no turn clock: {e}"),
            }
        }
        self.xwayland.turns.clone()
    }

    /// The server died (the first cause seen is kept): it is buried at
    /// the end of the turn, outside the callback that saw it.
    pub(in crate::server::state) fn xwayland_died(&mut self, why: XwaylandExit) {
        if let Some(x) = self.xwayland.server_mut() {
            x.dead.get_or_insert(why);
        }
    }

    /// Bury a server that died in this turn, and tell Live what follows.
    fn bury_dead_xwayland(&mut self) {
        let dead = self.xwayland.server().is_some_and(|x| x.dead.is_some());
        if !dead {
            return;
        }
        let (server, served) = match std::mem::take(&mut self.xwayland.life) {
            Life::Starting(server) => (server, None),
            Life::Running(running) => {
                let Running {
                    wm,
                    reader,
                    watchdog,
                    cutoff,
                    closed,
                    server,
                    ready_at,
                } = *running;
                // Their X11 connections go before the client.
                self.xwayland.retire(wm, closed, &cutoff);
                drop(reader);
                drop(watchdog);
                (server, Some((ready_at.elapsed(), cutoff)))
            }
            other => {
                self.xwayland.life = other;
                return;
            }
        };
        let (served, cutoff) = served.unzip();
        let why = if cutoff.as_ref().is_some_and(|c| c.fired()) {
            XwaylandExit::Unresponsive
        } else {
            server.dead.clone().unwrap_or(XwaylandExit::Exited)
        };
        let (number, key, streak, dead) = (
            server.display,
            server.key,
            server.streak,
            server.client.id(),
        );
        // A server that died has nothing left to stop; one that does not
        // answer, whose window manager failed, or that was not ready in
        // time still runs.
        self.stop_xwayland(server, cutoff.as_deref());
        // The seat lets go of its windows now: its client may only be
        // cleaned up at the next dispatch.
        self.release_seat(|focus| match focus {
            Focus::X11(_) => true,
            Focus::Surface(surface) => {
                !surface.alive() || surface.client().is_some_and(|c| c.id() == dead)
            }
        });
        // Buffers its surfaces committed before they were associated.
        for (_, kept) in self.unpaired.drain() {
            kept.drop_now();
        }
        // Its windows close as any gone client's do.
        if let Ok(mut gone) = self.gone.lock() {
            gone.push(key);
        }
        self.forget_xwayland_serials();
        self.after_xwayland_death(Some(number), why, streak, served);
    }

    /// Stop a server's process, and keep its loop source in a grave until
    /// its client is forgotten (the source then goes with the display's
    /// lock and sockets).
    fn stop_xwayland(&mut self, server: Xwayland, cutoff: Option<&Cutoff>) {
        if let Some(timer) = server.start_limit {
            self.handle.remove(timer);
        }
        match cutoff {
            Some(cutoff) if cutoff.has_process() => cutoff.kill(),
            // No descriptor of its process: found and stopped by its lock.
            _ => stop_private_xwayland(server.display),
        }
        self.xwayland.graves.push(Grave {
            source: server.source,
            client: server.client.id(),
        });
    }

    /// What follows a death, by the policy: a wait before the next server,
    /// or the end of X11 for the session. Live is told either way.
    fn after_xwayland_death(
        &mut self,
        number: Option<u32>,
        why: XwaylandExit,
        streak: u32,
        served: Option<Duration>,
    ) {
        let down = match self.xwayland.policy.after_death(streak, served) {
            AfterDeath::Restart { after, streak } => {
                match self.wait_to_restart_xwayland(after, streak) {
                    Ok(()) => XwaylandDown::Restarting { why, after },
                    Err(down) => down,
                }
            }
            AfterDeath::GiveUp { streak } => {
                let down = XwaylandDown::GaveUp {
                    why,
                    deaths: streak,
                };
                self.xwayland.life = Life::Down(down.clone());
                down
            }
        };
        match &down {
            XwaylandDown::GaveUp { .. } | XwaylandDown::CannotStart(_) => {
                tracing::error!(x_display = ?number, reason = %down, "floor server: XWayland stopped");
            }
            _ => {
                tracing::warn!(x_display = ?number, reason = %down, "floor server: XWayland stopped")
            }
        }
        self.out.send(FromFloor::Xwayland(Err(down)));
    }

    /// Forget which surface a dead server's serials named. Smithay keeps
    /// them in the shell state for good, and a new server counts its
    /// serials from the start again: its windows would be paired with the
    /// dead server's surfaces and never open. Each server has a shell
    /// state (and global) of its own.
    fn forget_xwayland_serials(&mut self) {
        let fresh = XWaylandShellState::new::<ServerState>(&self.dh);
        let dead = std::mem::replace(&mut self.xwayland_shell, fresh);
        self.dh.remove_global::<ServerState>(dead.global());
    }

    /// Wait `after`, then start a server. Without a timer nothing would
    /// start it: X11 is down for the session, and that is what Live is
    /// told (it must not wait for a server that never comes).
    fn wait_to_restart_xwayland(
        &mut self,
        after: Duration,
        streak: u32,
    ) -> Result<(), XwaylandDown> {
        let timer =
            self.handle
                .insert_source(Timer::from_duration(after), |_, (), data: &mut Data| {
                    data.state.restart_xwayland();
                    TimeoutAction::Drop
                });
        match timer {
            Ok(timer) => {
                self.xwayland.life = Life::Waiting { timer, streak };
                Ok(())
            }
            Err(e) => {
                let why = format!("no restart timer: {e}");
                let down = XwaylandDown::CannotStart(bounded_server_diagnostic(why));
                self.xwayland.life = Life::Down(down.clone());
                Err(down)
            }
        }
    }

    fn restart_xwayland(&mut self) {
        if let Life::Waiting { streak, .. } = self.xwayland.life {
            self.close_xwayland_graves();
            self.spawn_xwayland(streak);
        }
    }

    /// Remove the sources of ended servers whose clients are forgotten:
    /// the displays' locks and sockets go with them. Returns whether a
    /// grave still waits.
    fn close_xwayland_graves(&mut self) -> bool {
        let graves = std::mem::take(&mut self.xwayland.graves);
        for grave in graves {
            if client_life(&self.dh, &grave.client) == ClientLife::Killed {
                self.xwayland.graves.push(grave);
            } else {
                self.handle.remove(grave.source);
            }
        }
        !self.xwayland.graves.is_empty()
    }

    /// Stop XWayland as the server shuts down: it is not started again.
    /// Its process is stopped, and its source goes once its client is
    /// forgotten. Returns the display it ran on, if one ran.
    pub(in crate::server::state) fn end_xwayland(&mut self) -> Option<u32> {
        let display = self.xwayland.display();
        let ended = XwaylandDown::CannotStart("the server stopped".to_owned());
        match std::mem::replace(&mut self.xwayland.life, Life::Down(ended)) {
            Life::Running(running) => {
                let Running {
                    wm,
                    closed,
                    cutoff,
                    server,
                    ..
                } = *running;
                self.xwayland.retire(wm, closed, &cutoff);
                self.stop_xwayland(server, Some(&cutoff));
            }
            Life::Starting(server) => self.stop_xwayland(server, None),
            Life::Waiting { timer, .. } => self.handle.remove(timer),
            Life::Off | Life::Down(_) => {}
        }
        display
    }
}

impl Data {
    /// After each turn: bury a server that died in it, and remove its
    /// source once the backend has forgotten its client (a dispatch makes
    /// it forget a client killed in this turn).
    pub(in crate::server::state) fn settle_xwayland(&mut self) {
        self.state.bury_dead_xwayland();
        if self.state.close_xwayland_graves() {
            if let Err(e) = self.display.dispatch_clients(&mut self.state) {
                tracing::debug!("floor server: dispatch: {e}");
            }
            self.state.close_xwayland_graves();
        }
    }
}
