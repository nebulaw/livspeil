// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! XWayland's life (A78), with a real Xwayland of the test's own: a server
//! that dies is started again and X11 apps open on it; one that keeps
//! dying is given up while the session goes on. Skipped without the
//! Xwayland binary.

use std::time::Duration;

use rustix::process::{Signal, kill_process};
use x11rb::connection::Connection as _;

use super::output_tests::{Floor, x11_app, x11_window};
use super::*;
use crate::server::{XwaylandDown, XwaylandExit, XwaylandPolicy};

const FIRST_RESTART: Duration = Duration::from_millis(50);

/// Quick restarts, given up after `give_up_after` quick deaths.
fn quick(give_up_after: u32) -> XwaylandPolicy {
    XwaylandPolicy {
        first_restart: FIRST_RESTART,
        max_restart: Duration::from_millis(200),
        give_up_after,
        ..XwaylandPolicy::default()
    }
}

/// Kill the test's own XWayland on `display`, as a crash or the OOM
/// killer would.
fn kill_xwayland(display: u32) {
    let pid = x11::xwayland_pid(display).expect("the XWayland process");
    kill_process(pid, Signal::KILL).expect("killed");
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

    kill_xwayland(display);
    assert_eq!(
        floor.xwayland_said(),
        Err(XwaylandDown::Restarting {
            why: XwaylandExit::Exited,
            after: FIRST_RESTART,
        })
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
