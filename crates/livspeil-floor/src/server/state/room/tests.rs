// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! When Live is told of buffers there is no room for (A77): the rule alone,
//! then with real clients, the time between messages made to pass.

use std::os::fd::AsFd;

use smithay::reexports::rustix::fs::{MemfdFlags, ftruncate, memfd_create};
use wayland_client::{EventQueue, protocol::wl_buffer::WlBuffer};

use super::super::output_tests::{Floor, until};
use super::*;
use crate::server::DmabufLayout;
use crate::testclient::{ClientConfig, TestClient};

/// `payer`'s own share of the graphics memory.
const fn share(payer: Payer) -> Full {
    Full {
        memory: AppMemory::Graphics,
        share_of: Some(payer),
    }
}

const TOTAL: Full = Full {
    memory: AppMemory::Graphics,
    share_of: None,
};
const ONE: Full = share(Payer::Connection(ClientKey(1)));
const OTHER: Full = share(Payer::Connection(ClientKey(2)));

/// N187 (A77): a full total is one episode, whichever apps are refused,
/// however long it goes on.
#[test]
fn n187_a_full_total_is_one_episode_for_all_apps() {
    let mut episodes = Episodes::default();
    let start = Instant::now();
    let told: Vec<u32> = (0..60)
        .filter(|&n| {
            let app = Payer::Connection(ClientKey(u64::from(n)));
            let full = Full::of(AppMemory::Graphics, app, NoRoom::Total);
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
            let app = share(Payer::Connection(ClientKey(u64::from(n))));
            episodes.refused(app, start + second * n, nobody)
        })
        .collect();
    assert_eq!(told, [0, 10, 20, 30, 40, 50]);

    let now = start + second * 55;
    assert!(!episodes.refused(TOTAL, now, nobody), "too soon");
    let now = start + second * 61;
    assert!(episodes.refused(TOTAL, now, nobody), "it goes on");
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

/// Bytes of the picture of a window of `size`.
fn picture_bytes(size: (u32, u32)) -> usize {
    (size.0 * size.1 * 4) as usize
}

/// Live as it draws each frame at once, shows it and gives it back. Returns the sizes of
/// the root pictures it got, and the memory of the refusals it was told.
fn live(floor: &Floor) -> (Vec<(u32, u32)>, Vec<AppMemory>) {
    let (mut sizes, mut refused) = (Vec::new(), Vec::new());
    for message in floor.told.try_iter() {
        match message {
            FromFloor::Frame { window, frame } => {
                sizes.extend(frame.parts.iter().filter_map(|part| match &part.content {
                    SurfaceContent::Picture(picture) => Some((picture.width, picture.height)),
                    _ => None,
                }));
                let back = ToFloor::SurfaceFrameDone { window, frame };
                floor.messages.send(back).expect("sent");
                let windows = vec![window];
                let refreshed = ToFloor::Refreshed { windows };
                floor.messages.send(refreshed).expect("sent");
            }
            FromFloor::NoRoom { memory, .. } => refused.push(memory),
            _ => {}
        }
    }
    (sizes, refused)
}

/// A shared-memory buffer of `app`, every byte `grey`.
fn shared_buffer(app: &App, size: (u32, u32), grey: u8) -> WlBuffer {
    use std::io::Write as _;
    let file = memfd_create("pool", MemfdFlags::CLOEXEC).expect("a file");
    let mut file = std::fs::File::from(file);
    file.write_all(&vec![grey; picture_bytes(size)])
        .expect("drawn");
    let (w, h) = (size.0.cast_signed(), size.1.cast_signed());
    let (client, queue) = app;
    client.raw_buffer(&queue.handle(), &file, w * h * 4, w, h, w * 4)
}

/// `app` draws its window at `size`, in shared memory, and destroys the
/// buffer if it is not to `keep` it, as a client may once it is committed.
fn paint(app: &mut App, size: (u32, u32), keep: bool) -> WlBuffer {
    let buffer = shared_buffer(app, size, 90);
    let (client, queue) = app;
    let qh = queue.handle();
    let (w, h) = (size.0.cast_signed(), size.1.cast_signed());
    let surface = client.window_surface();
    surface.frame(&qh, surface.clone());
    client.attach(&buffer, w, h);
    if !keep {
        buffer.destroy();
    }
    queue.roundtrip(client).expect("the client is not ended");
    buffer
}

/// Whether `buffer` went back to `app`.
fn has_back(app: &App, buffer: &WlBuffer) -> bool {
    app.0.released.contains(&wayland_client::Proxy::id(buffer))
}

/// Turns of the server and of `app`, Live giving every frame back, until
/// `done`; what [`live`] saw.
fn go_on_until(
    floor: &Floor,
    app: &mut App,
    done: impl Fn(&App, &[(u32, u32)]) -> bool,
) -> (Vec<(u32, u32)>, Vec<AppMemory>) {
    let deadline = Instant::now() + Duration::from_secs(5);
    let (mut sizes, mut refused) = (Vec::new(), Vec::new());
    while !done(app, &sizes) {
        assert!(Instant::now() < deadline, "never came; sent {sizes:?}");
        let (more, told) = live(floor);
        sizes.extend(more);
        refused.extend(told);
        app.1
            .roundtrip(&mut app.0)
            .expect("the client is not ended");
        floor.ask(|_| ());
    }
    (sizes, refused)
}

const SMALL: (u32, u32) = (200, 100);
const LARGE: (u32, u32) = (200, 101);

/// A Floor with room for the picture of one [`SMALL`] window an app, and an
/// app that has it.
fn small_window() -> (Floor, App) {
    let floor = Floor::start();
    let mut app = open_app_of(&floor);
    go_on_until(&floor, &mut app, |_, sizes| !sizes.is_empty());
    paint(&mut app, SMALL, true);
    go_on_until(&floor, &mut app, |_, sizes| sizes.contains(&SMALL));
    floor.until("Live gave it back", |state| state.lendings.len() == 0);
    let one = picture_bytes(SMALL);
    floor.ask(move |state| state.shm.set_limits(2 * one, one));
    (floor, app)
}

/// An app that draws in shared memory.
fn open_app_of(floor: &Floor) -> App {
    let (mut client, mut queue) = floor.client();
    until(&mut client, &mut queue, |c| c.frames_drawn > 0);
    (client, queue)
}

fn waiting(floor: &Floor) -> usize {
    floor.ask(|state| state.waiting.get())
}

/// N200 (A93): a shared-memory buffer whose picture does not fit ends nobody:
/// the window keeps the picture it had, Live is told, the app is still told
/// when to draw, and the buffer shows once there is room, then goes back.
#[test]
fn n200_a_picture_without_room_waits_and_shows_once_there_is() {
    let (floor, mut app) = small_window();
    let done = app.0.frames_done;
    let buffer = paint(&mut app, LARGE, true);
    let (sizes, refused) = go_on_until(&floor, &mut app, |app, _| app.0.frames_done > done);
    assert_eq!((sizes, refused), (vec![], vec![AppMemory::Shared]));
    assert!(!has_back(&app, &buffer), "it waits");
    assert_eq!(waiting(&floor), 1);
    let kept = floor.ask(|state| {
        let picture = state.windows[0].content.picture.as_ref();
        picture.map(|kept| (kept.picture.width, kept.picture.height))
    });
    assert_eq!(kept, Some(SMALL));

    let room = picture_bytes(LARGE);
    floor.ask(move |state| state.shm.set_limits(2 * room, room));
    go_on_until(&floor, &mut app, |app, sizes| {
        sizes.contains(&LARGE) && has_back(app, &buffer)
    });
    assert_eq!(waiting(&floor), 0);
}

/// N200: the picture a window has makes room for its next one, and a buffer
/// that fits takes the place of one that waits, which goes back.
#[test]
fn n200_a_window_draws_on_in_its_own_room() {
    let (floor, mut app) = small_window();
    let turned = (SMALL.1, SMALL.0);
    paint(&mut app, turned, true);
    let (_, refused) = go_on_until(&floor, &mut app, |_, sizes| sizes.contains(&turned));
    assert_eq!(refused, [], "as large as the one it replaces");

    let late = paint(&mut app, LARGE, true);
    go_on_until(&floor, &mut app, |_, _| waiting(&floor) == 1);
    let fits = paint(&mut app, SMALL, true);
    go_on_until(&floor, &mut app, |app, sizes| {
        sizes.contains(&SMALL) && has_back(app, &late) && has_back(app, &fits)
    });
    assert_eq!(waiting(&floor), 0);
}

/// N200: a buffer destroyed while it waits still shows: a client need not
/// keep one it committed.
#[test]
fn n200_a_buffer_destroyed_while_it_waits_still_shows() {
    let (floor, mut app) = small_window();
    paint(&mut app, LARGE, false);
    go_on_until(&floor, &mut app, |_, _| waiting(&floor) == 1);
    let room = picture_bytes(LARGE);
    floor.ask(move |state| state.shm.set_limits(2 * room, room));
    go_on_until(&floor, &mut app, |_, sizes| sizes.contains(&LARGE));
}

/// N200: a child surface's picture waits, and shows, as a window's does.
#[test]
fn n200_a_childs_picture_without_room_waits_too() {
    let (floor, mut app) = small_window();
    let qh = app.1.handle();
    let child = app.0.create_subsurface(&qh, (0, 0)).expect("subsurface");
    app.0.draw_subsurface(&child, &qh, (20, 20), 90);
    go_on_until(&floor, &mut app, |_, _| waiting(&floor) == 1);
    let room = picture_bytes(LARGE);
    floor.ask(move |state| state.shm.set_limits(2 * room, 2 * room));
    go_on_until(&floor, &mut app, |_, sizes| sizes.contains(&(20, 20)));
    assert_eq!(waiting(&floor), 0);
}

/// N207 (A93): a GPU buffer is refused, then the app draws in shared memory,
/// with damage to what it drew last: the picture is read whole, as the one kept
/// is older than that.
#[test]
fn n207_a_picture_after_a_refused_gpu_buffer_is_read_whole() {
    let floor = floor_with_little_memory();
    let mut app = open_app(&floor, "app");
    let size = (SIDE.unsigned_abs(), SIDE.unsigned_abs());
    paint(&mut app, size, true);
    go_on_until(&floor, &mut app, |_, sizes| sizes.contains(&size));
    floor.ask(|state| state.gpu_budget.set_limits(0, 0));
    commit(&mut app);
    go_on_until(&floor, &mut app, |_, _| waiting(&floor) == 1);

    let buffer = shared_buffer(&app, size, 7);
    let surface = app.0.window_surface();
    surface.attach(Some(&buffer), 0, 0);
    surface.damage_buffer(0, 0, 1, 1);
    surface.commit();
    go_on_until(&floor, &mut app, |app, _| has_back(app, &buffer));
    let lent = |floor: &Floor| floor.ask(|state| state.lendings.len());
    go_on_until(&floor, &mut app, |_, _| lent(&floor) == 0);
    let grey = floor.ask(|state| {
        let picture = state.windows[0].content.picture.as_ref();
        picture.map(|kept| kept.picture.pixels.iter().all(|&byte| byte == 7))
    });
    assert_eq!(grey, Some(true), "old pixels are left");
}

/// N208 (A93): one buffer committed on two surfaces, read for one while it
/// waits for room on the other, goes back once: after both.
#[test]
fn n208_a_buffer_waiting_on_one_surface_does_not_go_back_after_another() {
    let (floor, mut app) = small_window();
    let qh = app.1.handle();
    let child = app.0.create_subsurface(&qh, (0, 0)).expect("subsurface");
    let buffer = shared_buffer(&app, SMALL, 90);
    let size = (SMALL.0.cast_signed(), SMALL.1.cast_signed());
    app.0.attach_to(&child, &buffer, size.0, size.1);
    go_on_until(&floor, &mut app, |_, _| waiting(&floor) == 1);
    app.0.attach(&buffer, size.0, size.1);
    go_on_until(&floor, &mut app, |_, sizes| sizes.contains(&SMALL));
    assert!(!has_back(&app, &buffer), "the child is still to show it");
    let room = picture_bytes(SMALL);
    floor.ask(move |state| state.shm.set_limits(4 * room, 4 * room));
    go_on_until(&floor, &mut app, |app, _| has_back(app, &buffer));
    let id = wayland_client::Proxy::id(&buffer);
    let times = app.0.released.iter().filter(|&back| *back == id).count();
    assert_eq!((times, waiting(&floor)), (1, 0));
}
