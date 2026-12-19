// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! When Live is told of buffers there is no room for (A77): the rule alone,
//! then with real clients, the time between messages made to pass.

use std::os::fd::AsFd;

use smithay::reexports::rustix::fs::{MemfdFlags, ftruncate, memfd_create};
use wayland_client::EventQueue;

use super::super::output_tests::{Floor, until};
use super::*;
use crate::server::DmabufLayout;
use crate::testclient::{ClientConfig, TestClient};

const ONE: Full = Full::Share(Payer::Client(ClientKey(1)));
const OTHER: Full = Full::Share(Payer::Client(ClientKey(2)));

/// N187 (A77): a full total is one episode, whichever apps are refused,
/// however long it goes on.
#[test]
fn n187_a_full_total_is_one_episode_for_all_apps() {
    let mut episodes = Episodes::default();
    let start = Instant::now();
    let told: Vec<u32> = (0..60)
        .filter(|&n| {
            let app = Payer::Client(ClientKey(u64::from(n)));
            let full = Full::of(app, NoRoom::Total);
            episodes.refused(full, start + QUIET / 2 * n, HashSet::new)
        })
        .collect();
    assert_eq!(told, [0]);
}

/// N187 (A77): an episode is a limit's, goes on while buffers are
/// refused at it or wait for it, and ends after a quiet time.
#[test]
fn n187_refusals_at_one_limit_are_one_episode_until_it_is_quiet() {
    let nobody = HashSet::new;
    let mut episodes = Episodes::default();
    let start = Instant::now();
    assert!(episodes.refused(ONE, start, nobody), "the first");
    let mut now = start;
    for _ in 0..100 {
        now += QUIET / 2;
        assert!(!episodes.refused(ONE, now, nobody), "it goes on");
    }
    assert!(episodes.refused(OTHER, now, nobody), "another app's own");

    // It waits, idle, for far longer than the quiet time, also while
    // another app's refusal tidies the list.
    now += QUIET * 100;
    let one_waits = || HashSet::from([ONE]);
    assert!(episodes.refused(OTHER, now, one_waits), "over for this one");
    now += BETWEEN_MESSAGES;
    assert!(!episodes.refused(ONE, now, one_waits), "still the same");

    // Shown late: the quiet time counts from then.
    now += QUIET * 100;
    episodes.stopped_waiting(ONE, now);
    assert!(!episodes.refused(ONE, now + QUIET / 2, nobody));
    now += QUIET * 2;
    assert!(episodes.refused(ONE, now, nobody), "a new episode");
    assert_eq!(episodes.last.len(), 1, "the quiet ones are forgotten");
}

/// N187: two messages are never closer than [`BETWEEN_MESSAGES`],
/// whoever is refused, and what came too soon is told later if it goes
/// on.
#[test]
fn n187_new_apps_do_not_make_messages_closer() {
    let nobody = HashSet::new;
    let mut episodes = Episodes::default();
    let start = Instant::now();
    let second = Duration::from_secs(1);
    let told: Vec<u32> = (0..60)
        .filter(|&n| {
            let app = Full::Share(Payer::Client(ClientKey(u64::from(n))));
            episodes.refused(app, start + second * n, nobody)
        })
        .collect();
    assert_eq!(told, [0, 10, 20, 30, 40, 50]);

    let now = start + second * 55;
    assert!(!episodes.refused(Full::Total, now, nobody), "too soon");
    let now = start + second * 61;
    assert!(episodes.refused(Full::Total, now, nobody), "it goes on");
}

/// Pixels a side of a test buffer, and its bytes: one app's share, and half
/// of the total, of [`floor_with_little_memory`].
const SIDE: i32 = 64;
const BYTES: u64 = 64 * 64 * 4;

type App = (TestClient, EventQueue<TestClient>);

/// A Floor whose Live's GPU has room for two buffers, one of each app.
fn floor_with_little_memory() -> Floor {
    const RENDER_DEV: u64 = (226 << 8) | 128;
    let floor = Floor::start();
    floor.ask(|state| {
        let layout = DmabufLayout {
            format: ARGB,
            modifier: 0,
            plane_count: 1,
            max_width: SIDE.unsigned_abs(),
            max_height: SIDE.unsigned_abs(),
        };
        state.offer_dmabuf(RENDER_DEV, vec![layout], Some(4 * BYTES));
    });
    floor
}

/// DRM `ARGB8888`.
const ARGB: u32 = 0x3432_5241;

/// An app whose window, titled `title`, is open.
fn open_app(floor: &Floor, title: &str) -> App {
    let config = ClientConfig {
        title: title.to_owned(),
        ..ClientConfig::default()
    };
    let (mut client, mut queue) = TestClient::new(&floor.connect(), config).expect("client");
    until(&mut client, &mut queue, |c| {
        c.frames_drawn > 0 && c.dmabuf.is_some()
    });
    (client, queue)
}

/// `app` commits a new GPU buffer to its window.
fn commit(app: &mut App) {
    let (client, queue) = app;
    let plane = memfd_create("plane", MemfdFlags::CLOEXEC).expect("a file");
    ftruncate(&plane, BYTES).expect("its size");
    let stride = SIDE.unsigned_abs() * 4;
    client
        .attach_dmabuf(&queue.handle(), plane.as_fd(), SIDE, SIDE, stride, ARGB, 0)
        .expect("dmabuf buffer");
    queue.roundtrip(client).expect("roundtrip");
}

/// `app`'s window closes; it keeps its buffers.
fn close(app: &mut App) {
    app.0.unmap();
    app.1.roundtrip(&mut app.0).expect("roundtrip");
}

/// The refresh tick of the server; with `later`, after the time between two
/// messages has passed.
fn tick(floor: &Floor, later: bool) {
    floor.ask(move |state| {
        if later && let Some(told) = &mut state.refusals.told {
            *told = told.checked_sub(BETWEEN_MESSAGES).expect("a later clock");
        }
        state.refresh_tick();
    });
}

/// The windows Live was told of since the last call, and whether the app's
/// own share was full.
fn told(floor: &Floor) -> Vec<(String, bool)> {
    let messages = floor.told.try_iter();
    messages
        .filter_map(|message| match message {
            FromFloor::NoRoom { title, of_app, .. } => Some((title, of_app)),
            _ => None,
        })
        .collect()
}

/// N193 (A77): the total is full, an app waits and Live knows; another
/// app's window cannot open either. Live is told of it, once, when the
/// last message is long enough ago, however long the first app waits; and
/// not of a refused window that is open, which shows its last picture.
#[test]
fn n193_a_window_that_cannot_open_while_another_waits_is_told() {
    let floor = floor_with_little_memory();
    let mut full = [open_app(&floor, "one"), open_app(&floor, "two")];
    full.iter_mut().for_each(commit);
    let mut first = open_app(&floor, "first");
    close(&mut first);
    commit(&mut first);
    assert_eq!(told(&floor), [("first".to_owned(), false)]);

    commit(&mut full[0]);
    let mut second = open_app(&floor, "second");
    close(&mut second);
    commit(&mut second);
    tick(&floor, false);
    assert_eq!(told(&floor), [], "too soon");
    tick(&floor, true);
    assert_eq!(told(&floor), [("second".to_owned(), false)]);
    commit(&mut second);
    for _ in 0..3 {
        tick(&floor, true);
    }
    assert_eq!(told(&floor), [], "each once");
}

/// N193: an app whose window cannot open as its own share is full, refused
/// too soon after another app's message, is told after it.
#[test]
fn n193_a_share_refused_too_soon_after_a_message_is_told_later() {
    let floor = floor_with_little_memory();
    let mut first = open_app(&floor, "first");
    commit(&mut first);
    commit(&mut first);
    assert_eq!(told(&floor), [("first".to_owned(), true)]);

    let mut second = open_app(&floor, "second");
    commit(&mut second);
    close(&mut second);
    commit(&mut second);
    tick(&floor, false);
    assert_eq!(told(&floor), [], "too soon");
    tick(&floor, true);
    assert_eq!(told(&floor), [("second".to_owned(), true)]);
    tick(&floor, true);
    assert_eq!(told(&floor), [], "once");
}
