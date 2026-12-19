// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! What X11 apps are charged (A77), with a real Xwayland of the test's own:
//! XWayland is one Wayland client for every X11 app, and each app pays for
//! its own windows. Skipped without the Xwayland binary.

use x11rb::connection::Connection as _;

use super::output_tests::{Floor, x11_app, x11_window};
use super::*;

/// N184 (A77): two X11 apps (two X11 connections) each map a window. Each
/// window's GPU buffers are charged to its own app: one at its share of the
/// budget leaves the other room for a window. The pictures are XWayland's,
/// so X11 apps cannot take Wayland apps' shared memory between them.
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

    let (payers, shm) = floor.ask(|state| {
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
    assert_eq!(one.client(), other.client(), "one XWayland");
    assert_ne!(one, other, "two apps");
    assert_eq!(shm, [Payer::Client(one.client())], "one client's pictures");

    let other_fits = floor.ask(move |state| {
        let share = state.gpu_budget.limit_per_payer();
        let _full = state.gpu_budget.charge(one, share).expect("its share");
        assert!(state.gpu_budget.charge(one, 1).is_none(), "past its share");
        state.gpu_budget.charge(other, share).is_some()
    });
    assert!(other_fits, "one app at its share stops another");
}
