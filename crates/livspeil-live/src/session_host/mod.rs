// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The Linux session host: Live on the seat, with no window (spec slice
//! T2).
//!
//! The Floor owns the seat, the screen and input; this host owns the UI's
//! clock and renderer, and crosses that boundary only through
//! [`FromSession`] and [`ToSession`](livspeil_floor::session::ToSession).
//!
//! Frames: the app is drawn only when it needs a frame, Live holds a free
//! screen buffer, and no frame is on its way to the screen: after a frame
//! is presented, the next waits for the vblank that showed it
//! ([`FromSession::Shown`]), so Live never draws faster than the screen.
//! Time comes from the real clock through the app's [`FrameScheduler`],
//! at the screen's refresh. While nothing needs drawing the host sleeps
//! until the Floor or an app says something; pausing (another console)
//! stops frames until the seat comes back.
//!
//! Direct scanout: when one opaque app picture is the whole screen and
//! nothing is drawn over it (`covering_surface`; the pointer on the
//! cursor plane), its GPU buffer goes to the screen as it is
//! (`ToSession::Scanout`) and no frame is drawn. The buffer goes back to
//! its client only once the screen let go of it. One the Floor refuses
//! is drawn from then on.
//!
//! VRR: asked for while an app is the whole screen (as for direct
//! scanout, whether or not its buffer goes to the screen as it is) and,
//! by default, draws steadily; off otherwise (`ToSession::Vrr`; the rule
//! is decided by the headless [`Presenter`]). The loop wakes when it should
//! go off after an idle,
//! even with nothing to draw.
//!
//! Damage: each frame is compared with the one before
//! ([`DamageTracker`]); a buffer is drawn only where it differs from what
//! the frame needs (the damage of the frames since it was last drawn,
//! [`DamageHistory`]), over what it shows, and not at all when nothing
//! visible changed. A new screen, a new scale, or the seat coming back
//! draws every buffer whole first.
//!
//! Apps: the Floor's Wayland server runs as in nested Live
//! ([`crate::nested::serve`]): `--spawn` and the launcher start apps as
//! its clients once the session's GPU is known, and their pictures (GPU
//! buffers with no copy, explicit sync) are drawn into each frame.

mod gpu_poller;
mod overlay;
mod presentation_ledger;
mod retained_frame;
mod settings;
mod state;
mod stats;
mod timing;

pub use settings::Settings;

use gpu_poller::GpuPoller;
use retained_frame::RetainedFrame;
use state::{State, composed_plan};

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, Instant};

use livspeil_floor::session::{DamageRect, Frame, FromSession, SessionOutput, ToSession};
use livspeil_ui_compositor::{
    ContentKind as PresentContentKind, Covering, DropReason, NodeId, OutputPlan, PresentDecision,
    PresenterInput, WaitReason,
};
use livspeil_ui_core::{App, Damage, EntityId, Model, covering_surface};
use livspeil_ui_host_winit::{SceneRenderer, SurfaceSource};

use crate::mode::{Drawn, FrameMark};
use livspeil_ui_layout::Size;

use crate::Live;
use crate::nested::serve;
use crate::nested::server::{ServerOptions, WindowId};
use crate::pictures::Direct;
use crate::seat::{Acceleration, Pointer, SeatOptions};
use crate::session::SessionScreen;
use crate::session_environment::SessionEnvironment;

static NEXT_SESSION_ID: AtomicU64 = AtomicU64::new(1);

fn next_session_id() -> u64 {
    (u64::from(std::process::id()) << 32)
        | (NEXT_SESSION_ID.fetch_add(1, Ordering::Relaxed) & u64::from(u32::MAX))
}

/// How long the host sleeps at most when nothing needs drawing.
const IDLE: Duration = Duration::from_millis(500);

/// `seat.toml`'s pointing devices as the Floor takes them.
fn input_settings(seat: &SeatOptions) -> livspeil_floor::session::InputSettings {
    use livspeil_floor::session::{Acceleration as A, InputSettings, PointerSettings};
    let pointer = |p: &Pointer| PointerSettings {
        natural_scroll: p.natural_scroll,
        acceleration: match p.acceleration {
            Acceleration::Adaptive => A::Adaptive,
            Acceleration::Flat => A::Flat,
        },
        speed: p.speed,
        scroll_speed: p.scroll_speed,
        tap_to_click: p.tap_to_click,
    };
    InputSettings {
        mouse: pointer(&seat.mouse),
        touchpad: pointer(&seat.touchpad),
    }
}

/// Run Live on the session's screen, serving real apps: the Floor's
/// Wayland server (as nested Live does, through [`crate::nested::serve`]),
/// `spawn` started once the GPU is known, the launcher starting apps.
///
/// This function does not create a window or enter winit. It blocks until
/// the person leaves (mod+Shift+Q, `Ok`), or the Floor reports that the
/// session stopped or the output is lost.
///
/// # Errors
/// When the session, its GPU or the Wayland server cannot be set up, or a
/// frame fails.
pub fn run<R: SceneRenderer>(
    mut app: App,
    renderer: R,
    size: (f32, f32),
    mounted: crate::Mounted,
    spawn: &[String],
    settings: Settings,
    output: Output,
) -> Result<(), String> {
    // The defaults, and `--scale`, until the first look at `seat.toml`
    // (before the first frame) applies the file (D100).
    let mut seat = SeatOptions::default();
    if let Some(scale) = settings.scale {
        seat.scale = scale;
    }
    let session_id = next_session_id();
    tracing::info!(
        session_id,
        width = size.0,
        height = size.1,
        "session host starting"
    );
    // One channel wakes the loop: the session's messages and the apps'.
    let (wake_tx, wake_rx) = mpsc::channel::<()>();
    let session_wake = wake_tx.clone();
    let publish_environment = matches!(output, Output::Seat);
    let wake = move || {
        let _ = session_wake.send(());
    };
    let (output, messages) = match output {
        Output::Seat => SessionOutput::start(Default::default(), wake),
        Output::Headless(options) => SessionOutput::start_headless(options, wake),
    }
    .map_err(|e| format!("cannot start the session output: {e}"))?;
    let (live, pointer_view) = (mounted.live, mounted.pointer);
    #[allow(clippy::cast_possible_truncation)]
    let server = ServerOptions {
        output: (size.0 as i32, size.1 as i32),
        scale: 1.0,
        listen: true,
        xwayland: true,
        // Frame generations are not yet safe to report across all cached
        // scanout and pause paths. Keep wp_presentation unadvertised until
        // those paths can provide exact output identity.
        presentation: false,
        layer_shell: false,
        text_input: false,
        ..ServerOptions::default()
    };
    let app_wake = wake_tx.clone();
    let modes = mounted.modes.clone();
    let (nested, _children) = serve(&app, mounted, server, spawn, move || {
        let _ = app_wake.send(());
    })?;
    let socket = nested
        .socket_name()
        .ok_or("the session Wayland server has no socket")?
        .to_owned();
    // Do not publish a display identity merely because the protocol socket
    // exists. A session can still fail to acquire DRM, choose a connector,
    // or enter its first modeset after `serve` succeeds. The activation
    // environment becomes ours only after the first usable physical screen
    // has crossed the Floor boundary; failed startup must not advertise a
    // dead Wayland display to D-Bus-activated applications.
    let pictures = nested.pictures();
    let sender = output.sender();
    // How the mice and touchpads behave (`seat.toml`).
    sender.send(ToSession::Input(input_settings(&seat)));
    let start = Instant::now();
    app.set_viewport(Size::new(size.0, size.1));
    let mut st = State::new(nested.sender(), Size::new(size.0, size.1), seat, session_id);
    modes.add("Timing", std::rc::Rc::new(st.timing.clone()));
    st.switches = modes.switches();
    st.timeline = modes.timeline();
    st.timeline.claim();
    st.switches.offer(crate::mode::Switch::NoScanout);
    st.switches.offer(crate::mode::Switch::ShowDamage);
    let settings = settings::Watch::new(settings, &app);
    let mut host = Host {
        app,
        retained_frame: RetainedFrame::default(),
        renderer,
        st,
        pictures,
        nested,
        gpu_poller: None,
        session_environment: None,
        publish_environment,
        socket,
        sender,
        wake: wake_tx,
        start,
        live,
        pointer_view,
        settings,
    };
    host.poll_settings(true);
    loop {
        match wake_rx.recv_timeout(host.wait()) {
            Ok(()) | Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => {
                return Err("the session output stopped unexpectedly".into());
            }
        }
        if let Some(error) = host.gpu_poller.as_ref().and_then(GpuPoller::failure) {
            return Err(format!("session GPU stopped: {error}"));
        }
        // Everything waiting: the session's messages, then the apps'.
        while let Ok(message) = messages.try_recv() {
            host.session_message(message)?;
        }
        host.poll_settings(false);
        if host.pump()? == Pumped::Quit {
            // Back to the console: the seat and the apps go as this
            // returns.
            return Ok(());
        }
        host.reconcile_presenter();
        host.draw()?;
    }
}

/// The screen a session runs on.
#[derive(Debug)]
pub enum Output {
    /// The seat's: the seat taken through libseat, its monitor through
    /// DRM and its devices through libinput (`livspeil wake`).
    Seat,
    /// A screen with no monitor, on a render node (the presentation tests):
    /// no input, and nothing published outside the process.
    Headless(livspeil_floor::session::HeadlessOptions),
}

/// Whether the session host goes on after the apps were pumped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Pumped {
    Go,
    Quit,
}

/// The session host's loop: the desktop, its renderer, the nested Floor
/// and the seat session's state, between wake-ups.
struct Host<R> {
    app: App,
    /// The last UI-produced frame. External surface commits may reuse its
    /// scene, but only while the UI has no invalidation of its own.
    retained_frame: RetainedFrame,
    renderer: R,
    st: State,
    pictures: crate::nested::Pictures,
    nested: crate::nested::Nested,
    gpu_poller: Option<GpuPoller>,
    /// The activation environment, published once the first usable
    /// screen crossed the Floor boundary (see [`run`]).
    session_environment: Option<SessionEnvironment>,
    /// Whether this session publishes it at all: the seat's does, a
    /// headless screen's never (nothing leaves the process).
    publish_environment: bool,
    socket: String,
    sender: livspeil_floor::session::SessionSender,
    wake: mpsc::Sender<()>,
    start: Instant,
    live: Model<Live>,
    pointer_view: Option<EntityId>,
    /// The settings files, applied as they are saved (D100).
    settings: settings::Watch,
}

/// What the output controller decided for one snapshot, and the plan to
/// acknowledge when the decision's route is taken. `plan` is `None` when the
/// controller refused the snapshot (the decision is then a wait).
#[derive(Clone, Copy, Debug)]
struct Decided {
    decision: PresentDecision,
    plan: Option<OutputPlan>,
}

/// How a turn's scanout attempt ended.
enum ScanOut {
    /// An app's buffer went to the screen as it is.
    Presented,
    /// Compose the scene, under this plan (none: not allowed this turn).
    Compose(Option<OutputPlan>),
}

impl<R: SceneRenderer> Host<R> {
    /// How long the loop may sleep: not at all when a frame may be drawn,
    /// else until the held key's next repeat (at most [`IDLE`]).
    fn wait(&mut self) -> Duration {
        let buffer_free = self
            .st
            .screen
            .as_ref()
            .is_some_and(|s| s.free_buffer().is_some());
        let needs = self.st.scheduler.should_draw(&self.app);
        let now = self.start.elapsed();
        let decision = self
            .presenter_decision(
                now,
                needs,
                buffer_free,
                self.st.presenter.covering().unwrap_or(None),
                false,
            )
            .decision;
        if decision.route().is_some() {
            return Duration::ZERO;
        }
        let repeat = self
            .st
            .input
            .next_repeat()
            .map_or(IDLE, |at| at.saturating_sub(now).min(IDLE));
        let retry = match decision {
            PresentDecision::Wait { retry_at, .. } => retry_at.map(|at| at.saturating_sub(now)),
            PresentDecision::Compose { .. } | PresentDecision::Scanout { .. } => None,
        };
        retry.map_or(repeat, |duration| repeat.min(duration))
    }

    /// Reconcile policy after input and app events, including idle VRR expiry.
    fn reconcile_presenter(&mut self) {
        let buffer_free = self
            .st
            .screen
            .as_ref()
            .is_some_and(|screen| screen.free_buffer().is_some());
        let decision = self.presenter_decision(
            self.start.elapsed(),
            self.st.scheduler.should_draw(&self.app),
            buffer_free,
            self.st.presenter.covering().unwrap_or(None),
            false,
        );
        self.ask_vrr(decision.decision.variable_refresh());
    }

    fn presenter_decision(
        &mut self,
        now: Duration,
        needs_frame: bool,
        buffer_available: bool,
        covering: Option<Covering>,
        scanout_allowed: bool,
    ) -> Decided {
        let decided = match self.st.presenter.decide(PresenterInput {
            now,
            screen_ready: self.st.screen.is_some(),
            needs_frame,
            buffer_available,
            covering,
            scanout_allowed,
            no_scanout: self.st.switches.is_on(crate::mode::Switch::NoScanout),
        }) {
            Ok(plan) => Decided {
                decision: plan.decision,
                plan: Some(plan),
            },
            Err(error) => {
                tracing::error!(
                    session_id = self.st.session_id,
                    error = %error,
                    "output controller rejected host snapshot"
                );
                Decided {
                    decision: PresentDecision::Wait {
                        reason: WaitReason::NoBuffer,
                        retry_at: None,
                        variable_refresh: self
                            .st
                            .presenter
                            .variable_refresh()
                            .unwrap_or(self.st.vrr),
                    },
                    plan: None,
                }
            }
        };
        self.ask_vrr(decided.decision.variable_refresh());
        decided
    }

    /// Ask the Floor for variable refresh `on`, when that changes.
    fn ask_vrr(&mut self, on: bool) {
        if on != self.st.vrr {
            self.st.vrr = on;
            self.sender.send(ToSession::Vrr(on));
        }
    }

    /// Take in one of the session's messages: the apps' buffers the screen
    /// let go of or refused, the state's handling, then the pause, resume,
    /// first screen and GPU that the Floor and the pictures follow.
    fn session_message(&mut self, message: FromSession) -> Result<(), String> {
        let paused = matches!(&message, FromSession::Paused);
        let resumed = matches!(&message, FromSession::Resumed);
        let accepted_screen = matches!(&message, FromSession::Screen(_));
        let prior_screen = self.st.screen.as_ref().map(SessionScreen::serial);
        // Apps' buffers the screen showed as they are.
        match &message {
            FromSession::Free {
                frame: Frame::Client(id),
                ..
            } => {
                self.pictures.off_screen(*id, false);
            }
            FromSession::Refused { id, .. } => {
                tracing::info!(
                    session_id = self.st.session_id,
                    buffer = id,
                    "direct scanout refused; drawing buffer"
                );
                self.pictures.off_screen(*id, true);
                self.app.request_frame();
            }
            // A screen `screen_connected` ignores as stale changes nothing:
            // the current screen still scans these buffers out.
            FromSession::Screen(info) if self.st.accepts_screen(info.serial) => {
                self.pictures.all_off_screen();
            }
            _ => {}
        }
        let attach = matches!(message, FromSession::Gpu { .. }) && self.st.gpu.is_none();
        self.st.handle(
            message,
            &self.sender,
            &mut self.app,
            self.start.elapsed(),
            (self.live, self.pointer_view),
        )?;
        if paused || resumed {
            self.st.restart_output("output epoch reset")?;
            self.ask_vrr(false);
        } else if accepted_screen
            && self.st.screen.as_ref().map(SessionScreen::serial) != prior_screen
        {
            self.ask_vrr(false);
        }
        if paused {
            // Return nested client leases before the Floor is told to
            // withdraw its seat. This ordering keeps a VT pause from racing
            // a new client commit into the renderer boundary.
            self.pictures.pause();
            self.nested.set_paused(true);
        } else if resumed {
            self.nested.set_paused(false);
            self.pictures.resume();
            // Another console's session may have published its display.
            if let Some(environment) = &mut self.session_environment {
                environment.resumed();
            }
        }
        if accepted_screen && self.publish_environment && self.session_environment.is_none() {
            self.session_environment = Some(SessionEnvironment::start(&self.socket));
        }
        if attach && let Some(gpu) = &self.st.gpu {
            // Apps draw on this GPU: the Floor offers what it imports, then
            // the programs asked for start.
            if self.gpu_poller.is_none() {
                let poller = GpuPoller::start(&gpu.context.device, self.wake.clone())?;
                self.pictures.poll_completions_with(poller.waker());
                self.gpu_poller = Some(poller);
            }
            self.pictures.attach(&gpu.surface_gpu());
        }
        Ok(())
    }

    /// Key repeats, the pointer, the apps' messages and the pictures'
    /// upkeep; whether the desktop asked to quit.
    fn pump(&mut self) -> Result<Pumped, String> {
        for event in self.st.input.repeats(self.start.elapsed()) {
            self.app.dispatch(event);
        }
        self.st.move_cursor(&self.app, &self.sender);
        self.nested.pump(&mut self.app);
        if let Some(session_environment) = &mut self.session_environment {
            session_environment.set_xwayland_display(self.nested.xdisplay().get());
        }
        self.pictures.maintain();
        if self.live.read(&self.app).quit_requested() {
            return Ok(Pumped::Quit);
        }
        if self.nested.is_stopped() {
            return Err("nested Floor server stopped; see the preceding server error".into());
        }
        Ok(Pumped::Go)
    }

    /// Draw a frame when one is due and a buffer is free: an app covering
    /// the screen goes to it as it is, else the damage is drawn into the
    /// free buffer.
    fn draw(&mut self) -> Result<(), String> {
        let buffer_free = self
            .st
            .screen
            .as_ref()
            .is_some_and(|screen| screen.free_buffer().is_some());
        let needs = self.st.scheduler.should_draw(&self.app);
        let decision = self.presenter_decision(
            self.start.elapsed(),
            needs,
            buffer_free,
            self.st.presenter.covering().unwrap_or(None),
            false,
        );
        if self.st.gpu.is_none() || decision.decision.route().is_none() {
            return Ok(());
        }
        let content_only = !self.app.needs_ui_frame()
            && self.app.picture_frame_requested()
            && self.retained_frame.is_some();
        let drawn = self.draw_now(content_only);
        self.st.keep_if_idle(self.start.elapsed())?;
        drawn
    }

    /// Draw the due frame: see [`Self::draw`].
    fn draw_now(&mut self, content_only: bool) -> Result<(), String> {
        if self.st.timing.wanted() {
            let answer = livspeil_inspect::Inspection::of(&timing::Timing {
                st: &self.st,
                presenter: &self.st.presenter,
            });
            self.st.timing.answer(answer);
        }
        let began = Instant::now();
        let dt = self.st.scheduler.begin(self.start.elapsed());
        let mut frame = if content_only {
            // The retained scene is moved out for this output transaction so
            // damage tinting cannot clone it or mutate the copy kept for a
            // future content-only wake. It is restored on every successful
            // path below.
            self.retained_frame
                .take_content(&mut self.app)
                .ok_or("content-only output has no retained UI frame")?
        } else {
            self.app.draw_frame(dt)
        };
        self.st.scheduler.end(frame.needs_next_frame);
        // Damage: what this frame changed, then what the buffer it goes
        // into missed since it was last drawn.
        let viewport = self.app.viewport();
        let pictures = &mut self.pictures;
        let changed = self
            .st
            .damage
            .damage(&frame.scene, viewport, |s| pictures.changed(s));
        let show = self.st.switches.is_on(crate::mode::Switch::ShowDamage);
        let (changed, tint) = overlay::damage_with_tint(changed, &self.st.tint, show, viewport);
        let damaged = crate::mode::damaged_share(&changed, viewport);
        self.st.tint = tint;
        self.st.history.push(changed);
        let now = self.st.frames;
        self.st.frames += 1;
        if let Some(screen) = self.st.screen.as_mut() {
            for id in self.pictures.take_gone_scanouts() {
                screen.forget(id);
            }
        }
        // From here on the frame goes to the screen.
        let composing = Instant::now();
        let trace_at = self.start.elapsed();
        let ScanOut::Compose(plan) = self.scan_out_directly(&frame.scene, viewport, trace_at)?
        else {
            self.retained_frame.replace(frame);
            self.mark(began, composing, dt, Drawn::Scanout, damaged);
            return Ok(());
        };
        // The tint goes on top for this frame only.
        let own = frame.scene.commands.len();
        frame
            .scene
            .commands
            .extend(overlay::tint_commands(&self.st.tint));
        let drawn = self.draw_damage(&frame.scene, viewport, now, trace_at, plan);
        frame.scene.commands.truncate(own);
        let drawn = drawn?;
        if !drawn {
            self.refresh_now(&frame.scene, None);
        }
        self.mark(
            began,
            composing,
            dt,
            if drawn { Drawn::Composed } else { Drawn::Kept },
            damaged,
        );
        self.retained_frame.replace(frame);
        Ok(())
    }

    /// A draw that put nothing new on the screen: its refresh goes to the
    /// Floor now, with no flip to wait for, and answers frame callbacks only
    /// (the feedback of a frame still in flight is not its to end).
    /// Presenter keeps such draws to one a refresh, so a client committing
    /// only callbacks gets one answer a refresh; Presenter owns that rest
    /// interval.
    fn refresh_now(&self, scene: &livspeil_ui_core::Scene, direct: Option<WindowId>) {
        let windows = self.pictures.visible(scene, direct);
        self.pictures.refreshed_without_flip(&windows);
    }

    /// The Debug mode's timeline: this frame, begun at `began` `dt` seconds
    /// after the last, while the mode records.
    fn mark(&mut self, began: Instant, composing: Instant, dt: f32, drawn: Drawn, damaged: f32) {
        let timeline = &self.st.timeline;
        if !timeline.recording() {
            return;
        }
        let missed = self.st.vblank.missed.saturating_sub(self.st.missed_marked);
        self.st.missed_marked = self.st.vblank.missed;
        timeline.set_budget(self.st.scheduler.interval());
        timeline.push(FrameMark {
            interval: Duration::from_secs_f32(dt.max(0.0)),
            work: Some(began.elapsed()),
            compose: Some(composing.elapsed()),
            drawn: Some(drawn),
            damaged: Some(damaged),
            missed: u32::try_from(missed).unwrap_or(u32::MAX),
        });
    }

    /// Present one opaque covering app directly when Presenter selects
    /// scanout and the Pictures adapter confirms the candidate is eligible.
    fn scan_out_directly(
        &mut self,
        scene: &livspeil_ui_core::Scene,
        viewport: Size,
        trace_at: Duration,
    ) -> Result<ScanOut, String> {
        let covering = self
            .live
            .read(&self.app)
            .hardware_pointer()
            .then(|| covering_surface(scene, viewport))
            .flatten();
        // Whether the covering app brought this frame, before scanout
        // takes it: a redraw of something else is not a frame of the app.
        let Some(screen_size) = self.st.screen.as_ref().map(SessionScreen::size) else {
            return Ok(ScanOut::Presented);
        };
        let new_frame = covering.is_some_and(|surface| self.pictures.changed(surface));
        let covering_facts = covering.map(|surface| Covering {
            surface: NodeId(surface.0),
            content: match self.pictures.content(surface) {
                livspeil_floor::server::ContentKind::None => PresentContentKind::Unknown,
                livspeil_floor::server::ContentKind::Photo => PresentContentKind::Photo,
                livspeil_floor::server::ContentKind::Video => PresentContentKind::Video,
                livspeil_floor::server::ContentKind::Game => PresentContentKind::Game,
            },
            new_frame,
        });
        let no_scanout = self.st.switches.is_on(crate::mode::Switch::NoScanout);
        let scanout_allowed = covering.is_some_and(|surface| {
            !no_scanout
                && self.st.seat.scanout.allows(self.pictures.content(surface))
                && self.pictures.scanout_eligible(surface, screen_size)
        });
        let decided =
            self.presenter_decision(trace_at, true, true, covering_facts, scanout_allowed);
        let decision = decided.decision;
        // The plan to compose under, when this turn ends in composition.
        let mut compose = decided.plan.and_then(composed_plan);
        let direct = match decision {
            PresentDecision::Scanout { surface, .. }
                if scanout_allowed
                    && !no_scanout
                    && covering == Some(livspeil_ui_core::SurfaceId(surface.0)) =>
            {
                self.pictures
                    .scanout(livspeil_ui_core::SurfaceId(surface.0), screen_size)
                    .map(|direct| (WindowId(surface.0), direct))
            }
            _ => None,
        };
        if matches!(decision, PresentDecision::Scanout { .. }) && direct.is_none() {
            tracing::debug!(
                session_id = self.st.session_id,
                frame_id = self.st.frames,
                "scanout candidate unavailable at transfer; selecting composition"
            );
            compose = self.select_composition(self.start.elapsed(), covering_facts);
        }
        if direct.is_some() != self.st.direct {
            self.st.direct = direct.is_some();
            tracing::info!(
                session_id = self.st.session_id,
                frame_id = self.st.frames,
                direct = self.st.direct,
                "direct scanout state changed"
            );
        }
        let direct_presented = match direct {
            None => false,
            Some((window, Direct::Showing)) => {
                self.refresh_now(scene, Some(window));
                true
            }
            Some((window, Direct::Present { id, plane, size })) => {
                let visible = self.pictures.visible(scene, Some(window));
                let trace_id = self.st.begin_presentation(&visible, trace_at)?;
                if self
                    .st
                    .screen
                    .as_mut()
                    .is_some_and(|screen| screen.scanout(id, plane, size))
                {
                    self.st.frame_submitted(
                        "direct output submission",
                        Frame::Client(id),
                        trace_id,
                        decided.plan,
                        self.start.elapsed(),
                    )?;
                } else {
                    self.st.drop_presentation(
                        trace_id,
                        DropReason::NoBuffer,
                        self.start.elapsed(),
                    )?;
                    self.pictures.off_screen(id, false);
                    self.refresh_now(scene, None);
                    let compose = self.select_composition(self.start.elapsed(), covering_facts);
                    return Ok(ScanOut::Compose(compose));
                }
                true
            }
        };
        Ok(if direct_presented {
            ScanOut::Presented
        } else {
            ScanOut::Compose(compose)
        })
    }

    /// Plan composition after a scanout candidate fell through; the plan to
    /// submit the composed frame under, when the controller allows one.
    fn select_composition(
        &mut self,
        now: Duration,
        covering: Option<Covering>,
    ) -> Option<OutputPlan> {
        let covering = covering.map(|mut facts| {
            facts.new_frame = false;
            facts
        });
        self.presenter_decision(now, true, true, covering, false)
            .plan
            .and_then(composed_plan)
    }

    /// Draw what the free buffer missed since it was last drawn (frame
    /// `now`) into it, and queue the windows it shows for presentation
    /// feedback.
    /// Compose the damaged part of the frame into a free buffer and submit
    /// it; true when a frame was submitted.
    fn draw_damage(
        &mut self,
        scene: &livspeil_ui_core::Scene,
        viewport: Size,
        now: u64,
        trace_at: Duration,
        plan: Option<OutputPlan>,
    ) -> Result<bool, String> {
        // Composition needs the plan its route came from; without one the
        // controller did not allow a frame this turn.
        if plan.is_none() {
            return Ok(false);
        }
        let Some(buffer) = self
            .st
            .screen
            .as_ref()
            .filter(|_| self.st.gpu.is_some())
            .and_then(SessionScreen::free_buffer)
        else {
            return Ok(false);
        };
        let age = self
            .st
            .drawn_at
            .get(buffer)
            .copied()
            .flatten()
            .map(|at| usize::try_from(now - at).unwrap_or(usize::MAX));
        let damage = self.st.history.since(age, viewport);
        if damage.is_empty() {
            // Nothing visible changed: the screen keeps what it shows.
            return Ok(false);
        }
        let visible = self.pictures.visible(scene, None);
        let trace_id = self.st.begin_presentation(&visible, trace_at)?;
        let (Some(gpu), Some(screen)) = (self.st.gpu.as_ref(), self.st.screen.as_mut()) else {
            self.st
                .drop_presentation(trace_id, DropReason::NoBuffer, self.start.elapsed())?;
            return Ok(false);
        };
        let output_damage = physical_damage(&damage, self.st.scale, screen.size());
        let (pictures, app, renderer) = (&mut self.pictures, &mut self.app, &mut self.renderer);
        pictures.begin_frame();
        let drawn_result =
            screen.render_damaged(&gpu.context.queue, self.st.scale, output_damage, |target| {
                let mut source = |request| pictures.picture(app, request);
                renderer
                    .render_damaged(&gpu.context, target, scene, &mut source, &damage)
                    .map_err(|e| e.to_string())
            });
        pictures.end_frame();
        let buffer = match drawn_result {
            Ok(Some(buffer)) => buffer,
            Ok(None) => {
                self.st
                    .drop_presentation(trace_id, DropReason::NoBuffer, self.start.elapsed())?;
                return Ok(false);
            }
            Err(error) => {
                self.st.drop_presentation(
                    trace_id,
                    DropReason::RenderFailure,
                    self.start.elapsed(),
                )?;
                return Err(format!("session frame failed: {error}"));
            }
        };
        if let Some(slot) = self.st.drawn_at.get_mut(buffer) {
            *slot = Some(now);
        }
        self.st.frame_submitted(
            "composed output submission",
            Frame::Buffer(buffer),
            trace_id,
            plan,
            self.start.elapsed(),
        )?;
        // "Present" and buffer releases go out from completion callbacks.
        // The dedicated poller waits for them without blocking input.
        if let Some(poller) = &self.gpu_poller {
            poller.submitted();
        }
        Ok(true)
    }
}

/// Convert logical UI damage into clipped physical-pixel rectangles for DRM.
/// Full damage remains `None`, covering scale and viewport changes safely.
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn physical_damage(damage: &Damage, scale: f32, size: (u32, u32)) -> Option<Vec<DamageRect>> {
    let Damage::Rects(rects) = damage else {
        return None;
    };
    let max_x = size.0.min(i32::MAX as u32) as f32;
    let max_y = size.1.min(i32::MAX as u32) as f32;
    let mut output = Vec::with_capacity(rects.len());
    for rect in rects {
        let x1 = (rect.x * scale).floor().clamp(0.0, max_x) as i32;
        let y1 = (rect.y * scale).floor().clamp(0.0, max_y) as i32;
        let x2 = ((rect.x + rect.width) * scale).ceil().clamp(0.0, max_x) as i32;
        let y2 = ((rect.y + rect.height) * scale).ceil().clamp(0.0, max_y) as i32;
        if x2 > x1 && y2 > y1 {
            output.push(DamageRect {
                x: x1,
                y: y1,
                width: (x2 - x1) as u32,
                height: (y2 - y1) as u32,
            });
        }
    }
    Some(output)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_seats_pointer_defaults_are_the_floors() {
        assert_eq!(
            input_settings(&SeatOptions::default()),
            livspeil_floor::session::InputSettings::default()
        );
        let mut seat = SeatOptions::default();
        seat.mouse.acceleration = Acceleration::Flat;
        seat.touchpad.natural_scroll = true;
        let sent = input_settings(&seat);
        assert_eq!(
            sent.mouse.acceleration,
            livspeil_floor::session::Acceleration::Flat
        );
        assert!(sent.touchpad.natural_scroll && !sent.mouse.natural_scroll);
    }

    #[test]
    fn physical_damage_rounds_out_and_clips_to_the_screen() {
        let damage = Damage::Rects(vec![livspeil_ui_layout::Rect::new(-1.0, 1.25, 3.1, 2.1)]);
        assert_eq!(
            physical_damage(&damage, 2.0, (4, 5)),
            Some(vec![DamageRect {
                x: 0,
                y: 2,
                width: 4,
                height: 3,
            }])
        );
        assert_eq!(physical_damage(&Damage::Full, 2.0, (4, 5)), None);
    }
}
