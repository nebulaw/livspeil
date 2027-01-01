// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! F2's presentation probes (`specs/floor.md`, part 6; `docs/test-plan.md`
//! rows T70 to T90 and T95 to T97): the real session host, the real Floor and a real app, on
//! a headless screen. Run them with
//!
//! ```text
//! LIVSPEIL_REQUIRE_GPU=1 cargo test -p livspeil-live --test presentation -- --ignored --nocapture --test-threads=1 --skip faults:: --skip slideshow::
//! LIVSPEIL_REQUIRE_GPU=1 cargo test -p livspeil-live --test presentation -- --ignored --nocapture --test-threads=1 faults:: slideshow::
//! ```
//!
//! (two runs: `docs/test-plan.md` says why).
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
//! XWayland for the X11 cases, or without mpv; `LIVSPEIL_REQUIRE_GPU=1`
//! makes a skip a failure.

#![cfg(target_os = "linux")]

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use livspeil_desk::Rect;
use livspeil_floor::session::{
    Fault, Fingers, FlipTap, Frame, HeadlessOptions, HeadlessRecord, PointerInput, Vblank,
};
use livspeil_live::config::ConfigFiles;
use livspeil_live::session_host::{Output, SessionEnd, Settings, run};
use livspeil_live::{HostMode, Live, mount_for_mode};
use livspeil_ui_core::App;
use livspeil_ui_host_winit::PaintRenderer;
use livspeil_ui_paint::{FontSystem, PaintBridge};
use livspeil_ui_widgets::Env;

#[path = "presentation/faults.rs"]
mod faults;
#[path = "presentation/keys.rs"]
mod keys;
#[path = "presentation/pixels.rs"]
mod pixels;
#[path = "presentation/slideshow.rs"]
mod slideshow;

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

/// Run Live's session host on a headless 60 Hz screen with `command` as
/// its only app and `input` sent at its times, until the screen's time
/// runs out: every vblank, or `None` (said) without a GPU.
fn host(command: &str, input: Vec<(Duration, PointerInput)>) -> Option<Vec<Vblank>> {
    host_seat(command, input, "scanout = \"on\"\n")
}

/// [`host`] with `seat` as its `seat.toml`. The probes test the path of a
/// buffer shown as it is, so [`host`] turns it on for every app; the
/// default (`auto`, D105) is for games and videos only.
fn host_seat(
    command: &str,
    input: Vec<(Duration, PointerInput)>,
    seat: &str,
) -> Option<Vec<Vblank>> {
    let dir = tempfile::tempdir().expect("temporary directory");
    host_with(command, input, seat_file(dir.path(), seat))
}

/// Settings from a `seat.toml` holding `seat`, written in `dir`.
fn seat_file(dir: &Path, seat: &str) -> Settings {
    let file = dir.join("seat.toml");
    std::fs::write(&file, seat).expect("seat.toml");
    Settings {
        files: ConfigFiles {
            seat: Some(file),
            ..ConfigFiles::default()
        },
        scale: None,
        releases: None,
    }
}

/// The headless screen a probe runs on.
#[derive(Clone, Debug)]
struct Display {
    size: (u32, u32),
    refresh_mhz: u32,
    /// Keys pressed and released, by evdev code.
    keys: Vec<(Duration, u32, bool)>,
    /// Called with each frame the screen shows, to read its pixels.
    on_flip: Option<FlipTap>,
    /// What the driver and the seat do wrong, and when.
    faults: Vec<(Duration, Fault)>,
    /// Windows whose content gets no video memory, and when.
    memory: Vec<livspeil_live::nested::MemoryFault>,
    /// When the GPU's completions are held back (a GPU still busy).
    completions: Option<livspeil_live::session_host::CompletionHold>,
}

impl Default for Display {
    fn default() -> Self {
        Display {
            size: SIZE,
            refresh_mhz: 60_000,
            keys: Vec::new(),
            on_flip: None,
            faults: Vec::new(),
            memory: Vec::new(),
            completions: None,
        }
    }
}

/// The keys at `codes` pressed together at `at` and released soon after.
fn chord(at: Duration, codes: &[u32]) -> Vec<(Duration, u32, bool)> {
    let step = Duration::from_millis(5);
    let count = u32::try_from(codes.len()).unwrap_or(1);
    let down = (0..)
        .zip(codes)
        .map(|(n, code)| (at + step * n, *code, true));
    let up = (0..).zip(codes.iter().rev());
    let up = up.map(|(n, code)| (at + step * (count + 4 + n), *code, false));
    down.chain(up).collect()
}

/// A probe that cannot run says so and passes, unless the machine is known to
/// have what it needs (`LIVSPEIL_REQUIRE_GPU=1`): then it fails, so a run
/// that tested nothing is not taken for a good one.
fn skip(why: &str) {
    assert!(
        !std::env::var("LIVSPEIL_REQUIRE_GPU").is_ok_and(|v| v == "1"),
        "skipped, with LIVSPEIL_REQUIRE_GPU=1: {why}"
    );
    eprintln!("SKIPPING: {why}");
}

/// [`host`] with `settings`: by default no settings file is watched, so a
/// probe never reads the owner's.
fn host_with(
    command: &str,
    input: Vec<(Duration, PointerInput)>,
    settings: Settings,
) -> Option<Vec<Vblank>> {
    host_on(Display::default(), command, input, settings)
}

/// [`host_with`] on a screen of another size or rate, or one whose
/// frames are read.
fn host_on(
    display: Display,
    command: &str,
    input: Vec<(Duration, PointerInput)>,
    settings: Settings,
) -> Option<Vec<Vblank>> {
    let (ended, vblanks) = session_on(display, command, input, settings)?;
    match ended {
        Err(SessionEnd::Screen(why)) if why.contains("ran its time") => Some(vblanks),
        other => panic!("the session ended otherwise: {other:?}"),
    }
}

/// Run a session: how it ended, and what its screen showed.
fn session_on(
    display: Display,
    command: &str,
    input: Vec<(Duration, PointerInput)>,
    settings: Settings,
) -> Option<(Result<(), SessionEnd>, Vec<Vblank>)> {
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    if !installed("dbus-run-session") {
        skip("dbus-run-session is not installed");
        return None;
    }
    // The Floor's and Live's logs, with RUST_LOG (off by default).
    let _ = tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .with_writer(std::io::stderr)
        .try_init();
    let mut app = App::new();
    let renderer = PaintRenderer::for_theme(PaintBridge::new(FontSystem::new()), app.theme());
    renderer.install_measurer(&mut app);
    let env = Env::new(&mut app, livspeil_ui_text::FontSystem::new());
    #[allow(clippy::cast_precision_loss)]
    let size = (display.size.0 as f32, display.size.1 as f32);
    let live = Live::new(Rect::new(0.0, 0.0, size.0, size.1));
    let mounted = mount_for_mode(&mut app, &env, live, 0.0, HostMode::Session);
    let record = HeadlessRecord::default();
    let options = HeadlessOptions {
        size: display.size,
        refresh_mhz: display.refresh_mhz,
        cursor: true,
        run_for: RUN_FOR,
        render_node: None,
        record: record.clone(),
        input,
        keys: display.keys,
        faults: display.faults,
        on_flip: display.on_flip,
    };
    // The app gets a D-Bus session bus of its own: on the owner's it could
    // hand its arguments to the owner's running copy of itself (Spotify
    // does) or reach the owner's keyring.
    let command = format!(
        "exec dbus-run-session -- sh -c '{}'",
        command.replace('\'', "'\\''")
    );
    let ended = run(
        app,
        renderer,
        size,
        mounted,
        &[command],
        settings,
        Output::Headless {
            screen: Box::new(options),
            memory: display.memory,
            completions: display.completions,
        },
    );
    // Only a machine with no usable GPU is skipped: a session that did not
    // start, or ended on its GPU or its screen, is a failure to see.
    if let Err(SessionEnd::NoGpu(why)) = &ended {
        skip(why);
        return None;
    }
    Some((ended, record.vblanks()))
}

/// Run the session host on a headless screen with mpv through `context`.
fn session(context: &str, api: &str) -> Option<Session> {
    if !installed("mpv") {
        skip("mpv is not installed");
        return None;
    }
    if context.starts_with("x11") && !installed("Xwayland") {
        skip("XWayland is not installed");
        return None;
    }
    let dir = tempfile::tempdir().expect("temporary directory");
    let home: PathBuf = dir.path().join("home");
    std::fs::create_dir_all(&home).expect("home");
    let script = dir.path().join("probe.lua");
    std::fs::write(&script, SCRIPT).expect("script");
    let out = dir.path().join("played");
    let command = mpv(context, api, &home, &script, &out);

    let vblanks = host(&command, Vec::new())?;
    let is_direct = |v: &&Vblank| matches!(v.flipped, Some(Frame::Client(_)));
    let first = vblanks.iter().position(|v| is_direct(&v));
    let last = vblanks.iter().rposition(|v| is_direct(&v));
    let playing = match (first, last) {
        (Some(first), Some(last)) => &vblanks[first..=last],
        _ => &[][..],
    };
    let composed_of = |vblanks: &[Vblank]| {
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

/// T72: the same through Vulkan on Wayland (A44: mpv ended with a
/// protocol error when told it was on the output before it had drawn).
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

/// Images for feh: `count` PPM files of the screen's size, each split in
/// two colours of its own, so a torn or mixed frame would show.
fn images(dir: &Path, count: u8) -> Vec<PathBuf> {
    let (w, h) = SIZE;
    (0..count)
        .map(|i| {
            let top = [i.wrapping_mul(40), 255 - i.wrapping_mul(20), 80];
            let bottom = [255 - i.wrapping_mul(30), 60, i.wrapping_mul(25)];
            let mut ppm = format!("P6\n{w} {h}\n255\n").into_bytes();
            for y in 0..h {
                let colour = if y < h / 2 { top } else { bottom };
                for _ in 0..w {
                    ppm.extend_from_slice(&colour);
                }
            }
            let path = dir.join(format!("{i:02}.ppm"));
            std::fs::write(&path, ppm).expect("image");
            path
        })
        .collect()
}

/// What the screen flipped, vblank by vblank, run-length coded: `D3x2`
/// is two vblanks flipping mpv's or feh's buffer 3, `Cx4` four of
/// Live's composed frames, `.x9` nine vblanks flipping nothing.
fn flips(vblanks: &[Vblank]) -> String {
    let mut out: Vec<(String, usize)> = Vec::new();
    for v in vblanks {
        let mark = match v.flipped {
            Some(Frame::Client(id)) => format!("D{id}"),
            Some(Frame::Buffer(_)) => "C".to_owned(),
            None => ".".to_owned(),
        };
        match out.last_mut() {
            Some((last, n)) if *last == mark => *n += 1,
            _ => out.push((mark, 1)),
        }
    }
    out.iter()
        .map(|(m, n)| format!("{m}x{n}"))
        .collect::<Vec<_>>()
        .join(" ")
}

/// T74 (A38): feh in fullscreen cycling through 12 images, as the
/// owner's slideshow does: each image reaches the screen as the app's
/// own buffer, with no frame of Live's between two images.
#[test]
#[ignore = "a probe: needs a GPU, XWayland and feh"]
fn t74_feh_fullscreen_slideshow_switches_cleanly() {
    if !installed("feh") || !installed("Xwayland") {
        skip("feh or XWayland is not installed");
        return;
    }
    let dir = tempfile::tempdir().expect("temporary directory");
    let home = dir.path().join("home");
    std::fs::create_dir_all(&home).expect("home");
    let list: Vec<String> = images(dir.path(), 12)
        .iter()
        .map(|p| p.display().to_string())
        .collect();
    let command = format!(
        "env HOME={home} XDG_CONFIG_HOME={home} feh --fullscreen --hide-pointer \
         --no-menus --slideshow-delay 0.4 --on-last-slide quit {images}",
        home = home.display(),
        images = list.join(" "),
    );
    let Some(vblanks) = host(&command, Vec::new()) else {
        return;
    };
    let first = vblanks
        .iter()
        .position(|v| matches!(v.flipped, Some(Frame::Client(_))));
    let last = vblanks
        .iter()
        .rposition(|v| matches!(v.flipped, Some(Frame::Client(_))));
    let shown = match (first, last) {
        (Some(first), Some(last)) => &vblanks[first..=last],
        _ => &[][..],
    };
    let trimmed: Vec<Vblank> = shown
        .iter()
        .copied()
        .filter(|v| v.flipped.is_some())
        .collect();
    eprintln!(
        "feh: {} vblanks; flips while feh was shown: {}",
        vblanks.len(),
        flips(&trimmed)
    );
    eprintln!(
        "feh: all flips: {}",
        flips(
            &vblanks
                .iter()
                .copied()
                .filter(|v| v.flipped.is_some())
                .collect::<Vec<_>>()
        )
    );
    assert!(!shown.is_empty(), "no buffer of feh's was shown as it is");
    let composed = shown
        .iter()
        .filter(|v| matches!(v.flipped, Some(Frame::Buffer(_))))
        .count();
    assert_eq!(
        composed, 0,
        "Live composed {composed} frames between feh's images"
    );
}

/// T81 (A48, D105): by default an app that is the whole screen and says
/// it is neither a game nor a video is composed: feh's fullscreen
/// slideshow on XWayland never has a buffer shown as it is.
#[test]
#[ignore = "a probe: needs a GPU, XWayland and feh"]
fn t81_by_default_a_fullscreen_app_that_is_no_game_is_composed() {
    if !installed("feh") || !installed("Xwayland") {
        skip("feh or XWayland is not installed");
        return;
    }
    let dir = tempfile::tempdir().expect("temporary directory");
    let home = dir.path().join("home");
    std::fs::create_dir_all(&home).expect("home");
    let list: Vec<String> = images(dir.path(), 6)
        .iter()
        .map(|p| p.display().to_string())
        .collect();
    let command = format!(
        "env HOME={home} XDG_CONFIG_HOME={home} feh --fullscreen --hide-pointer \
         --no-menus --slideshow-delay 0.4 --on-last-slide quit {images}",
        home = home.display(),
        images = list.join(" "),
    );
    // An empty `seat.toml`: the defaults.
    let Some(vblanks) = host_seat(&command, Vec::new(), "") else {
        return;
    };
    let direct = vblanks
        .iter()
        .filter(|v| matches!(v.flipped, Some(Frame::Client(_))))
        .count();
    let composed = vblanks
        .iter()
        .filter(|v| matches!(v.flipped, Some(Frame::Buffer(_))))
        .count();
    eprintln!("feh by default: {direct} direct flips, {composed} composed");
    assert_eq!(direct, 0, "feh's buffers were shown as they are");
    assert!(composed > 10, "feh's slideshow was not composed");
}

/// T75's X11 client, run by T75 as the session's app (it does nothing
/// when run by itself): a fullscreen window on the Floor's XWayland that
/// appends `4` or `5` to `LIVSPEIL_PROBE_OUT` for each core wheel press.
/// With `LIVSPEIL_PROBE_XI2` it reads the wheel as Chromium does instead:
/// see [`ScrollReader`].
#[test]
#[ignore = "T75's X11 client: run by T75"]
fn t75_x11_wheel_client() {
    use std::io::Write as _;
    use x11rb::connection::Connection as _;
    use x11rb::protocol::Event;
    use x11rb::protocol::xproto::{
        AtomEnum, ConnectionExt as _, CreateWindowAux, EventMask, PropMode, WindowClass,
    };
    use x11rb::wrapper::ConnectionExt as _;

    let Some(out) = std::env::var_os("LIVSPEIL_PROBE_OUT") else {
        return;
    };
    let windowed = std::env::var_os("LIVSPEIL_PROBE_WINDOWED").is_some();
    let (w, h) = if windowed { (800, 600) } else { SIZE };
    let (conn, screen) = x11rb::connect(None).expect("the Floor's XWayland");
    let root = &conn.setup().roots[screen];
    let window = conn.generate_id().expect("an id");
    conn.create_window(
        x11rb::COPY_DEPTH_FROM_PARENT,
        window,
        root.root,
        0,
        0,
        u16::try_from(w).unwrap_or(u16::MAX),
        u16::try_from(h).unwrap_or(u16::MAX),
        0,
        WindowClass::INPUT_OUTPUT,
        0,
        &CreateWindowAux::new()
            .background_pixel(root.white_pixel)
            .event_mask(EventMask::BUTTON_PRESS | EventMask::EXPOSURE),
    )
    .expect("a window");
    let atom = |name: &str| {
        conn.intern_atom(false, name.as_bytes())
            .expect("intern")
            .reply()
            .expect("an atom")
            .atom
    };
    let (state, fullscreen) = (atom("_NET_WM_STATE"), atom("_NET_WM_STATE_FULLSCREEN"));
    if !windowed {
        conn.change_property32(
            PropMode::REPLACE,
            window,
            state,
            AtomEnum::ATOM,
            &[fullscreen],
        )
        .expect("fullscreen");
    }
    let xi2 = std::env::var_os("LIVSPEIL_PROBE_XI2").is_some();
    if xi2 {
        use x11rb::protocol::xinput::{self, ConnectionExt as _};
        conn.xinput_xi_query_version(2, 2)
            .expect("XInput")
            .reply()
            .expect("XInput 2.2");
        conn.xinput_xi_select_events(
            window,
            &[xinput::EventMask {
                deviceid: xinput::Device::ALL_MASTER.into(),
                mask: vec![
                    xinput::XIEventMask::MOTION
                        | xinput::XIEventMask::BUTTON_PRESS
                        | xinput::XIEventMask::ENTER
                        | xinput::XIEventMask::DEVICE_CHANGED,
                ],
            }],
        )
        .expect("XI2 events");
    }
    conn.map_window(window).expect("map");
    conn.flush().expect("flush");
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(out)
        .expect("the probe's file");
    let mut scroll = ScrollReader::default();
    loop {
        match conn.wait_for_event() {
            Ok(Event::ButtonPress(press)) => {
                let _ = writeln!(file, "{}", press.detail);
            }
            Ok(Event::XinputButtonPress(press)) => {
                let emulated = u32::from(press.flags)
                    & u32::from(x11rb::protocol::xinput::PointerEventFlags::POINTER_EMULATED)
                    != 0;
                let _ = writeln!(file, "xi2-button {} emulated={emulated}", press.detail);
            }
            Ok(Event::XinputEnter(enter)) => {
                let _ = writeln!(file, "xi2-enter mode {}", u16::from(enter.mode));
                scroll.forget();
            }
            Ok(Event::XinputDeviceChanged(changed)) => {
                let _ = writeln!(file, "xi2-device {}", changed.sourceid);
                scroll.forget();
            }
            Ok(Event::XinputMotion(motion)) => {
                for (axis, moved) in scroll.read(&motion) {
                    let _ = writeln!(file, "xi2-scroll {axis}:{moved}");
                }
            }
            Ok(_) => {}
            Err(_) => return,
        }
    }
}

/// The wheel as Chromium (so Electron, CEF and Spotify) reads it: XInput 2
/// gives a scroll axis' position, not its steps, so the app keeps the last
/// position and scrolls by the difference. It forgets the position when the
/// pointer enters a window and when the pointer's X11 device changes; the
/// next event then only tells it where the axis is, and scrolls nothing.
#[derive(Default)]
struct ScrollReader {
    last: std::collections::HashMap<u32, f64>,
}

impl ScrollReader {
    fn forget(&mut self) {
        self.last.clear();
    }

    /// The scroll axes `motion` moved since the last event, and how far.
    fn read(&mut self, motion: &x11rb::protocol::xinput::MotionEvent) -> Vec<(u32, f64)> {
        let set = (0..32 * motion.valuator_mask.len() as u32)
            .filter(|bit| motion.valuator_mask[(bit / 32) as usize] & (1 << (bit % 32)) != 0);
        set.zip(&motion.axisvalues)
            // Valuators past x and y (0 and 1) are the scroll axes.
            .filter(|(axis, _)| *axis >= 2)
            .filter_map(|(axis, v)| {
                let now = f64::from(v.integral) + f64::from(v.frac) / 4_294_967_296.0;
                let last = self.last.insert(axis, now)?;
                Some((axis, now - last))
            })
            .collect()
    }
}

/// A wheel turned down `v120` 120ths of a click (120 for a whole click,
/// 15 for a high-resolution wheel's eighth) as the seat reads it.
fn wheel_down(at: Duration, v120: i32) -> (Duration, PointerInput) {
    (
        at,
        PointerInput::Axis {
            x: 0.0,
            y: 15.0 * f64::from(v120) / 120.0,
            steps: Some((0, v120)),
            fingers: Fingers::Absent,
            time: at,
        },
    )
}

/// T79 (A48): a Chromium-family app (VS Code, Electron, as Spotify is
/// CEF) in fullscreen with a fresh profile: how its frames reach the
/// screen. Prints the flips; asserts that once its buffer is shown as it
/// is, Live does not alternate its own frames with the app's. Another app:
/// `LIVSPEIL_PROBE_APP` (its output to `LIVSPEIL_PROBE_APP_LOG`), on X11
/// or `LIVSPEIL_PROBE_OZONE=wayland`.
#[test]
#[ignore = "a probe: needs a GPU, XWayland and VS Code"]
fn t79_electron_fullscreen_shows_its_frames_cleanly() {
    if !installed("code") {
        skip("VS Code is not installed");
        return;
    }
    let dir = tempfile::tempdir().expect("temporary directory");
    let home = dir.path().join("home");
    let user = home.join("user");
    std::fs::create_dir_all(user.join("User")).expect("profile");
    std::fs::write(
        user.join("User/settings.json"),
        r#"{"window.newWindowDimensions": "fullscreen", "telemetry.telemetryLevel": "off",
            "update.mode": "none", "workbench.startupEditor": "none",
            "extensions.autoCheckUpdates": false, "workbench.enableExperiments": false,
            "window.titleBarStyle": "native", "editor.cursorBlinking": "blink"}"#,
    )
    .expect("settings");
    let backend = std::env::var("LIVSPEIL_PROBE_OZONE").unwrap_or_else(|_| "x11".to_owned());
    let command = if let Ok(app) = std::env::var("LIVSPEIL_PROBE_APP") {
        // Another Chromium-family app, started fullscreen with the same
        // fresh home (A48: Spotify).
        format!(
            "env HOME={home} XDG_CONFIG_HOME={home}/.config XDG_CACHE_HOME={home}/.cache \
             {app} --start-fullscreen --ozone-platform={backend} \
             > {out} 2>&1; echo exit=$? >> {out}",
            out =
                std::env::var("LIVSPEIL_PROBE_APP_LOG").unwrap_or_else(|_| "/dev/null".to_owned()),
            home = home.display(),
        )
    } else {
        format!(
            "env HOME={home} XDG_CONFIG_HOME={home}/.config XDG_CACHE_HOME={home}/.cache \
         code --user-data-dir {user} --extensions-dir {home}/ext --disable-extensions \
         --disable-workspace-trust --skip-welcome --new-window --ozone-platform={backend} --wait",
            home = home.display(),
            user = user.display(),
        )
    };
    let Some(vblanks) = host(&command, Vec::new()) else {
        return;
    };
    let flipped: Vec<Vblank> = vblanks
        .iter()
        .copied()
        .filter(|v| v.flipped.is_some())
        .collect();
    eprintln!("electron ({backend}): all flips: {}", flips(&flipped));
    let first = flipped
        .iter()
        .position(|v| matches!(v.flipped, Some(Frame::Client(_))));
    let last = flipped
        .iter()
        .rposition(|v| matches!(v.flipped, Some(Frame::Client(_))));
    if let (Some(first), Some(last)) = (first, last) {
        let between = &flipped[first..=last];
        let composed = between
            .iter()
            .filter(|v| matches!(v.flipped, Some(Frame::Buffer(_))))
            .count();
        assert_eq!(
            composed, 0,
            "Live composed {composed} frames between the app's own"
        );
    }
}

/// T80 (A39, D100): `seat.toml` applies while the session runs. With feh
/// in fullscreen, `vrr = "off"` keeps variable refresh off; saved as
/// `"fullscreen"` it comes on; saved again with a mistake, its notice is
/// shown over feh (so Live draws the screen again, and variable refresh
/// ends as feh no longer covers it).
#[test]
#[ignore = "a probe: needs a GPU, XWayland and feh"]
fn t80_seat_toml_applies_while_the_session_runs() {
    if !installed("feh") || !installed("Xwayland") {
        skip("feh or XWayland is not installed");
        return;
    }
    let dir = tempfile::tempdir().expect("temporary directory");
    let home = dir.path().join("home");
    std::fs::create_dir_all(&home).expect("home");
    let image = images(dir.path(), 1).remove(0);
    let seat = dir.path().join("seat.toml");
    std::fs::write(&seat, "vrr = \"off\"\nscanout = \"on\"\n").expect("seat.toml");
    let settings = Settings {
        files: ConfigFiles {
            seat: Some(seat.clone()),
            ..ConfigFiles::default()
        },
        scale: None,
        releases: None,
    };
    let edits = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(6));
        std::fs::write(&seat, "vrr = \"fullscreen\"\nscanout = \"on\"\n").expect("seat.toml");
        std::thread::sleep(Duration::from_secs(4));
        std::fs::write(&seat, "vrr = \"sometimes\"\n").expect("seat.toml");
    });
    let command = format!(
        "env HOME={home} XDG_CONFIG_HOME={home} feh --fullscreen --hide-pointer --no-menus {image}",
        home = home.display(),
        image = image.display(),
    );
    let vblanks = host_with(&command, Vec::new(), settings);
    edits.join().expect("the edits");
    let Some(vblanks) = vblanks else {
        return;
    };
    // 60 Hz: vblank n is about n / 60 s into the run.
    let on = |range: std::ops::Range<usize>| {
        vblanks
            .get(range)
            .unwrap_or_default()
            .iter()
            .filter(|v| v.vrr)
            .count()
    };
    let changes: Vec<(usize, bool)> = vblanks
        .iter()
        .enumerate()
        .filter(|(i, v)| *i == 0 || vblanks[i - 1].vrr != v.vrr)
        .map(|(i, v)| (i, v.vrr))
        .collect();
    eprintln!(
        "seat.toml: vrr changes at vblanks {changes:?}; flips {}",
        flips(
            &vblanks
                .iter()
                .copied()
                .filter(|v| v.flipped.is_some())
                .collect::<Vec<_>>()
        )
    );
    let (before, after) = (on(60..330), on(450..570));
    // From the end of that window, where feh is shown as it is, and not from
    // the mistake's own time: a session slow to start has fewer vblanks then.
    let composed_after_mistake = vblanks
        .get(570..)
        .unwrap_or_default()
        .iter()
        .filter(|v| matches!(v.flipped, Some(Frame::Buffer(_))))
        .count();
    eprintln!(
        "seat.toml: {} vblanks; with vrr on: {before} of 270 before the save, {after} of 120 after it; frames of Live's after the mistake: {composed_after_mistake}",
        vblanks.len()
    );
    assert_eq!(before, 0, "vrr = \"off\" kept it off");
    assert_eq!(after, 120, "saved as \"fullscreen\", it came on");
    assert!(
        composed_after_mistake > 0,
        "the mistake's notice was not drawn"
    );
}

/// T78 (F2 invariant 1): a Wayland client that commits only frame callbacks
/// on a window with nothing new (a client pacing itself, as toolkits do
/// when idle or between video frames) is answered once a refresh: about 60
/// answers a second on the 60 Hz screen, not the hidden windows' one.
#[test]
#[ignore = "a probe: needs a GPU"]
fn t78_a_callback_only_client_is_answered_once_a_refresh() {
    let dir = tempfile::tempdir().expect("temporary directory");
    let out = dir.path().join("answers");
    let exe = std::env::current_exe().expect("the test binary");
    let command = format!(
        "env LIVSPEIL_PROBE_OUT={out} {exe} --exact t78_wayland_callback_client --ignored --nocapture",
        out = out.display(),
        exe = exe.display(),
    );
    if host(&command, Vec::new()).is_none() {
        return;
    }
    let answers = std::fs::read_to_string(&out).unwrap_or_default();
    let mut words = answers.split_whitespace().map(str::parse::<f64>);
    let (Some(Ok(count)), Some(Ok(seconds))) = (words.next(), words.next()) else {
        panic!("the client wrote no answers: {answers:?}");
    };
    let rate = count / seconds;
    eprintln!("callback-only client: {count} answers in {seconds:.2} s, {rate:.1} a second");
    assert!(
        (50.0..=62.0).contains(&rate),
        "one answer a refresh at 60 Hz, got {rate:.1} a second"
    );
}

/// T78's client, run by it inside the session host: a window drawn once,
/// then commits of a frame callback alone, each after the last one's
/// answer. Writes "<answers> <seconds>" counted from its third second to
/// its eighth to `LIVSPEIL_PROBE_OUT`.
#[test]
#[ignore = "run by t78 inside the session host"]
fn t78_wayland_callback_client() {
    use livspeil_floor::testclient::{ClientConfig, TestClient};
    let Some(out) = std::env::var_os("LIVSPEIL_PROBE_OUT") else {
        return;
    };
    let conn = wayland_client::Connection::connect_to_env().expect("the Floor's socket");
    let (mut client, mut queue) = TestClient::new(&conn, ClientConfig::default()).expect("client");
    let started = std::time::Instant::now();
    while !client.configured {
        queue.blocking_dispatch(&mut client).expect("configure");
    }
    let qh = queue.handle();
    let (from, to) = (Duration::from_secs(3), Duration::from_secs(8));
    let mut counted = 0u32;
    let mut first: Option<std::time::Instant> = None;
    let mut last = started;
    while started.elapsed() < to {
        let before = client.frames_done;
        client.request_frame(&qh);
        while client.frames_done == before {
            if queue.blocking_dispatch(&mut client).is_err() {
                return;
            }
        }
        let now = std::time::Instant::now();
        if now.duration_since(started) >= from {
            if first.is_none() {
                first = Some(now);
            } else {
                counted += 1;
            }
            last = now;
        }
    }
    let seconds = first.map_or(0.0, |first| last.duration_since(first).as_secs_f64());
    std::fs::write(&out, format!("{counted} {seconds}\n")).expect("answers");
}

/// T75 (A47): an X11 app in fullscreen under the pointer gets the
/// mouse wheel: five clicks down are five presses of button 5.
#[test]
#[ignore = "a probe: needs a GPU and XWayland"]
fn t75_the_wheel_reaches_an_x11_app() {
    if !installed("Xwayland") {
        skip("XWayland is not installed");
        return;
    }
    let dir = tempfile::tempdir().expect("temporary directory");
    let out = dir.path().join("wheel");
    let exe = std::env::current_exe().expect("the test binary");
    let command = format!(
        "env LIVSPEIL_PROBE_OUT={out} {exe} --exact t75_x11_wheel_client --ignored --nocapture",
        out = out.display(),
        exe = exe.display(),
    );
    let mut input = vec![(
        Duration::from_secs(5),
        PointerInput::Absolute {
            x: 0.5,
            y: 0.5,
            time: Duration::from_secs(5),
        },
    )];
    input.extend((0..5).map(|i| wheel_down(Duration::from_millis(6000 + 200 * i), 120)));
    if host(&command, input).is_none() {
        return;
    }
    let presses = std::fs::read_to_string(&out).unwrap_or_default();
    let presses: Vec<&str> = presses.lines().collect();
    eprintln!("x11 wheel: presses {presses:?}");
    assert_eq!(
        presses.iter().filter(|b| **b == "5").count(),
        5,
        "five clicks down, presses {presses:?}"
    );
}

/// The XI2 client's events while `wheel` is sent, the pointer over its
/// window (fullscreen, or of 800 by 600) from a second before.
fn xi2_wheel(fullscreen: bool, wheel: Vec<(Duration, PointerInput)>) -> Option<Vec<String>> {
    if !installed("Xwayland") {
        skip("XWayland is not installed");
        return None;
    }
    let dir = tempfile::tempdir().expect("temporary directory");
    let out = dir.path().join("wheel");
    let exe = std::env::current_exe().expect("the test binary");
    let command = format!(
        "env LIVSPEIL_PROBE_XI2=1 {window}LIVSPEIL_PROBE_OUT={out} {exe} --exact t75_x11_wheel_client --ignored --nocapture",
        window = if fullscreen {
            ""
        } else {
            "LIVSPEIL_PROBE_WINDOWED=1 "
        },
        out = out.display(),
        exe = exe.display(),
    );
    let mut input = vec![(
        Duration::from_secs(5),
        PointerInput::Absolute {
            x: 0.5,
            y: 0.5,
            time: Duration::from_secs(5),
        },
    )];
    input.extend(wheel);
    host(&command, input)?;
    let lines = std::fs::read_to_string(&out).unwrap_or_default();
    let lines: Vec<String> = lines.lines().map(str::to_owned).collect();
    eprintln!("xi2 wheel (fullscreen {fullscreen}): {lines:?}");
    Some(lines)
}

/// `clicks` turns down of `v120` each, a tenth of a second apart.
fn turns_down(clicks: u64, v120: i32) -> Vec<(Duration, PointerInput)> {
    (0..clicks)
        .map(|i| wheel_down(Duration::from_millis(6000 + 100 * i), v120))
        .collect()
}

/// How far `lines` of the XI2 client say the wheel scrolled, in clicks.
fn scrolled(lines: &[String]) -> f64 {
    lines
        .iter()
        .filter_map(|l| l.strip_prefix("xi2-scroll "))
        .filter_map(|l| l.split_once(':')?.1.parse::<f64>().ok())
        .sum()
}

/// T76 (A47): the same as T75 through XInput 2, read as Chromium, Electron
/// and CEF apps (Spotify) read it. The pointer stands still, so the first
/// click tells the app where the wheel is and each one after it scrolls.
#[test]
#[ignore = "a probe: needs a GPU and XWayland"]
fn t76_the_wheel_reaches_an_xi2_app() {
    if let Some(lines) = xi2_wheel(true, turns_down(5, 120)) {
        assert!(
            (4.0..=5.0).contains(&scrolled(&lines)),
            "five clicks down, events {lines:?}"
        );
    }
}

/// T77 (A47): a high-resolution wheel (eighths of a click) over an X11
/// window that is not fullscreen: sixteen eighths scroll two clicks, less
/// the first eighth (as T76's first click).
#[test]
#[ignore = "a probe: needs a GPU and XWayland"]
fn t77_a_high_resolution_wheel_reaches_an_xi2_window() {
    if let Some(lines) = xi2_wheel(false, turns_down(16, 15)) {
        assert!(
            (15.0 / 8.0..=2.0).contains(&scrolled(&lines)),
            "two clicks in eighths, events {lines:?}"
        );
    }
}

/// T83 (A47): the hand moves the mouse a little between the clicks, as a
/// hand does: ten clicks, each after a move of one pixel. No click is
/// lost but the first (as T76's).
#[test]
#[ignore = "a probe: needs a GPU and XWayland"]
fn t83_the_wheel_reaches_an_xi2_app_while_the_mouse_moves() {
    let moved = |turn: (Duration, PointerInput)| {
        let time = turn.0.saturating_sub(Duration::from_millis(50));
        let by = PointerInput::Motion {
            dx: 1.0,
            dy: 0.0,
            unaccelerated: (1.0, 0.0),
            time,
        };
        [(time, by), turn]
    };
    let input = turns_down(10, 120).into_iter().flat_map(moved).collect();
    if let Some(lines) = xi2_wheel(false, input) {
        assert!(
            (9.0..=10.0).contains(&scrolled(&lines)),
            "ten clicks down, events {lines:?}"
        );
    }
}

/// A click of the left button, let go 20 ms later.
fn click(at: Duration) -> [(Duration, PointerInput); 2] {
    [(at, true), (at + Duration::from_millis(20), false)].map(|(time, pressed)| {
        let button = PointerInput::Button {
            button: 0x110,
            pressed,
            time,
        };
        (time, button)
    })
}

/// T84 (A47): a click before each turn of the wheel, the pointer standing
/// still all along.
#[test]
#[ignore = "a probe: needs a GPU and XWayland"]
fn t84_the_wheel_reaches_an_xi2_app_after_a_click() {
    let clicked = |turn: (Duration, PointerInput)| {
        let before = turn.0.saturating_sub(Duration::from_millis(50));
        click(before).into_iter().chain([turn])
    };
    let input = turns_down(10, 120).into_iter().flat_map(clicked).collect();
    if let Some(lines) = xi2_wheel(false, input) {
        assert!(
            (9.0..=10.0).contains(&scrolled(&lines)),
            "ten clicks down, events {lines:?}"
        );
    }
}
