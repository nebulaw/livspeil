// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! XWayland's life (A78), with a real Xwayland of the test's own: a server
//! that dies is started again and X11 apps open on it; one that keeps
//! dying is given up while the session goes on; one that stops answering
//! holds the Floor no longer than the reply limit. Skipped without the
//! Xwayland binary.

use std::time::{Duration, Instant};

use rustix::process::{Pid, Signal, kill_process};
use x11rb::connection::Connection as _;
use x11rb::protocol::xproto::ConnectionExt as _;

use super::output_tests::{Floor, x11_app, x11_window};
use super::*;
use crate::server::{XwaylandDown, XwaylandExit, XwaylandPolicy};

const FIRST_RESTART: Duration = Duration::from_millis(50);

/// Quick restarts, given up after `give_up_after` quick deaths.
pub(super) fn quick(give_up_after: u32) -> XwaylandPolicy {
    XwaylandPolicy {
        first_restart: FIRST_RESTART,
        max_restart: Duration::from_millis(200),
        give_up_after,
        ..XwaylandPolicy::default()
    }
}

/// The reply limit of the tests that stop XWayland.
const LIMIT: Duration = Duration::from_millis(300);

/// The longest the Floor may be held: half the limit before the watchdog
/// looks, up to half more until it looks, the limit for its own question,
/// and room for a loaded machine.
const HELD_AT_MOST: Duration = Duration::from_millis(1500);

/// Quick restarts and a short reply limit.
fn answering_within(limit: Duration) -> XwaylandPolicy {
    XwaylandPolicy {
        reply_limit: limit,
        ..quick(6)
    }
}

/// Signal the test's own XWayland on `display`.
fn signal_xwayland(display: u32, signal: Signal) -> Pid {
    let pid = x11::xwayland_pid(display).expect("the XWayland process");
    kill_process(pid, signal).expect("signalled");
    pid
}

/// Kill the test's own XWayland on `display`, as a crash or the OOM
/// killer would.
pub(super) fn kill_xwayland(display: u32) {
    signal_xwayland(display, Signal::KILL);
}

/// Whether the keyboard and the pointer have a focus.
fn seat_on(state: &mut ServerState) -> (bool, bool) {
    let keyboard = state
        .seat
        .get_keyboard()
        .is_some_and(|k| k.current_focus().is_some());
    let pointer = state
        .seat
        .get_pointer()
        .is_some_and(|p| p.current_focus().is_some());
    (keyboard, pointer)
}

/// Wait until process `pid` is gone (reaped).
fn until_gone(pid: Pid) {
    let deadline = Instant::now() + Duration::from_secs(5);
    let path = format!("/proc/{}", pid.as_raw_pid());
    while std::path::Path::new(&path).exists() {
        assert!(
            Instant::now() < deadline,
            "the stopped XWayland is still there"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// How long the Floor takes to run `job`, and what it found.
fn timed<T: Send + 'static>(
    floor: &Floor,
    job: impl FnOnce(&mut ServerState) -> T + Send + 'static,
) -> (Duration, T) {
    let started = Instant::now();
    let found = floor.ask(job);
    (started.elapsed(), found)
}

/// The server that did not answer was stopped and a new one started.
fn restarted_as_unresponsive(floor: &Floor) {
    assert_eq!(
        floor.xwayland_said(),
        Err(XwaylandDown::Restarting {
            why: XwaylandExit::Unresponsive,
            after: FIRST_RESTART,
        })
    );
    floor.xwayland_said().expect("a new XWayland");
}

/// X08: XWayland is killed while an X11 window is open. Live hears it is
/// down and that a new one comes, the window closes, and an X11 app opens
/// a window on the new server, which numbers its surfaces from the start
/// again: no serial of the dead server's names a surface any more. Before
/// A78 the server stayed dead.
#[test]
fn x08_a_killed_xwayland_starts_again_and_x11_apps_open_on_it() {
    let floor = Floor::with_xwayland(quick(6));
    let Some(display) = floor.x11_display() else {
        return;
    };
    let conn = x11_app(display);
    x11_window(&conn, conn.generate_id().expect("id"));
    floor.until("the X11 window opens", |state| {
        state.windows.iter().any(|w| w.mapped)
    });
    // The seat is on it: keyboard and pointer.
    let (keyboard, pointer) = floor.ask(|state| {
        let window = state.windows[0].id;
        state.keyboard_focus(window, true);
        state.pointer_motion(window, (1.0, 1.0), None);
        seat_on(state)
    });
    assert!(keyboard && pointer, "the seat is on the X11 window");

    kill_xwayland(display);
    assert_eq!(
        floor.xwayland_said(),
        Err(XwaylandDown::Restarting {
            why: XwaylandExit::Exited,
            after: FIRST_RESTART,
        })
    );
    // Let go at the burial, before the backend cleans the client up.
    assert_eq!(
        floor.ask(seat_on),
        (false, false),
        "the seat still holds it"
    );
    floor.until("its window closed", |state| state.windows.is_empty());
    let display = floor.xwayland_said().expect("a new XWayland");
    let stale = floor.ask(|state| {
        (1..=64).any(|serial| state.xwayland_shell.surface_for_serial(serial).is_some())
    });
    assert!(!stale, "a dead server's serial still names a surface");
    floor.until("the dead server's source and files are gone", |state| {
        !state.xwayland.has_grave()
    });

    let conn = x11_app(display);
    x11_window(&conn, conn.generate_id().expect("id"));
    floor.until("an X11 window opens on the new server", |state| {
        state.windows.iter().any(|w| w.mapped)
    });
}

/// X09: XWayland dies each time soon after it starts. After the policy's
/// count of quick deaths it is given up, Live is told why, nothing starts
/// it again, and Wayland clients are still served.
#[test]
fn x09_an_xwayland_that_keeps_dying_is_given_up_and_the_session_goes_on() {
    const DEATHS: u32 = 3;
    let floor = Floor::with_xwayland(quick(DEATHS));
    let Some(mut display) = floor.x11_display() else {
        return;
    };
    for death in 1..=DEATHS {
        kill_xwayland(display);
        match floor.xwayland_said() {
            Err(XwaylandDown::Restarting {
                why: XwaylandExit::Exited,
                after,
            }) if death < DEATHS => {
                assert_eq!(after, FIRST_RESTART * 2u32.pow(death - 1));
                display = floor.xwayland_said().expect("started again");
            }
            Err(XwaylandDown::GaveUp {
                why: XwaylandExit::Exited,
                deaths,
            }) if death == DEATHS => assert_eq!(deaths, DEATHS),
            other => panic!("death {death}: {other:?}"),
        }
    }
    floor.messages.send(ToFloor::StartXwayland).expect("sent");
    std::thread::sleep(FIRST_RESTART * 4);
    let said: Vec<_> = floor
        .told
        .try_iter()
        .filter(|told| matches!(told, FromFloor::Xwayland(_)))
        .collect();
    assert!(said.is_empty(), "started after it was given up: {said:?}");
    assert!(
        floor
            .ask(|state| state.xwayland.describe())
            .contains("given up")
    );

    let (mut client, mut queue) = floor.client();
    queue
        .roundtrip(&mut client)
        .expect("Wayland clients are served");
}

/// X10: XWayland is stopped (SIGSTOP) and the Floor asks it something
/// through Smithay's window manager, which waits with no limit of its own.
/// The watchdog cuts the server off: the Floor is held less than
/// `HELD_AT_MOST`, the stopped process is killed, Live is told it did not
/// answer, a new one starts, and Wayland clients are served. Before A78
/// the Floor, and every app, froze for good.
#[test]
fn x10_a_stopped_xwayland_holds_the_floor_no_longer_than_the_limit() {
    let floor = Floor::with_xwayland(answering_within(LIMIT));
    let Some(mut display) = floor.x11_display() else {
        return;
    };
    // Stopped at once (the watchdog may not have its connection yet: the
    // process state is the evidence), then a server watched for a while
    // (the watchdog asks it, and waits).
    for pause in [Duration::ZERO, LIMIT * 3] {
        std::thread::sleep(pause);
        let pid = signal_xwayland(display, Signal::STOP);
        let (held, answered) = timed(&floor, |state| {
            let wm = state.xwayland.wm_mut().expect("its window manager");
            wm.get_randr_primary_output().is_ok()
        });
        eprintln!("x10: after {pause:?}, the Floor was held {held:?}");
        assert!(!answered, "a stopped server answered");
        assert!(held < HELD_AT_MOST, "the Floor was held {held:?}");
        assert_eq!(
            floor.xwayland_said(),
            Err(XwaylandDown::Restarting {
                why: XwaylandExit::Unresponsive,
                after: if pause.is_zero() {
                    FIRST_RESTART
                } else {
                    FIRST_RESTART * 2
                },
            })
        );
        display = floor.xwayland_said().expect("a new XWayland");
        until_gone(pid);
    }
    let (mut client, mut queue) = floor.client();
    queue
        .roundtrip(&mut client)
        .expect("Wayland clients are served");
}

/// X11: an X11 app grabs the X server and, holding it, opens a window;
/// the Floor then asks the server through its window manager, four times
/// over four reply limits. XWayland (24.1) answers its window manager
/// during a grab, so nothing is held: the window opens, each question is
/// answered at once, and the server is not stopped.
#[test]
fn x11_a_held_server_grab_neither_holds_the_floor_nor_stops_xwayland() {
    let floor = Floor::with_xwayland(answering_within(LIMIT));
    let Some(display) = floor.x11_display() else {
        return;
    };
    let app = x11_app(display);
    app.grab_server().expect("grab");
    x11_window(&app, app.generate_id().expect("id"));
    floor.until("the X11 window opens", |state| {
        state.windows.iter().any(|w| w.mapped)
    });
    // The Floor waits on the server while the grab is held.
    for _ in 0..4 {
        let (held, answered) = timed(&floor, |state| {
            let wm = state.xwayland.wm_mut().expect("its window manager");
            wm.get_randr_primary_output().is_ok()
        });
        assert!(answered, "the window manager was not answered");
        assert!(held < LIMIT, "the Floor was held {held:?}");
        std::thread::sleep(LIMIT);
    }
    let said: Vec<_> = floor
        .told
        .try_iter()
        .filter(|told| matches!(told, FromFloor::Xwayland(_)))
        .collect();
    assert!(said.is_empty(), "stopped during a grab: {said:?}");
    app.ungrab_server().expect("ungrab");
    app.flush().expect("flush");
}

/// X12: the Floor's own question (a window's initial state, asked as it
/// maps) to a stopped XWayland ends within the reply limit, and the server
/// is cut off without the watchdog.
#[test]
fn x12_the_floors_own_question_to_a_stopped_xwayland_ends_within_the_limit() {
    let floor = Floor::with_xwayland(answering_within(LIMIT));
    let Some(display) = floor.x11_display() else {
        return;
    };
    let app = x11_app(display);
    x11_window(&app, app.generate_id().expect("id"));
    floor.until("the X11 window opens", |state| {
        state.windows.iter().any(|w| w.mapped)
    });
    signal_xwayland(display, Signal::STOP);
    let (held, ()) = timed(&floor, |state| {
        let window = state.windows[0].x11().cloned().expect("X11");
        state.read_initial_state(&window);
    });
    eprintln!("x12: the Floor was held {held:?}");
    assert!(held < LIMIT * 2, "the Floor was held {held:?}");
    restarted_as_unresponsive(&floor);
}

/// X13: a stopped XWayland that the Floor does not wait on (a debugger's
/// stop) is left alone: after several reply limits nothing is said, and
/// once it goes on, X11 windows open on it.
#[test]
fn x13_a_stopped_xwayland_the_floor_does_not_wait_on_is_left_alone() {
    let floor = Floor::with_xwayland(answering_within(LIMIT));
    let Some(display) = floor.x11_display() else {
        return;
    };
    signal_xwayland(display, Signal::STOP);
    std::thread::sleep(LIMIT * 4);
    let (held, ()) = timed(&floor, |_| ());
    assert!(held < LIMIT, "the Floor was held {held:?}");
    let said: Vec<_> = floor
        .told
        .try_iter()
        .filter(|told| matches!(told, FromFloor::Xwayland(_)))
        .collect();
    assert!(said.is_empty(), "a stopped server was stopped: {said:?}");
    signal_xwayland(display, Signal::CONT);
    let app = x11_app(display);
    x11_window(&app, app.generate_id().expect("id"));
    floor.until("an X11 window opens", |state| {
        state.windows.iter().any(|w| w.mapped)
    });
}

/// X14: the X11 window manager's events still queued when its server ends
/// (an app was busy opening windows; three times, with a Floor each) reach
/// the Floor after it: they are handled by that manager and never stop the
/// Floor. Before, the Floor's
/// thread panicked asking for a manager that was gone.
#[test]
fn x14_events_a_window_manager_left_queued_never_stop_the_floor() {
    for _ in 0..3 {
        let floor = Floor::with_xwayland(quick(6));
        let Some(display) = floor.x11_display() else {
            return;
        };
        let app = x11_app(display);
        for _ in 0..200 {
            x11_window(&app, app.generate_id().expect("id"));
        }
        floor.ask(|state| {
            state.end_xwayland();
        });
        for _ in 0..20 {
            std::thread::sleep(Duration::from_millis(5));
            floor.ask(|_| ());
        }
    }
}

/// X15: a restart that cannot start a server (no memory or descriptors
/// just after a crash) is one more quick death: the next one is tried
/// after a longer wait, and X11 apps open on it. Only the first start of
/// the session gives X11 up when it cannot start.
#[test]
fn x15_a_restart_that_cannot_start_is_tried_again() {
    let floor = Floor::with_xwayland(quick(6));
    let Some(display) = floor.x11_display() else {
        return;
    };
    floor.ask(|state| state.xwayland.fail_spawns = 1);
    kill_xwayland(display);
    assert_eq!(
        floor.xwayland_said(),
        Err(XwaylandDown::Restarting {
            why: XwaylandExit::Exited,
            after: FIRST_RESTART,
        })
    );
    assert_eq!(
        floor.xwayland_said(),
        Err(XwaylandDown::Restarting {
            why: XwaylandExit::Failed("Xwayland: refused by the test".to_owned()),
            after: FIRST_RESTART * 2,
        })
    );
    let display = floor.xwayland_said().expect("a new XWayland");
    let app = x11_app(display);
    x11_window(&app, app.generate_id().expect("id"));
    floor.until("an X11 window opens", |state| {
        state.windows.iter().any(|w| w.mapped)
    });

    let first = Floor::with_xwayland(quick(6));
    first.ask(|state| state.xwayland.fail_spawns = 1);
    first.messages.send(ToFloor::StartXwayland).expect("sent");
    assert!(matches!(
        first.xwayland_said(),
        Err(XwaylandDown::CannotStart(_))
    ));
}
