// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The whole session on a screen whose driver refuses, loses vblanks, whose
//! seat goes and whose monitor comes and goes (A73, A64, A74): the picture
//! comes back with no input, with one pointer, and a session that must end
//! ends once, with its reason. And on a GPU with no video memory for one
//! window (A76): the session goes on, and a window that draws nothing more
//! still shows once memory is back. And on a GPU still busy (board T01):
//! input is handled while no frame can be presented.

use std::time::Duration;

use livspeil_floor::session::{CommitKind, Fault, Frame, PointerInput, Vblank};
use livspeil_live::session_host::{CompletionHold, SessionEnd};

use super::{Display, RUN_FOR, images, installed, seat_file, session_on, skip};

const SECOND: Duration = Duration::from_secs(1);

/// Nothing but the desktop.
const NO_APP: &str = "sleep 60";

fn refuse(commit: CommitKind, commits: u32) -> Fault {
    Fault::Refuse { commit, commits }
}

/// The pointer comes onto the screen two seconds after the start.
fn a_pointer() -> Vec<(Duration, PointerInput)> {
    let at = PointerInput::Absolute {
        x: 0.5,
        y: 0.5,
        time: 2 * SECOND,
    };
    vec![(2 * SECOND, at)]
}

/// Run `command` with `faults`, apps' buffers going to the screen as they are.
fn run(
    command: &str,
    faults: Vec<(Duration, Fault)>,
    input: Vec<(Duration, PointerInput)>,
) -> Option<(Result<(), SessionEnd>, Vec<Vblank>)> {
    let dir = tempfile::tempdir().expect("temporary directory");
    let settings = seat_file(dir.path(), "scanout = \"on\"\n");
    let display = Display {
        faults,
        ..Display::default()
    };
    session_on(display, command, input, settings)
}

fn went_on(ended: &Result<(), SessionEnd>) {
    let time = matches!(ended, Err(SessionEnd::Screen(why)) if why.contains("ran its time"));
    assert!(time, "{ended:?}");
}

/// The vblanks from `from` to `to` after the start, of a session that ran
/// its time (its timer is a little slower than 60 Hz).
fn between(vblanks: &[Vblank], from: Duration, to: Duration) -> &[Vblank] {
    let at = |t: Duration| {
        let index = vblanks.len() as u128 * t.as_millis() / RUN_FOR.as_millis();
        usize::try_from(index).map_or(vblanks.len(), |i| i.min(vblanks.len()))
    };
    &vblanks[at(from)..at(to)]
}

/// T85: the desktop at rest, with no input after the pointer came. Away and
/// back, with the first two commits after it refused; away and back twice,
/// quickly; then access denied just before the seat goes.
#[test]
#[ignore = "a probe: needs a GPU"]
fn t85_the_desktop_comes_back_after_refusals_with_no_input() {
    let half = SECOND / 2;
    let faults = vec![
        (4 * SECOND, Fault::Pause),
        (4 * SECOND + half / 2, refuse(CommitKind::Any, 2)),
        (4 * SECOND + half, Fault::Resume),
        (7 * SECOND, Fault::Pause),
        (7 * SECOND + SECOND / 100, Fault::Resume),
        (7 * SECOND + SECOND / 50, Fault::Pause),
        (7 * SECOND + SECOND / 30, Fault::Resume),
        (10 * SECOND, Fault::Pause),
        (10 * SECOND + half / 2, Fault::DenyAccess { commits: 1 }),
        (10 * SECOND + half, Fault::Resume),
        (10 * SECOND + half + SECOND / 10, Fault::Pause),
        (11 * SECOND, Fault::Resume),
    ];
    let Some((ended, vblanks)) = run(NO_APP, faults, a_pointer()) else {
        return;
    };
    went_on(&ended);
    for (from, what) in [
        (4 * SECOND + half, "after two refusals"),
        (7 * SECOND, "after two quick switches"),
        (11 * SECOND, "after access was denied"),
    ] {
        let after = between(&vblanks, from, from + SECOND);
        let back = after
            .iter()
            .position(|v| matches!(v.flipped, Some(Frame::Buffer(_))));
        eprintln!("{what}: the picture is back after {back:?} refreshes");
        assert!(back.is_some(), "{what}: the screen stays blank");
        let end = between(&vblanks, from + SECOND, from + 2 * SECOND);
        assert!(
            end.iter().all(|v| v.pointer.plane != v.pointer.frame),
            "{what}: not one pointer"
        );
    }
}

/// T86: a driver that refuses for ever ends the session once, with what it
/// refused, after about four seconds.
#[test]
#[ignore = "a probe: needs a GPU"]
fn t86_a_driver_that_refuses_for_ever_ends_the_session_with_its_reason() {
    let faults = vec![
        (4 * SECOND, refuse(CommitKind::Any, u32::MAX)),
        (4 * SECOND, Fault::Pause),
        (4 * SECOND + SECOND / 10, Fault::Resume),
    ];
    let Some((ended, vblanks)) = run(NO_APP, faults, a_pointer()) else {
        return;
    };
    eprintln!("{} vblanks, then {ended:?}", vblanks.len());
    let Err(SessionEnd::Screen(why)) = ended else {
        panic!("{ended:?}");
    };
    assert!(why.contains("refused 7 frames in a row"), "{why}");
    assert!((60 * 7..60 * 10).contains(&vblanks.len()));
}

/// T87: feh's buffers go to the screen as they are. One refused right after
/// a console switch, and one in the middle of the slideshow: each is composed
/// instead, and later ones go there directly again.
#[test]
#[ignore = "a probe: needs a GPU, XWayland and feh"]
fn t87_an_apps_refused_buffer_is_composed_and_the_next_goes_direct() {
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
         --no-menus --slideshow-delay 0.4 {images}",
        home = home.display(),
        images = list.join(" "),
    );
    let faults = vec![
        (6 * SECOND, Fault::Pause),
        (6 * SECOND + SECOND / 4, refuse(CommitKind::Client, 1)),
        (6 * SECOND + SECOND / 2, Fault::Resume),
        (9 * SECOND, refuse(CommitKind::Client, 1)),
    ];
    let Some((ended, vblanks)) = run(&command, faults, Vec::new()) else {
        return;
    };
    went_on(&ended);
    let shown = |from, to| {
        between(&vblanks, from, to)
            .iter()
            .filter_map(|v| v.flipped)
            .fold((0, 0), |(direct, composed), frame| match frame {
                Frame::Client(_) => (direct + 1, composed),
                Frame::Buffer(_) => (direct, composed + 1),
            })
    };
    for from in [6 * SECOND + SECOND / 2, 9 * SECOND] {
        let (direct, composed) = shown(from, from + 2 * SECOND);
        eprintln!("after {from:?}: {direct} of feh's buffers, {composed} of Live's");
        assert!(composed > 0, "the refused one is composed");
        assert!(direct > 0, "the others are shown as they are");
    }
}

/// T95's greys: window 1 changes between three; window 2 is one grey, its
/// child (a subsurface) another. None is a colour the desktop draws.
const FIRST: [u8; 3] = [100, 112, 124];
const SECOND_ROOT: u8 = 170;
const SECOND_CHILD: u8 = 230;
/// When T95's second window adds its child, after the probe starts.
const CHILD_AT: Duration = Duration::from_millis(7500);

/// How many pixels of `grey` a frame shows.
type Greys = Vec<(u8, usize)>;

/// T95 (A76, D109): two windows, and no video memory for the second one's
/// content from 5.5 to 10.5 seconds: Live's work for it is replaced by a
/// texture over the device's limits inside the same error scopes (a
/// validation error, taken for no memory), so the scopes are crossed. In the
/// middle of that it adds a child surface, whose texture cannot be made.
/// The session goes on, the second window keeps its last picture (without
/// the child), the first keeps changing, and once memory is back the second
/// window's next picture shows its child.
#[test]
#[ignore = "a probe: needs a GPU"]
fn t95_a_window_without_video_memory_keeps_its_picture_and_the_session_goes_on() {
    use std::time::{Instant, SystemTime, UNIX_EPOCH};

    use livspeil_live::nested::{MemoryFault, server::WindowId};

    let Some(reader) = super::pixels::Reader::new() else {
        return;
    };
    let started = Instant::now();
    let child_at = SystemTime::now()
        .checked_add(CHILD_AT)
        .and_then(|at| at.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |at| at.as_millis());
    let exe = std::env::current_exe().expect("the test binary");
    let client = |role: &str| {
        format!(
            "env LIVSPEIL_PROBE_ROLE={role} LIVSPEIL_PROBE_AT={child_at} {exe} \
             --exact faults::t95_memory_client --ignored --nocapture",
            exe = exe.display(),
        )
    };
    let command = format!("{} & sleep 1; {}; wait", client("first"), client("second"));
    let memory = vec![MemoryFault {
        window: WindowId(2),
        from: Duration::from_millis(5500),
        until: Duration::from_millis(10_500),
    }];
    let Some(seen) = greys_seen(reader, started, memory, &command) else {
        return;
    };
    let shows = |greys: &Greys, grey: u8, least: usize| {
        greys
            .iter()
            .any(|&(g, pixels)| g == grey && pixels >= least)
    };
    let during = |from: u64, to: u64| {
        let (from, to) = (Duration::from_millis(from), Duration::from_millis(to));
        seen.iter()
            .filter(move |(at, _)| (from..to).contains(at))
            .map(|(_, greys)| greys)
    };
    let window = 20_000;
    let child = 3_000;
    assert!(
        during(4000, 5300).any(|g| shows(g, SECOND_ROOT, window)),
        "the second window was not shown before its memory ran out"
    );
    let short: Vec<&Greys> = during(8500, 10_000).collect();
    eprintln!(
        "{} frames read while the second window had no memory",
        short.len()
    );
    assert!(!short.is_empty(), "no frame read while memory was short");
    for greys in &short {
        assert!(
            shows(greys, SECOND_ROOT, window),
            "it lost its picture: {greys:?}"
        );
        assert!(
            !shows(greys, SECOND_CHILD, child),
            "a child without memory: {greys:?}"
        );
    }
    let first_shown = FIRST
        .iter()
        .filter(|&&grey| short.iter().any(|g| shows(g, grey, window)))
        .count();
    assert!(
        first_shown >= 2,
        "the first window stopped changing: {short:?}"
    );
    assert!(
        during(11_500, 13_800).any(|g| shows(g, SECOND_CHILD, child)),
        "the child did not show once memory was back"
    );
}

/// T96 (A76, D109): one window on an otherwise idle desktop, no input. It
/// adds a child surface while it has no video memory (5.5 to 10.5 seconds)
/// and then draws nothing at all. Once memory is back the child shows: the
/// session wakes by itself to ask for the window's content again, though
/// nothing else draws.
#[test]
#[ignore = "a probe: needs a GPU"]
fn t96_a_still_window_refused_shows_once_memory_is_back_on_an_idle_desktop() {
    use std::time::{Instant, SystemTime, UNIX_EPOCH};

    use livspeil_live::nested::{MemoryFault, server::WindowId};

    let Some(reader) = super::pixels::Reader::new() else {
        return;
    };
    let started = Instant::now();
    let child_at = SystemTime::now()
        .checked_add(CHILD_AT)
        .and_then(|at| at.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |at| at.as_millis());
    let exe = std::env::current_exe().expect("the test binary");
    let command = format!(
        "env LIVSPEIL_PROBE_ROLE=still LIVSPEIL_PROBE_AT={child_at} {exe} \
         --exact faults::t95_memory_client --ignored --nocapture",
        exe = exe.display(),
    );
    let memory = vec![MemoryFault {
        window: WindowId(1),
        from: Duration::from_millis(5500),
        until: Duration::from_millis(10_500),
    }];
    let Some(seen) = greys_seen(reader, started, memory, &command) else {
        return;
    };
    let shows = |greys: &Greys, grey: u8, least: usize| {
        greys
            .iter()
            .any(|&(g, pixels)| g == grey && pixels >= least)
    };
    let after = |from: u64| {
        let from = Duration::from_millis(from);
        seen.iter()
            .filter(move |(at, _)| *at >= from)
            .map(|(_, greys)| greys)
    };
    assert!(
        seen.iter()
            .filter(|(at, _)| *at < Duration::from_millis(5300))
            .any(|(_, g)| shows(g, SECOND_ROOT, 20_000)),
        "the window was not shown before the fault ({} flips, the last {:?})",
        seen.len(),
        seen.last()
    );
    let during: Vec<&Greys> = seen
        .iter()
        .filter(|(at, _)| (Duration::from_millis(5500)..Duration::from_millis(10_000)).contains(at))
        .map(|(_, greys)| greys)
        .collect();
    assert!(
        during.iter().all(|g| !shows(g, SECOND_CHILD, 3_000)),
        "a child without memory"
    );
    assert!(
        after(10_500).any(|g| shows(g, SECOND_CHILD, 3_000)),
        "the child did not show once memory was back ({} frames after it)",
        after(10_500).count()
    );
}

/// T97 (board T01): a GPU still busy with a frame. Its completions stop for
/// 0.8 seconds (`CompletionHold`), less than the second after which Live
/// gives an unshown frame up and draws another. One window repaints five
/// times a second (T95's first client) and the pointer moves meanwhile: the
/// pointer moves on its plane, so the session's thread handles input, and no
/// frame of Live's is shown, so that thread did not wait for the GPU itself.
/// Frames come again after.
#[test]
#[ignore = "a probe: needs a GPU"]
fn t97_input_is_handled_while_the_gpu_is_still_busy() {
    let (from, until) = (5 * SECOND, 5 * SECOND + SECOND * 8 / 10);
    let exe = std::env::current_exe().expect("the test binary");
    let command = format!(
        "env LIVSPEIL_PROBE_ROLE=first {} --exact faults::t95_memory_client --ignored --nocapture",
        exe.display(),
    );
    // The last frame before the hold was shown, and one waits for the GPU;
    // a vblank's time is only known to a few refreshes (`between`).
    let (settled, ending) = (from + SECOND / 4, until - SECOND / 10);
    let moves: Vec<Duration> = (0..8).map(|i| settled + i * SECOND / 20).collect();
    let mut input = a_pointer();
    input.extend(pointer_moves(&moves));
    let dir = tempfile::tempdir().expect("temporary directory");
    let display = Display {
        completions: Some(CompletionHold { from, until }),
        ..Display::default()
    };
    let settings = seat_file(dir.path(), "");
    let Some((ended, vblanks)) = session_on(display, &command, input, settings) else {
        return;
    };
    went_on(&ended);
    let frames = |from, to| {
        let shown = between(&vblanks, from, to).iter();
        shown.filter(|v| v.flipped.is_some()).count()
    };
    let before = frames(from - SECOND, from);
    let held = frames(settled, ending);
    let after = frames(until, until + SECOND);
    let busy = between(&vblanks, settled, ending);
    let moved = busy.iter().filter(|v| v.state).count();
    eprintln!(
        "frames shown: {before} in the second before, {held} while the GPU was busy, {after} in \
         the second after; {moved} of {} pointer moves shown while it was busy",
        moves.len()
    );
    assert!(before > 0, "the window was not drawn before");
    assert!(moved >= moves.len() / 2, "input waited for the GPU");
    assert_eq!(held, 0, "the session's thread waited for the GPU itself");
    assert!(after > 0, "no frame once the GPU was done");
}

/// Run `command` in a session with `memory` faults, and describe every
/// flip by the greys it shows and their pixels, with when it came after
/// `started`; `None` when the session could not run (said).
fn greys_seen(
    reader: super::pixels::Reader,
    started: std::time::Instant,
    memory: Vec<livspeil_live::nested::MemoryFault>,
    command: &str,
) -> Option<Vec<(Duration, Greys)>> {
    use std::sync::mpsc;

    use livspeil_floor::session::{FlipTap, FlippedFrame};

    let (send, frames) = mpsc::channel();
    let tap = FlipTap::new(move |shown: FlippedFrame| {
        let pixels = shown
            .plane
            .map_err(|e| e.to_string())
            .and_then(|plane| reader.read(plane, shown.size));
        let _ = send.send((started.elapsed(), pixels, shown.size.0 as usize));
    });
    let described = std::thread::spawn(move || {
        frames
            .into_iter()
            .map(
                |(at, pixels, width): (Duration, Result<_, String>, usize)| {
                    let pixels: super::pixels::Pixels = pixels.expect("a frame read");
                    let greys: Greys = super::pixels::coverage(&pixels.bands(), width)
                        .iter()
                        .filter_map(|c| {
                            let [_, r, g, b] = c.colour.to_be_bytes();
                            (r == g && g == b).then_some((r, c.pixels))
                        })
                        .collect();
                    (at, greys)
                },
            )
            .collect::<Vec<(Duration, Greys)>>()
    });
    let dir = tempfile::tempdir().expect("temporary directory");
    let display = Display {
        on_flip: Some(tap),
        memory,
        ..Display::default()
    };
    let ran = session_on(display, command, Vec::new(), seat_file(dir.path(), ""));
    let seen = described.join().expect("every frame described");
    let (ended, _) = ran?;
    went_on(&ended);
    Some(seen)
}

/// T95's and T96's clients, run by them inside the session host. "first"
/// paints its window a new grey of [`FIRST`] five times a second; "second"
/// paints its window [`SECOND_ROOT`], and from `LIVSPEIL_PROBE_AT`
/// (milliseconds since the epoch) a child surface [`SECOND_CHILD`] too;
/// "still" draws only when it is configured and when it adds the child.
/// Each stops after 13 seconds.
#[test]
#[ignore = "run by t95 inside the session host"]
fn t95_memory_client() {
    use std::time::{Instant, SystemTime, UNIX_EPOCH};

    use livspeil_floor::testclient::{ClientConfig, TestClient};

    let Some(role) = std::env::var_os("LIVSPEIL_PROBE_ROLE") else {
        return;
    };
    let first = role == "first";
    let still = role == "still";
    let child_at: u128 = std::env::var("LIVSPEIL_PROBE_AT")
        .ok()
        .and_then(|at| at.parse().ok())
        .unwrap_or(u128::MAX);
    let conn = wayland_client::Connection::connect_to_env().expect("the Floor's socket");
    // The first is larger, so the second never hides it all.
    let config = ClientConfig {
        title: format!("t95 {}", role.to_string_lossy()),
        size: if first { (960, 600) } else { (480, 300) },
        ..ClientConfig::default()
    };
    let (mut client, mut queue) = TestClient::new(&conn, config).expect("client");
    while !client.configured {
        queue.blocking_dispatch(&mut client).expect("configure");
    }
    let qh = queue.handle();
    let whole = (0, 0, 1 << 14, 1 << 14);
    let started = Instant::now();
    let mut child = None;
    let mut tick = 0usize;
    let mut painted_for = None;
    while started.elapsed() < Duration::from_secs(13) {
        if first {
            let grey = FIRST[tick % FIRST.len()];
            client.paint(&qh, whole, |_, _| grey);
        } else {
            let now = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |now| now.as_millis());
            let adds_child = child.is_none() && now >= child_at;
            if adds_child {
                child = client.create_subsurface(&qh, (20, 20));
            }
            if let Some(child) = child.as_ref().filter(|_| adds_child || !still) {
                client.draw_subsurface(child, &qh, (80, 80), SECOND_CHILD);
            }
            // A still client draws again only when it must: when it is
            // configured (to its size on the screen) or adds its child.
            if painted_for != Some(client.configures) || adds_child || !still {
                client.paint(&qh, whole, |_, _| SECOND_ROOT);
                painted_for = Some(client.configures);
            }
        }
        if queue.roundtrip(&mut client).is_err() {
            return;
        }
        tick += 1;
        std::thread::sleep(Duration::from_millis(200));
    }
}

/// The pointer at `x` across the screen at each of `times` after the start.
fn pointer_moves(times: &[Duration]) -> Vec<(Duration, PointerInput)> {
    let at = |(i, time): (usize, &Duration)| {
        #[allow(clippy::cast_precision_loss)]
        let x = 0.2 + 0.05 * (i % 10) as f64;
        let event = PointerInput::Absolute {
            x,
            y: 0.5,
            time: *time,
        };
        (*time, event)
    };
    times.iter().enumerate().map(at).collect()
}

/// T88: commits whose vblank never comes (A74). The first frame after a
/// console switch, then a move of the pointer on its plane: each is given up
/// after a second, and the picture and the pointer move again with no other
/// input.
#[test]
#[ignore = "a probe: needs a GPU"]
fn t88_a_vblank_that_never_comes_does_not_freeze_the_screen() {
    let resume = 4 * SECOND + SECOND / 10;
    let faults = vec![
        (4 * SECOND, Fault::Pause),
        (4 * SECOND, Fault::LoseVblanks { commits: 1 }),
        (resume, Fault::Resume),
        (8 * SECOND, Fault::LoseVblanks { commits: 1 }),
    ];
    let moves: Vec<Duration> = (0..30).map(|i| 8 * SECOND + i * SECOND / 10).collect();
    let mut input = a_pointer();
    input.extend(pointer_moves(&moves));
    let Some((ended, vblanks)) = run(NO_APP, faults, input) else {
        return;
    };
    went_on(&ended);
    let flipped = |from, to| {
        between(&vblanks, from, to)
            .iter()
            .filter(|v| matches!(v.flipped, Some(Frame::Buffer(_))))
            .count()
    };
    let lost = flipped(resume, resume + SECOND * 8 / 10);
    let back = flipped(resume, resume + 2 * SECOND);
    eprintln!("after the switch: {lost} frames in the first 0.8 s, {back} in 2 s");
    assert_eq!(lost, 0, "the first frame's vblank was lost");
    assert!(back > 0, "the screen stays frozen");
    let moved = between(&vblanks, 9 * SECOND + SECOND / 2, 11 * SECOND)
        .iter()
        .filter(|v| v.state)
        .count();
    eprintln!("the pointer moved on its plane {moved} times after the lost one");
    assert!(moved > 0, "the cursor plane stays frozen");
}

/// T89: the monitor switched off for three seconds, then on; then off and on
/// again within a tenth of a second (A74). The desktop at rest, the pointer
/// moving while there is no monitor.
#[test]
#[ignore = "a probe: needs a GPU"]
fn t89_a_monitor_switched_off_and_on_gets_its_picture_back_with_no_input() {
    let faults = vec![
        (4 * SECOND, Fault::Unplug),
        (7 * SECOND, Fault::Plug { size: super::SIZE }),
        (10 * SECOND, Fault::Unplug),
        (10 * SECOND + SECOND / 10, Fault::Plug { size: super::SIZE }),
    ];
    let moves: Vec<Duration> = (0..20).map(|i| 5 * SECOND + i * SECOND / 10).collect();
    let mut input = a_pointer();
    input.extend(pointer_moves(&moves));
    let Some((ended, vblanks)) = run(NO_APP, faults, input) else {
        return;
    };
    went_on(&ended);
    let dark = between(&vblanks, 4 * SECOND + SECOND / 2, 7 * SECOND);
    let committed = dark.iter().filter(|v| v.state || v.flipped.is_some());
    eprintln!("{} commits ended without a monitor", committed.count());
    assert!(
        dark.iter().all(|v| !v.state && v.flipped.is_none()),
        "nothing is committed without a monitor"
    );
    for (from, what) in [
        (7 * SECOND, "switched on"),
        (10 * SECOND, "off and on quickly"),
    ] {
        let after = between(&vblanks, from, from + SECOND);
        let back = after.iter().position(|v| v.flipped.is_some());
        eprintln!("{what}: the picture is back after {back:?} refreshes");
        assert!(back.is_some(), "{what}: the screen stays dark");
    }
    assert!(
        vblanks.iter().all(|v| v.screen <= 1),
        "the same screen (0 before the first)"
    );
}

/// T90: the monitor unplugged, and one with another mode plugged in (A74):
/// a new screen of its size is lent, and Live draws on it.
#[test]
#[ignore = "a probe: needs a GPU"]
fn t90_a_monitor_with_another_mode_gets_a_screen_of_its_own() {
    let faults = vec![
        (4 * SECOND, Fault::Unplug),
        (5 * SECOND, Fault::Plug { size: (1024, 768) }),
    ];
    let Some((ended, vblanks)) = run(NO_APP, faults, a_pointer()) else {
        return;
    };
    went_on(&ended);
    let after = between(&vblanks, 5 * SECOND, 7 * SECOND);
    let drawn = after
        .iter()
        .position(|v| v.screen == 2 && matches!(v.flipped, Some(Frame::Buffer(_))));
    eprintln!("the new screen's first frame after {drawn:?} refreshes");
    assert!(drawn.is_some(), "nothing is drawn on the new screen");
    let end = between(&vblanks, 8 * SECOND, RUN_FOR);
    assert!(end.iter().all(|v| v.screen == 2), "the new screen stays");
}

/// Settings saved while the session is at rest: one that cannot apply
/// is told on the screen, with nothing else to draw.
#[test]
#[ignore = "a probe: needs a GPU"]
fn t98_a_refused_save_shows_on_the_screen_at_rest() {
    let dir = tempfile::tempdir().expect("temporary directory");
    let theme = dir.path().join("theme.toml");
    let good = "[components.picker.search]\nicon_size = 28\n";
    std::fs::write(&theme, good).expect("theme.toml");
    let mut settings = seat_file(dir.path(), "");
    settings.files.ui = Some(dir.path().to_owned());
    let saves = std::thread::spawn(move || {
        std::thread::sleep(4 * SECOND);
        std::fs::write(&theme, format!("{good}icon_size = 30\n")).expect("save");
    });
    let ran = session_on(Display::default(), NO_APP, a_pointer(), settings);
    saves.join().expect("the saves");
    let Some((ended, vblanks)) = ran else { return };
    went_on(&ended);
    let drawn = |from, to| {
        between(&vblanks, from, to)
            .iter()
            .filter(|v| matches!(v.flipped, Some(Frame::Buffer(_))))
            .count()
    };
    // Around the save, whose time is the host's and not the screen's.
    let (before, after) = (
        drawn(3 * SECOND, 4 * SECOND - SECOND / 4),
        drawn(4 * SECOND, 6 * SECOND),
    );
    eprintln!("{before} frames at rest, {after} after the save");
    assert_eq!(before, 0, "the desktop is at rest");
    assert!(after > 5, "the notice comes in: {after}");
}
