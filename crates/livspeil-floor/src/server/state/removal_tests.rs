// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! What the Floor still keeps of a window whose role was destroyed, read
//! from the state itself: its client is told nothing of it.

use super::output_tests::{Floor, until};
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
