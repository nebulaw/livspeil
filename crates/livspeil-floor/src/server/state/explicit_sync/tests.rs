// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Which openings of the render node stay open (A96).

use std::os::fd::AsFd;

use smithay::reexports::drm::control::Device as _;
use wayland_client::{EventQueue, Proxy as _};

use super::output_tests::until;
use super::*;
use crate::server::DmabufLayout;
use crate::testclient::TestClient;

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

/// Pixels a side of the buffers here, and their bytes.
const SIDE: i32 = 16;
const BYTES: u64 = 16 * 16 * 4;
const ARGB: u32 = 0x3432_5241;

/// An app with explicit sync on a synchronized subsurface: commits of it are
/// kept until its window commits.
struct Synced {
    client: TestClient,
    queue: EventQueue<TestClient>,
    child: wayland_client::protocol::wl_surface::WlSurface,
}

impl Synced {
    fn new(floor: &output_tests::Floor) -> Self {
        floor.ask(|state| {
            let layout = DmabufLayout {
                format: ARGB,
                modifier: 0,
                plane_count: 1,
                max_width: 64,
                max_height: 64,
            };
            state.offer_dmabuf(RENDER_DEV, vec![layout], None);
        });
        let (mut client, mut queue) = floor.client();
        until(&mut client, &mut queue, |c| {
            c.frames_drawn > 0 && c.syncobj.is_some() && c.dmabuf.is_some()
        });
        let qh = queue.handle();
        let child = client
            .create_synchronized_subsurface(&qh, (0, 0))
            .expect("subsurface");
        // Its second object: the first is destroyed unused.
        let manager = client.syncobj.clone().expect("explicit sync");
        manager.get_surface(&child, &qh, ()).destroy();
        Self {
            client,
            queue,
            child,
        }
    }

    /// Commit `count` buffers on the child, each with points of a timeline of
    /// its own that is destroyed at once; the acquire points have come.
    fn commit(&mut self, count: usize, device: &DrmDeviceFd) {
        let qh = self.queue.handle();
        let manager = self.client.syncobj.clone().expect("explicit sync");
        let synced = manager.get_surface(&self.child, &qh, ());
        for _ in 0..count {
            let syncobj = device.create_syncobj(false).expect("syncobj");
            device
                .syncobj_timeline_signal(&[syncobj], &[1])
                .expect("signal");
            let fd = device.syncobj_to_fd(syncobj, false).expect("its file");
            let timeline = manager.import_timeline(fd.as_fd(), &qh, ());
            synced.set_acquire_point(&timeline, 0, 1);
            synced.set_release_point(&timeline, 0, 2);
            let plane = tempfile_of(BYTES);
            let stride = SIDE.unsigned_abs() * 4;
            let buffer = self
                .client
                .dmabuf_buffer(&qh, plane.as_fd(), SIDE, SIDE, stride, ARGB, 0)
                .expect("dmabuf buffer");
            self.client.attach_to(&self.child, &buffer, SIDE, SIDE);
            timeline.destroy();
            buffer.destroy();
        }
        self.queue.roundtrip(&mut self.client).expect("allowed");
    }
}

fn tempfile_of(bytes: u64) -> std::os::fd::OwnedFd {
    use smithay::reexports::rustix::fs::{MemfdFlags, ftruncate, memfd_create};
    let file = memfd_create("plane", MemfdFlags::CLOEXEC).expect("a file");
    ftruncate(&file, bytes).expect("its size");
    file
}

/// The release points of commits not applied yet.
fn kept(state: &mut ServerState) -> usize {
    let syncobj = state.syncobj.as_ref().expect("explicit sync");
    syncobj.releases.values().map(BTreeMap::len).sum()
}

/// N205 (A94): a surface's second explicit sync object, which Smithay does not
/// note, counts its files as the first does: each commit kept holds its
/// timeline's, also once the client destroyed the timeline.
#[test]
fn n205_a_second_sync_object_has_its_files_counted() {
    let Some(floor) = floor("n205") else {
        return;
    };
    let device = floor.ask(|state| keep(state));
    let mut app = Synced::new(&floor);
    let files = |floor: &output_tests::Floor| floor.ask(|state| state.files.all_held());
    let before = files(&floor);
    app.commit(5, &device);
    assert_eq!(floor.ask(kept), 5, "their parent did not commit");
    // Two each: the plane, which the commit keeps too, and the timeline.
    let held = files(&floor) - before;
    assert!(held >= 5, "{held} files counted of 5 timelines");
    app.client.commit_surface_state();
    app.queue.roundtrip(&mut app.client).expect("applied");
    floor.until("only the last is kept", |state| kept(state) == 0);
}

/// N206 (A95): commits not applied go with their surface, whatever still has a
/// handle of it (an activation token, the focus).
#[test]
fn n206_commits_of_a_destroyed_surface_keep_no_opening() {
    let Some(floor) = floor("n206") else {
        return;
    };
    let device = floor.ask(|state| keep(state));
    let mut app = Synced::new(&floor);
    app.commit(3, &device);
    let id = app.child.id().protocol_id();
    let handle = floor.ask(move |state| {
        let mut surfaces = state.surfaces.values();
        surfaces.find(|s| s.id().protocol_id() == id).cloned()
    });
    assert!(handle.is_some(), "a handle of the child");
    drop(device);
    app.client.destroy_subsurface(&app.child);
    app.queue.roundtrip(&mut app.client).expect("destroyed");
    let left = floor.ask(|state| {
        reopen(state);
        (kept(state), openings(state))
    });
    assert_eq!(left, (0, 1));
    drop(handle);
}
