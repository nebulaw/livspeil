// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The Linux session host: Live on the seat, with no window (spec slice
//! T2).
//!
//! The Floor owns the seat, the screen and input; this host owns the UI's
//! clock and renderer, and crosses that boundary only through
//! [`FromSession`] and [`ToSession`].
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
//! is decided by the headless [`OutputController`]). The loop wakes when it should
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
//!
//! Where each part lives (one owner per file): `host` is the loop and what a
//! turn does (`presenter`, `messages`, `draw`, `scanout`, `damage`); `state`
//! is what it keeps between frames, how the Floor's messages change it, and
//! the one sequence (`submit`) that puts a frame on the output;
//! `presentation_ledger` is the books of frames awaiting their vblank;
//! `retained_frame` the last frame the UI drew; `gpu_poller` the thread that
//! waits for GPU completions; `stats` the input and vblank diagnostics;
//! `settings`, `overlay` and `timing` the settings watch, the damage tint and
//! the Debug mode's Timing tab; `end` the causes a session ends on.
//!
//! [`FromSession`]: livspeil_floor::session::FromSession
//! [`ToSession`]: livspeil_floor::session::ToSession
//! [`FromSession::Shown`]: livspeil_floor::session::FromSession::Shown
//! [`FrameScheduler`]: livspeil_ui_core::FrameScheduler
//! [`OutputController`]: livspeil_ui_compositor::OutputController
//! [`DamageTracker`]: livspeil_ui_core::DamageTracker
//! [`DamageHistory`]: livspeil_ui_core::DamageHistory

mod end;
mod gpu_poller;
mod host;
mod overlay;
mod presentations;
mod retained_frame;
mod settings;
mod state;
mod stats;
mod timing;

pub use end::{GpuFailure, SessionEnd};
pub use gpu_poller::CompletionHold;
pub use settings::Settings;

use host::{Host, Pumped};
use retained_frame::RetainedFrame;
use state::State;

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::Instant;

use livspeil_floor::session::{FromSession, SessionOutput, ToSession};
use livspeil_ui_core::App;
use livspeil_ui_host_winit::SceneRenderer;

use livspeil_ui_layout::Size;

use crate::nested::serve;
use crate::nested::server::ServerOptions;
use crate::seat::{Acceleration, Pointer, SeatOptions};

static NEXT_SESSION_ID: AtomicU64 = AtomicU64::new(1);

fn next_session_id() -> u64 {
    (u64::from(std::process::id()) << 32)
        | (NEXT_SESSION_ID.fetch_add(1, Ordering::Relaxed) & u64::from(u32::MAX))
}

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
/// Why the session ended by itself ([`SessionEnd`]): it could not be set up,
/// or its GPU, its screen or the Floor stopped.
pub fn run<R: SceneRenderer>(
    mut app: App,
    renderer: R,
    size: (f32, f32),
    mounted: crate::Mounted,
    spawn: &[String],
    settings: Settings,
    output: Output,
) -> Result<(), SessionEnd> {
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
    let (started, memory_faults, completion_hold) = match output {
        Output::Seat => (
            SessionOutput::start(Default::default(), wake),
            Vec::new(),
            None,
        ),
        Output::Headless {
            screen,
            memory,
            completions,
        } => {
            let hold = completions.map(|hold| (Instant::now(), hold));
            (SessionOutput::start_headless(*screen, wake), memory, hold)
        }
    };
    let (output, messages) = started?;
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
    // Before the first app: they look for it as they start. Only on the seat,
    // where the session bus is this desktop's.
    if publish_environment {
        let menus_wake = wake_tx.clone();
        mounted.show_app_menus(&mut app, move || {
            let _ = menus_wake.send(());
        });
    }
    let nested = serve(&mut app, mounted, server, spawn, move || {
        let _ = app_wake.send(());
    })
    .map_err(SessionEnd::Start)?;
    let socket = nested
        .socket_name()
        .ok_or_else(|| SessionEnd::Start("the session Wayland server has no socket".into()))?
        .to_owned();
    // Do not publish a display identity merely because the protocol socket
    // exists. A session can still fail to acquire DRM, choose a connector,
    // or enter its first modeset after `serve` succeeds. The activation
    // environment becomes ours only after the first usable physical screen
    // has crossed the Floor boundary; failed startup must not advertise a
    // dead Wayland display to D-Bus-activated applications.
    let mut pictures = nested.pictures();
    if !memory_faults.is_empty() {
        pictures.fail_memory(memory_faults);
    }
    let sender = output.sender();
    // How the mice and touchpads behave (`seat.toml`).
    sender.send(ToSession::Input(input_settings(&seat)));
    let start = Instant::now();
    app.set_viewport(Size::new(size.0, size.1));
    let mut st = State::new(
        nested.sender(),
        nested.mouse(),
        Size::new(size.0, size.1),
        seat,
        session_id,
    );
    modes.add("Timing", std::rc::Rc::new(st.diagnostics.timing.clone()));
    st.switches = modes.switches();
    st.diagnostics.timeline = modes.timeline();
    st.diagnostics.timeline.claim();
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
        completion_hold,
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
        // A wake or the timeout: what happened is in the channels below. The
        // host keeps a sender, so this one never closes.
        let _ = wake_rx.recv_timeout(host.wait());
        if let Some(failure) = host.gpu_failure() {
            return Err(failure.into());
        }
        // Everything waiting: the session's messages, then the apps'.
        while let Some(message) = next_message(&messages)? {
            host.session_message(message)?;
        }
        host.poll_settings(false);
        if host.pump()? == Pumped::Quit {
            // Back to the console: the seat and the apps go as this
            // returns.
            return Ok(());
        }
        host.reconcile_presenter();
        if let Err(failure) = host.draw() {
            return Err(failure.first_cause(host.gpu_failure()).into());
        }
    }
}

/// The session's next message, if one waits. A screen's thread says why it
/// stops, so a channel closed with nothing left in it means that it died.
fn next_message(messages: &Receiver<FromSession>) -> Result<Option<FromSession>, SessionEnd> {
    match messages.try_recv() {
        Ok(message) => Ok(Some(message)),
        Err(TryRecvError::Empty) => Ok(None),
        Err(TryRecvError::Disconnected) => Err(SessionEnd::OutputGone),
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
    Headless {
        /// The screen: its mode, its run, its input and its driver's faults.
        screen: Box<livspeil_floor::session::HeadlessOptions>,
        /// Windows whose content gets no video memory, and when (D109).
        memory: Vec<crate::nested::MemoryFault>,
        /// When the GPU's completions are held back, as a GPU still busy
        /// with the work submitted then, if ever.
        completions: Option<CompletionHold>,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_screen_thread_that_died_ends_the_session_after_its_last_message() {
        let (sender, messages) = mpsc::channel();
        assert!(matches!(next_message(&messages), Ok(None)));
        sender.send(FromSession::Paused).unwrap();
        drop(sender);
        assert!(matches!(
            next_message(&messages),
            Ok(Some(FromSession::Paused))
        ));
        assert!(matches!(
            next_message(&messages),
            Err(SessionEnd::OutputGone)
        ));
    }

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
}
