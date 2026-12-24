// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Which openings of the render node stay open (A96).

use super::*;

/// The render node the fixtures offer as Live's.
const RENDER_DEV: u64 = (226 << 8) | 128;

/// A Floor that offers explicit sync, or `None` (said) without a render node
/// that can.
fn floor(test: &str) -> Option<output_tests::Floor> {
    let floor = output_tests::Floor::start();
    let offered = floor.ask(|state| {
        state.offer_syncobj(RENDER_DEV);
        state.syncobj.is_some()
    });
    if !offered {
        eprintln!("SKIPPING {test}: no explicit sync on render node 226:128");
    }
    offered.then_some(floor)
}

/// Open the render node again, whenever the last time was.
fn reopen(state: &mut ServerState) {
    let syncobj = state.syncobj.as_mut().expect("explicit sync");
    syncobj.due = true;
    syncobj.opened = Instant::now()
        .checked_sub(REOPEN_GAP)
        .expect("a later clock");
    state.reopen_if_due();
}

fn openings(state: &mut ServerState) -> usize {
    state.syncobj.as_mut().expect("explicit sync").openings()
}

/// The opening now, as a release point kept would hold it.
fn keep(state: &ServerState) -> DrmDeviceFd {
    let syncobj = state.syncobj.as_ref().expect("explicit sync");
    syncobj.device.clone()
}

/// N197 (A96): an opening closes with the last that needs it: one old one
/// kept over several reopenings is one more than the one now, not all since.
#[test]
fn n197_only_the_openings_needed_stay_open() {
    let Some(floor) = floor("n197") else {
        return;
    };
    let counts = floor.ask(|state| {
        let old = keep(state);
        (0..5).for_each(|_| reopen(state));
        let kept = openings(state);
        drop(old);
        (kept, openings(state))
    });
    assert_eq!(counts, (2, 1));
}

/// N197: openings kept without end only delay the next one, which comes when
/// one closes.
#[test]
fn n197_openings_are_bounded() {
    let Some(floor) = floor("n197") else {
        return;
    };
    let (most, due, after) = floor.ask(|state| {
        let mut kept = Vec::new();
        for _ in 0..2 * MAX_OPENINGS {
            kept.push(keep(state));
            reopen(state);
        }
        let most = openings(state);
        let due = state.syncobj.as_ref().is_some_and(|s| s.due);
        kept.clear();
        reopen(state);
        (most, due, openings(state))
    });
    assert_eq!((most, due, after), (MAX_OPENINGS, true, 1));
}
