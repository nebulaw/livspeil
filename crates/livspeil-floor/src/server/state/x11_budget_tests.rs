// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! What X11 apps are charged (A77), with a real Xwayland of the test's own:
//! XWayland is one Wayland client for every X11 app, and each app pays for
//! its own windows. Skipped without the Xwayland binary.

use smithay::backend::allocator::{Fourcc, Modifier, dmabuf::DmabufFlags};
use x11rb::connection::Connection as _;

use super::output_tests::{Floor, until, x11_app, x11_window};
use super::xwayland_tests::{kill_xwayland, quick};
use super::*;

/// Pixels a side of [`gpu_buffer`].
const SIDE: i32 = 64;

/// N184 (A77, A93): two X11 apps (two X11 connections) each map a window.
/// Each window's GPU buffers and pictures are charged to its own app: one at
/// its share of a budget leaves the other room for a window.
#[test]
fn n184_each_x11_app_pays_for_its_own_windows() {
    let floor = Floor::start();
    let Some(display) = floor.x11_display() else {
        return;
    };
    let (first, second) = (x11_app(display), x11_app(display));
    x11_window(&first, first.generate_id().expect("id"));
    x11_window(&second, second.generate_id().expect("id"));
    floor.until("both X11 windows open", |state| {
        state.windows.iter().filter(|w| w.mapped).count() == 2
    });

    let (mut payers, shm) = floor.ask(|state| {
        let payers: Vec<Payer> = (0..state.windows.len()).map(|i| state.payer(i)).collect();
        let shm: Vec<Payer> = state.shm.by_payer().into_iter().map(|(p, _)| p).collect();
        (payers, shm)
    });
    let [one, other] = payers[..] else {
        panic!("two windows: {payers:?}");
    };
    assert!(
        matches!((one, other), (Payer::X11 { .. }, Payer::X11 { .. })),
        "an X11 app pays, not XWayland: {payers:?}"
    );
    assert_ne!(one, other, "two apps");
    payers.sort_unstable();
    assert_eq!(shm, payers, "each its own pictures");

    let other_fits = floor.ask(move |state| {
        let share = state.gpu_budget.limit_per_payer();
        let _full = state.gpu_budget.charge(one, share).expect("its share");
        assert!(state.gpu_budget.charge(one, 1).is_err(), "past its share");
        state.gpu_budget.charge(other, share).is_ok()
    });
    assert!(other_fits, "one app at its share stops another");
}

/// N201 (A93): an X11 app at its share of the shared memory maps another
/// window. XWayland, one client for every X11 app, goes on: the window does
/// not open, the app's other one and the other app's stay, and it opens once
/// there is room.
#[test]
fn n201_an_x11_app_past_its_share_ends_no_other() {
    let floor = Floor::start();
    let Some(display) = floor.x11_display() else {
        return;
    };
    let (first, second) = (x11_app(display), x11_app(display));
    x11_window(&first, first.generate_id().expect("id"));
    x11_window(&second, second.generate_id().expect("id"));
    let open = |state: &mut ServerState| state.windows.iter().filter(|w| w.mapped).count();
    floor.until("both X11 windows open", move |state| open(state) == 2);
    let share = floor.ask(|state| {
        let largest = state.shm.by_payer().into_iter().map(|(_, bytes)| bytes);
        let share = largest.max().expect("two pictures");
        state.shm.set_limits(8 * share, share);
        share
    });

    x11_window(&first, first.generate_id().expect("id"));
    floor.until("the third window waits", |state| state.waiting.get() == 1);
    assert_eq!(floor.ask(open), 2);
    let refused = floor.told.try_iter().find_map(|message| match message {
        FromFloor::NoRoom { memory, of_app, .. } => Some((memory, of_app)),
        _ => None,
    });
    assert_eq!(refused, Some((AppMemory::Shared, true)));

    x11_window(&second, second.generate_id().expect("id"));
    floor.ask(move |state| state.shm.set_limits(8 * share, 2 * share));
    floor.until("every window opens", move |state| open(state) == 4);
}

/// N202 (A94): a process pays once, however many connections it opens, X11 or
/// Wayland. (The tests' own process is the Floor's, so the Floor is told that
/// its own is another.)
#[test]
fn n202_a_process_pays_once_for_all_its_connections() {
    let floor = Floor::start();
    let Some(display) = floor.x11_display() else {
        return;
    };
    floor.ask(|state| state.own_process = None);
    let apps = [x11_app(display), x11_app(display)];
    for app in &apps {
        x11_window(app, app.generate_id().expect("id"));
    }
    let mut wayland = [floor.client(), floor.client()];
    for (client, queue) in &mut wayland {
        until(client, queue, |c| c.frames_drawn > 0);
        queue.roundtrip(client).expect("what it drew is sent");
    }
    floor.until("every window opens", |state| {
        state.windows.iter().filter(|w| w.mapped).count() == 4
    });
    let payers = floor.ask(|state| {
        let charged = state.shm.by_payer();
        charged
            .into_iter()
            .map(|(payer, _)| payer)
            .collect::<Vec<_>>()
    });
    let me = Process::new(std::process::id()).map(Payer::Process);
    assert_eq!(payers, Vec::from_iter(me));
}

/// A GPU buffer of `client`, as its driver would make one, of
/// [`SIDE`] by [`SIDE`] pixels.
fn gpu_buffer(state: &ServerState, client: &Client) -> WlBuffer {
    let format = (Fourcc::Argb8888, Modifier::Linear);
    let mut dmabuf = Dmabuf::builder((SIDE, SIDE), format.0, format.1, DmabufFlags::empty());
    let plane = File::open("/dev/null").expect("a file");
    assert!(dmabuf.add_plane(plane.into(), 0, 0, SIDE.unsigned_abs() * 4));
    let dmabuf = dmabuf.build().expect("one plane");
    client
        .create_resource::<WlBuffer, _, ServerState>(&state.dh, 1, dmabuf)
        .expect("a live client")
}

/// N192 (A77): XWayland dies while a GPU buffer of one of its apps is
/// charged and another waits for room. Nothing stays charged, waits, or is
/// kept of either.
#[test]
fn n192_nothing_stays_charged_when_xwayland_dies() {
    let floor = Floor::with_xwayland(quick(6));
    let Some(display) = floor.x11_display() else {
        return;
    };
    let app = x11_app(display);
    x11_window(&app, app.generate_id().expect("id"));
    floor.until("the X11 window opens", |state| {
        state.windows.iter().any(|w| w.mapped)
    });

    let one = usize::try_from(SIDE * SIDE * 4).expect("small");
    let (payer, charged, waiting) = floor.ask(move |state| {
        let side = SIDE.unsigned_abs();
        let layout = (Fourcc::Argb8888 as u32, Modifier::Linear.into());
        state.layouts = HashMap::from([(layout, (1, side, side))]);
        state.gpu_budget.set_limits(2 * one, one);
        let root = state.windows[0].surface.clone().expect("its surface");
        let client = root.client().expect("XWayland");
        for _ in 0..2 {
            let buffer = gpu_buffer(state, &client);
            state.show_root_gpu(0, &root, buffer, None);
        }
        let charged = state.gpu_budget.by_payer();
        (state.payer(0), charged, state.waiting.get())
    });
    assert!(matches!(payer, Payer::X11 { .. }), "an X11 app pays");
    assert_eq!((charged, waiting), (vec![(payer, one)], 1));

    kill_xwayland(display);
    floor.until("its windows go", |state| state.windows.is_empty());
    floor.until("what it was charged comes back", |state| {
        state.gpu_budget.total() == 0
    });
    let (waiting, known) = floor.ask(|state| (state.waiting.get(), state.gpu.len()));
    assert_eq!((waiting, known), (0, 0), "nothing of it is kept");
}
