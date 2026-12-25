// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The pace of sizes (`specs/floor.md`, "Sizes"), read from the state itself:
//! what a client is to answer before it is sent the next size.

use super::output_tests::{Floor, until};
use super::*;

/// How window `window` is shown: at `size`, with the keyboard or without.
fn shown(window: WindowId, size: (u32, u32), activated: bool) -> ToFloor {
    ToFloor::Configure {
        window,
        size,
        activated,
        maximized: false,
        tiled: Edges::default(),
        resizing: false,
        fullscreen: false,
    }
}

/// N251 (A107): a message that only says a window lost or got the keyboard
/// asks for no picture, and many apps draw none for it. The size that follows
/// does not wait for an answer to it: a window that gets the keyboard and more
/// room at once (the tile beside it closed) would keep its old picture for
/// 100 ms.
#[test]
fn n251_a_new_size_does_not_wait_for_the_answer_to_a_change_of_state() {
    let floor = Floor::start();
    let (mut client, mut queue) = floor.client();
    until(&mut client, &mut queue, |c| c.frames_drawn > 0);
    let window = floor.ask(|state| state.windows[0].id);
    floor
        .messages
        .send(shown(window, (600, 400), true))
        .expect("sent");
    until(&mut client, &mut queue, |c| {
        c.asked == (Some(600), Some(400))
    });
    client.draw_now(&queue.handle());
    queue.roundtrip(&mut client).expect("roundtrip");
    floor.until("its answer", |state| state.windows[0].configured.is_none());

    // It loses the keyboard: it hears so, acknowledges, and draws nothing.
    let heard = client.history.len();
    floor
        .messages
        .send(shown(window, (600, 400), false))
        .expect("sent");
    until(&mut client, &mut queue, |c| c.history.len() > heard);
    // The size that follows, in the same turn of the loop as the look at it.
    let (waiting, sent) = floor.ask(move |state| {
        state.configure(
            window,
            (700, 500),
            (true, false, false, false),
            Edges::default(),
        );
        let w = &state.windows[0];
        (w.waiting, w.sent_size)
    });
    assert!(!waiting, "it does not wait");
    assert_eq!(sent, Some((700, 500)));
    until(&mut client, &mut queue, |c| {
        c.asked == (Some(700), Some(500))
    });

    // A size is still answered before the next one goes (N43).
    let (waiting, sent) = floor.ask(move |state| {
        state.configure(
            window,
            (710, 510),
            (true, false, false, false),
            Edges::default(),
        );
        let w = &state.windows[0];
        (w.waiting, w.sent_size)
    });
    assert!(waiting, "the last size is not answered");
    assert_eq!(sent, Some((700, 500)));
    // Nor does a change of state on the way end that wait.
    let waiting = floor.ask(move |state| {
        state.configure(
            window,
            (710, 510),
            (false, false, false, false),
            Edges::default(),
        );
        state.windows[0].waiting
    });
    assert!(waiting, "it still waits for the answer to 700");
}
