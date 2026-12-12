// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! F2's presentation probes (`specs/floor.md`, part 6; `docs/test-plan.md`
//! rows T70 to T73): the real session host, the real Floor and a real app, on
//! a headless screen. Run them with
//!
//! ```text
//! cargo test -p livspeil-live --test presentation -- --ignored --nocapture --test-threads=1
//! ```
//!
//! Each test runs Live's session host (`session_host::run`) on a screen
//! with no monitor ([`Output::Headless`]): GBM buffers on this machine's
//! render node, flips completed by a timer at 60 Hz, a cursor plane, and
//! no input at all. The host starts mpv as its only client, fullscreen,
//! playing a generated 60 fps video for 300 frames, through one path:
//! X11 with GLX (as Minecraft draws), X11 with Vulkan, or Wayland with
//! Vulkan. mpv runs with no configuration, its home and caches in a
//! temporary directory, and only the Floor's displays.
//!
//! What every frame needs (F2.1): each of the 300 frames reaches the
//! screen by itself, so mpv plays them in about five seconds and drops
//! almost none. A script in mpv writes how long it played and what it
//! dropped; the headless screen records each vblank (what it flipped, and
//! whether that was mpv's buffer shown as it is). The test prints both.
//!
//! Skipped (said) without a GPU whose render node GBM opens, without
//! XWayland for the X11 cases, or without mpv.

#![cfg(target_os = "linux")]

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use livspeil_desk::Rect;
use livspeil_floor::session::{Frame, HeadlessOptions, HeadlessRecord};
use livspeil_live::seat::SeatOptions;
use livspeil_live::session_host::{Output, run};
use livspeil_live::{HostMode, Live, mount_for_mode};
use livspeil_ui_core::App;
use livspeil_ui_host_winit::PaintRenderer;
use livspeil_ui_paint::{FontSystem, PaintBridge};
use livspeil_ui_widgets::Env;

/// The headless screen's size.
const SIZE: (u32, u32) = (1280, 720);
/// Frames mpv plays: five seconds at 60 fps.
const FRAMES: u32 = 300;
/// How long the screen runs: XWayland's and mpv's start, then the video.
const RUN_FOR: Duration = Duration::from_secs(14);

/// One session at a time: each owns a Floor, an XWayland and the GPU.
static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());

/// What mpv's script wrote when the video ended.
#[derive(Debug, Default)]
struct Played {
    seconds: f64,
    dropped: u64,
    delayed: u64,
}

/// What a session showed.
struct Session {
    played: Option<Played>,
    vblanks: usize,
    /// Vblanks that flipped mpv's buffer as it is (direct scanout).
    direct: usize,
    /// Vblanks that flipped a frame Live composed.
    composed: usize,
    /// Of those, the ones between mpv's first and last buffer shown as
    /// it is (while the video plays).
    composed_while_direct: usize,
    /// Distinct mpv buffers shown directly.
    client_buffers: usize,
}

/// mpv's script: when the file ends, write the seconds from the start of
/// playback to the end, and the frames dropped and delayed.
const SCRIPT: &str = r#"
local started = nil
mp.register_event("playback-restart", function()
    if started == nil then started = mp.get_time() end
end)
mp.register_event("end-file", function()
    local out = io.open(os.getenv("LIVSPEIL_PROBE_OUT"), "w")
    if out == nil then return end
    local seconds = started and (mp.get_time() - started) or -1
    out:write(string.format("seconds=%f\ndropped=%d\ndelayed=%d\n",
        seconds,
        (mp.get_property_number("frame-drop-count") or 0)
            + (mp.get_property_number("vo-drop-frame-count") or 0),
        mp.get_property_number("vo-delayed-frame-count") or 0))
    out:close()
end)
"#;

fn installed(program: &str) -> bool {
    std::env::var_os("PATH")
        .is_some_and(|paths| std::env::split_paths(&paths).any(|dir| dir.join(program).is_file()))
}

/// mpv through `context` (`x11`, `x11vk`, `waylandvk`), fullscreen,
/// writing its result to `out`, with its home in `home`.
fn mpv(context: &str, api: &str, home: &Path, script: &Path, out: &Path) -> String {
    format!(
        "env HOME={home} XDG_CONFIG_HOME={home} XDG_CACHE_HOME={home} \
         LIVSPEIL_PROBE_OUT={out} mpv --no-config --fs --no-audio --no-osc \
         --no-input-default-bindings --input-vo-keyboard=no --idle=no \
         --vo=gpu --gpu-api={api} --gpu-context={context} --frames={FRAMES} \
         --script={script} --log-file={log} \
         'av://lavfi:testsrc2=size={w}x{h}:rate=60'",
        home = home.display(),
        out = out.display(),
        script = script.display(),
        log = out.with_extension("log").display(),
        w = SIZE.0,
        h = SIZE.1,
    )
}

fn read_played(out: &Path) -> Option<Played> {
    let text = std::fs::read_to_string(out).ok()?;
    let mut played = Played::default();
    for line in text.lines() {
        let (key, value) = line.split_once('=')?;
        match key {
            "seconds" => played.seconds = value.parse().ok()?,
            "dropped" => played.dropped = value.parse().ok()?,
            "delayed" => played.delayed = value.parse().ok()?,
            _ => {}
        }
    }
    Some(played)
}

/// Run the session host on a headless screen with mpv through `context`.
fn session(context: &str, api: &str) -> Option<Session> {
    if !installed("mpv") {
        eprintln!("SKIPPING: mpv is not installed");
        return None;
    }
    if context.starts_with("x11") && !installed("Xwayland") {
        eprintln!("SKIPPING: XWayland is not installed");
        return None;
    }
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    // The Floor's and Live's logs, with RUST_LOG (off by default).
    let _ = tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .with_writer(std::io::stderr)
        .try_init();
    let dir = tempfile::tempdir().expect("temporary directory");
    let home: PathBuf = dir.path().join("home");
    std::fs::create_dir_all(&home).expect("home");
    let script = dir.path().join("probe.lua");
    std::fs::write(&script, SCRIPT).expect("script");
    let out = dir.path().join("played");
    let command = mpv(context, api, &home, &script, &out);

    let mut app = App::new();
    let renderer = PaintRenderer::for_theme(PaintBridge::new(FontSystem::new()), app.theme());
    renderer.install_measurer(&mut app);
    let env = Env::new(&mut app, livspeil_ui_text::FontSystem::new());
    #[allow(clippy::cast_precision_loss)]
    let size = (SIZE.0 as f32, SIZE.1 as f32);
    let live = Live::new(Rect::new(0.0, 0.0, size.0, size.1));
    let mounted = mount_for_mode(&mut app, &env, live, 0.0, HostMode::Session);
    let record = HeadlessRecord::default();
    let options = HeadlessOptions {
        size: SIZE,
        refresh_mhz: 60_000,
        cursor: true,
        run_for: RUN_FOR,
        render_node: None,
        record: record.clone(),
    };
    let ended = run(
        app,
        renderer,
        size,
        mounted,
        &[command],
        SeatOptions::default(),
        Output::Headless(options),
    );
    match &ended {
        Err(e) if e.contains("ran its time") => {}
        Err(e) if e.contains("render node") || e.contains("Vulkan") || e.contains("GPU") => {
            eprintln!("SKIPPING: {e}");
            return None;
        }
        other => panic!("the session ended otherwise: {other:?}"),
    }
    let vblanks = record.vblanks();
    let is_direct =
        |v: &&livspeil_floor::session::Vblank| matches!(v.flipped, Some(Frame::Client(_)));
    let first = vblanks.iter().position(|v| is_direct(&v));
    let last = vblanks.iter().rposition(|v| is_direct(&v));
    let playing = match (first, last) {
        (Some(first), Some(last)) => &vblanks[first..=last],
        _ => &[][..],
    };
    let composed_of = |vblanks: &[livspeil_floor::session::Vblank]| {
        vblanks
            .iter()
            .filter(|v| matches!(v.flipped, Some(Frame::Buffer(_))))
            .count()
    };
    let buffers: std::collections::HashSet<u64> = vblanks
        .iter()
        .filter_map(|v| match v.flipped {
            Some(Frame::Client(id)) => Some(id),
            _ => None,
        })
        .collect();
    let direct = vblanks.iter().filter(is_direct).count();
    let composed = composed_of(&vblanks);
    let composed_while_direct = composed_of(playing);
    let session = Session {
        played: read_played(&out),
        vblanks: vblanks.len(),
        direct,
        composed,
        composed_while_direct,
        client_buffers: buffers.len(),
    };
    if let Ok(log) = std::fs::read_to_string(out.with_extension("log")) {
        for line in log
            .lines()
            .filter(|l| l.contains("[e]") || l.contains("[w]") || l.contains("Exiting"))
            .take(12)
        {
            eprintln!("mpv: {line}");
        }
    }
    eprintln!(
        "{context}: vblanks {}, flips of mpv's buffers {} ({} buffers), flips of Live's frames {} ({} while mpv's were shown), mpv: {:?}",
        session.vblanks,
        session.direct,
        session.client_buffers,
        session.composed,
        session.composed_while_direct,
        session.played
    );
    Some(session)
}

/// F2.1: every frame reaches the screen by itself, at the refresh after it.
fn assert_every_frame_shown(session: &Session) {
    let played = session
        .played
        .as_ref()
        .expect("mpv played the video to its end and wrote what it dropped");
    assert!(
        played.seconds > 0.0 && played.seconds < 6.0,
        "300 frames at 60 fps took {:.2} s (want about 5)",
        played.seconds
    );
    assert!(
        played.dropped <= u64::from(FRAMES) / 50,
        "mpv dropped {} of {FRAMES} frames",
        played.dropped
    );
}

/// T70 (A40): an X11 app drawing with GLX in fullscreen, as Minecraft
/// does, shows every frame with no input.
#[test]
#[ignore = "a probe: needs a GPU, XWayland and mpv"]
fn t70_x11_glx_fullscreen_shows_every_frame_with_no_input() {
    if let Some(session) = session("x11", "opengl") {
        assert_every_frame_shown(&session);
    }
}

/// T71 (A40): the same through Vulkan on X11.
#[test]
#[ignore = "a probe: needs a GPU, XWayland and mpv"]
fn t71_x11_vulkan_fullscreen_shows_every_frame_with_no_input() {
    if let Some(session) = session("x11vk", "vulkan") {
        assert_every_frame_shown(&session);
    }
}

/// T72: the same through Vulkan on Wayland (fails on A44: mpv never
/// draws on Livspeil's Wayland).
#[test]
#[ignore = "a probe: needs a GPU and mpv"]
fn t72_wayland_vulkan_fullscreen_shows_every_frame_with_no_input() {
    if let Some(session) = session("waylandvk", "vulkan") {
        assert_every_frame_shown(&session);
    }
}

/// T73 (A38, F2.4): once a covering app's buffer is shown as it is,
/// its frames stay on the screen that way: Live composes none of its own
/// while the video plays (it has nothing else to show).
#[test]
#[ignore = "a probe: needs a GPU, XWayland and mpv"]
fn t73_a_covering_app_stays_on_direct_scanout() {
    if let Some(session) = session("x11vk", "vulkan") {
        assert!(session.direct > 0, "no buffer of mpv's was shown as it is");
        assert!(
            session.composed_while_direct * 50 <= session.direct,
            "Live composed {} frames against {} shown directly",
            session.composed_while_direct,
            session.direct
        );
    }
}
