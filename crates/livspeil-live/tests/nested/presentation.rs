// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! `wp_presentation` feedback across the host boundary (A56): a real Floor,
//! a real client, and Live's picture store in between. The generation Live
//! reports is read from what the Floor queued at commit, never written by
//! the test. Case ids are those of `docs/test-plan.md`, section N.

use super::*;
use livspeil_floor::testclient::PresentationFeedback;

/// What a refresh showing `window` reports, read from Live's store.
fn visible_scene(window: WindowId) -> livspeil_ui_core::Scene {
    let run = livspeil_ui_core::SurfaceRun {
        element: livspeil_ui_core::ElementId(1),
        rect: livspeil_ui_layout::Rect::new(0.0, 0.0, 480.0, 300.0),
        radii: livspeil_ui_layout::Corners::all(0.0),
        surface: livspeil_ui_core::SurfaceId(window.0),
        placeholder: livspeil_ui_theme::Color::srgb(0.0, 0.0, 0.0, 1.0),
    };
    livspeil_ui_core::Scene {
        commands: vec![livspeil_ui_core::PaintCmd::Surface(run)],
    }
}

/// Show client `i`'s pictures until it has nothing left to draw by itself.
/// Opening a window costs two commits: the client's first picture, and its
/// redraw for the configure that follows (activated, at its size), which it
/// makes once a refresh answers the first. Only when both were shown and
/// given back is the next picture in the store the one a test commits.
fn settle(fx: &mut Fx, i: usize, window: WindowId) {
    let mut shown = 0;
    fx.until("the opening pictures are shown", |fx| {
        shown += u32::from(fx.nested.store().borrow_mut().show_pending(window));
        fx.client(i).frames_drawn >= 2 && shown >= fx.client(i).frames_drawn
    });
    fx.step();
}

/// Two commits, each shown by its own refresh: the generation Live reads
/// back from its store is the one the Floor queued at that commit, so each
/// refresh completes exactly its own commit's feedback on the wire.
#[test]
fn n120_feedback_follows_the_generation_the_floor_queued_at_commit() {
    let mut fx = fx_presentation();
    let i = fx.open("one");
    let window = WindowId(1);
    settle(&mut fx, i, window);
    fx.clients[i].client.presentation_feedbacks.clear();

    for (round, sequence) in [(1_u64, 7_u64), (2, 8)] {
        let before = fx.nested.pictures().visible(&visible_scene(window), None);
        let qh = fx.clients[i].queue.handle();
        assert!(fx.clients[i].client.request_presentation_feedback(&qh));
        let grey = 60 + 40 * round as u8;
        fx.clients[i]
            .client
            .paint(&qh, (0, 0, 480, 300), move |_, _| grey);
        // The Floor holds a commit while Live has the last picture: the
        // host gives that back (as each frame does) until the new one is in.
        let deadline = Instant::now() + Duration::from_secs(5);
        while fx.nested.pictures().visible(&visible_scene(window), None) == before {
            assert!(Instant::now() < deadline, "never: the commit's picture");
            fx.nested.store().borrow_mut().show_pending(window);
            fx.step();
        }
        // A refresh shows the window at the generation Live holds.
        let pictures = fx.nested.pictures();
        let windows = pictures.visible(&visible_scene(window), None);
        assert_eq!(windows.len(), 1);
        pictures.refreshed(windows, Some(Duration::new(9, 10)), sequence, 60_000);
        fx.until("the shown commit is presented", |fx| {
            fx.client(i).presentation_feedbacks.len() == round as usize
        });
        assert!(matches!(
            fx.client(i).presentation_feedbacks[round as usize - 1],
            PresentationFeedback::Presented { time_seconds: 9, time_nanoseconds: 10, sequence: s, .. } if s == sequence
        ));
    }
}

/// Two commits with feedback and no refresh between them, on a window with
/// a subsurface (its frames are whole trees, which the Floor does not hold
/// back while Live has the last one): the store replaces the first frame
/// before any draw, so its feedback ends at once, and only the second is
/// presented by the refresh.
#[test]
fn n121_a_frame_replaced_before_a_draw_ends_its_feedback_at_once() {
    let mut fx = fx_presentation();
    let i = fx.open("one");
    let window = WindowId(1);
    settle(&mut fx, i, window);
    let qh = fx.clients[i].queue.handle();
    let child = fx.clients[i]
        .client
        .create_subsurface(&qh, (10, 10))
        .expect("subsurface");
    fx.clients[i]
        .client
        .draw_subsurface(&child, &qh, (32, 20), 220);
    for _ in 0..10 {
        fx.nested.store().borrow_mut().show_pending(window);
        fx.step();
    }
    fx.clients[i].client.presentation_feedbacks.clear();

    for grey in [90_u8, 140] {
        let qh = fx.clients[i].queue.handle();
        assert!(fx.clients[i].client.request_presentation_feedback(&qh));
        fx.clients[i]
            .client
            .paint(&qh, (0, 0, 480, 300), move |_, _| grey);
        for _ in 0..6 {
            fx.step();
        }
    }
    fx.until("the replaced frame's feedback ends", |fx| {
        fx.client(i).presentation_feedbacks == [PresentationFeedback::Discarded]
    });

    let pictures = fx.nested.pictures();
    let windows = pictures.visible(&visible_scene(window), None);
    pictures.refreshed(windows, Some(Duration::new(3, 4)), 5, 60_000);
    fx.until("the shown frame is presented", |fx| {
        fx.client(i).presentation_feedbacks.len() == 2
    });
    assert!(matches!(
        fx.client(i).presentation_feedbacks[1],
        PresentationFeedback::Presented { sequence: 5, .. }
    ));
}
