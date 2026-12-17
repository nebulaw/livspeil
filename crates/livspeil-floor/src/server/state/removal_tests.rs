// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! What the Floor still keeps of a window whose role was destroyed, read
//! from the state itself: its client is told nothing of it.

use x11rb::connection::Connection as _;
use x11rb::protocol::xproto::{ConnectionExt as _, EventMask, UnmapNotifyEvent};
use x11rb::rust_connection::RustConnection;

use super::output_tests::{Floor, until, x11_window};
use super::*;
use crate::testclient::{
    ClientConfig, LayerClientConfig, LayerTestClient, PresentationFeedback, TestClient,
};

/// Every record kept by window: its frames' callbacks, its tree's shape and
/// its place among the pending and the refreshed.
fn kept(state: &mut ServerState) -> usize {
    state.windows.len()
        + state.surface_frame_callbacks.len()
        + state.surface_tree_signatures.len()
        + state.pending_surface_frames.len()
        + state.presentation_callbacks.len()
        + state.refreshed_since_tick.len()
}

/// N152 (A69): a toplevel's role is destroyed while Live has its frame, whose
/// callback no refresh answered and whose presentation feedback waits; its
/// surface stays.
#[test]
fn n152_a_toplevel_without_its_role_leaves_nothing_behind() {
    let floor = Floor::start();
    let cfg = ClientConfig {
        decorations: false,
        ..ClientConfig::default()
    };
    let (mut client, mut queue) = TestClient::new(&floor.connect(), cfg).expect("client");
    until(&mut client, &mut queue, |c| c.frames_drawn > 0);
    assert!(client.request_presentation_feedback(&queue.handle()));
    client.draw_now(&queue.handle());
    queue.roundtrip(&mut client).expect("roundtrip");
    // Live gives the first frame back, and is sent the second.
    let first = floor.frame();
    floor.messages.send(first).expect("sent");
    floor.until("its second frame", |state| {
        state.surface_frame_callbacks.len() == 2 && state.presentation_callbacks.len() == 1
    });
    client.drop_role();
    until(&mut client, &mut queue, |c| {
        !c.presentation_feedbacks.is_empty()
    });
    assert_eq!(
        client.presentation_feedbacks,
        [PresentationFeedback::Discarded]
    );
    assert_eq!(floor.ask(kept), 0);
}

/// N152: the same for a layer surface.
#[test]
fn n152_a_layer_surface_without_its_role_leaves_nothing_behind() {
    let floor = Floor::start();
    let (mut client, mut queue) =
        LayerTestClient::new(&floor.connect(), LayerClientConfig::default()).expect("layer client");
    until(&mut client, &mut queue, |c| !c.outputs_told.is_empty());
    client.drop_role();
    queue.roundtrip(&mut client).expect("roundtrip");
    assert_eq!(floor.ask(kept), 0);
}

/// Wait until `count` windows of the Floor's are open.
fn until_open(floor: &Floor, count: usize) {
    floor.until("the windows open", move |state| {
        state.windows.iter().filter(|w| w.mapped).count() == count
    });
}

/// The windows Live was told opened and closed since the last time.
fn opened_and_closed(floor: &Floor) -> (Vec<WindowId>, Vec<WindowId>) {
    let (mut opened, mut closed) = (Vec::new(), Vec::new());
    for told in floor.told.try_iter() {
        match told {
            FromFloor::Opened { window, .. } => opened.push(window),
            FromFloor::Closed(window) => closed.push(window),
            _ => {}
        }
    }
    (opened, closed)
}

/// How an X11 app takes its window away.
#[derive(Clone, Copy, Debug)]
enum Ending {
    Destroyed,
    Unmapped,
    /// Unmapped as ICCCM has it, with a second, synthetic notice.
    Withdrawn,
}

fn take_away(conn: &RustConnection, window: u32, ending: Ending) {
    let root = conn.setup().roots[0].root;
    if !matches!(ending, Ending::Destroyed) {
        conn.unmap_window(window).expect("unmap");
    }
    if matches!(ending, Ending::Withdrawn) {
        let notice = UnmapNotifyEvent {
            response_type: x11rb::protocol::xproto::UNMAP_NOTIFY_EVENT,
            sequence: 0,
            event: root,
            window,
            from_configure: false,
        };
        let mask = EventMask::SUBSTRUCTURE_NOTIFY | EventMask::SUBSTRUCTURE_REDIRECT;
        conn.send_event(false, root, mask, notice).expect("notice");
    }
}

/// N160 (A46): an X11 window leaves once and leaves nothing, however its
/// app takes it away, and a new window that gets its X11 id in the same
/// breath is a window of its own.
#[test]
fn n160_an_x11_window_leaves_once_and_its_id_is_free_again() {
    let floor = Floor::start();
    let Some(conn) = floor.x11() else {
        return;
    };
    let window = conn.generate_id().expect("id");
    x11_window(&conn, window);
    until_open(&floor, 1);
    let (mut last, _) = opened_and_closed(&floor);
    for ending in [Ending::Destroyed, Ending::Unmapped, Ending::Withdrawn] {
        take_away(&conn, window, ending);
        conn.destroy_window(window).expect("destroy");
        x11_window(&conn, window);
        let old = last[0];
        floor.until("the new window opens", move |state| {
            state.windows.iter().any(|w| w.mapped && w.id != old)
        });
        let (opened, closed) = opened_and_closed(&floor);
        assert_eq!(closed, last, "{ending:?}: closed once");
        assert_eq!(opened.len(), 1, "{ending:?}: one window opened");
        assert_eq!(floor.ask(|state| state.windows.len()), 1, "{ending:?}");
        last = opened;
    }
    // Hidden, shown again and hidden: one window all along, until destroyed.
    take_away(&conn, window, Ending::Withdrawn);
    conn.flush().expect("flush");
    until_open(&floor, 0);
    conn.map_window(window).expect("map");
    conn.flush().expect("flush");
    until_open(&floor, 1);
    take_away(&conn, window, Ending::Unmapped);
    conn.flush().expect("flush");
    until_open(&floor, 0);
    assert_eq!(
        opened_and_closed(&floor),
        (last.clone(), [last[0], last[0]].to_vec())
    );
    conn.destroy_window(window).expect("destroy");
    conn.flush().expect("flush");
    floor.until("it is gone", |state| state.windows.is_empty());
    assert_eq!(opened_and_closed(&floor).1, [], "closed already");
}

/// N160: an X11 window with the keyboard is destroyed while Live has its
/// picture. The keyboard is nobody's, and once the picture is back nothing
/// is kept or charged.
#[test]
fn n160_a_destroyed_x11_window_leaves_no_focus_and_no_charge() {
    let floor = Floor::start();
    let Some(conn) = floor.x11() else {
        return;
    };
    let window = conn.generate_id().expect("id");
    x11_window(&conn, window);
    let frame = floor.frame();
    let id = floor.ask(|state| state.windows[0].id);
    let focus = ToFloor::KeyboardFocus {
        window: id,
        focused: true,
    };
    floor.messages.send(focus).expect("sent");
    floor.until("it has the keyboard", |state| {
        state
            .seat
            .get_keyboard()
            .is_some_and(|keyboard| keyboard.current_focus().is_some())
    });
    conn.destroy_window(window).expect("destroy");
    conn.flush().expect("flush");
    floor.until("it is gone", |state| state.windows.is_empty());
    let focus = floor.ask(|state| {
        let held = state.seat.get_keyboard().and_then(|k| k.current_focus());
        (state.desired_keyboard_focus, held.is_some())
    });
    assert_eq!(focus, (None, false), "the keyboard stayed with it");
    floor.messages.send(frame).expect("sent");
    floor.until("its picture is back", |state| state.lendings.len() == 0);
    let left = floor.ask(|state| (kept(state), state.shm.total(), state.gpu_budget.total()));
    assert_eq!(left, (0, 0, 0));
}
