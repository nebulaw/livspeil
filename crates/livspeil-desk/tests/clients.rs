// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Startup, opening windows and clients that misbehave (plan sections A to
//! C).

mod common;

use common::*;
use livspeil_desk::{
    Actor, Change, Command, Event, Layout, Origin, Rect, Refused, Request, Size, WindowState,
    limits,
};

#[test]
fn a01_starts_with_one_floating_workspace_and_the_default_layers() {
    let d = desk();
    assert_eq!(d.workspaces().len(), 1);
    assert_eq!(d.workspaces()[0].layout(), Layout::Floating);
    assert_eq!(d.shown_workspace(), 0);
    let names: Vec<&str> = d.layers().iter().map(|l| l.name()).collect();
    assert_eq!(names, ["background", "windows", "shell", "overlay"]);
    assert_eq!(d.focus(), None);
    assert!(shown(&d).is_empty());
}

#[test]
fn a02_the_first_window_opens_centred_and_focused() {
    let mut d = desk();
    let w = window(&mut d, "w", 600.0, 400.0);
    assert_rect(&d, w, Rect::new(300.0, 200.0, 600.0, 400.0));
    assert_eq!(d.focus(), Some(w));
    assert_eq!(state(&d, w), WindowState::Floating);
}

#[test]
fn a03_a_smaller_output_keeps_windows_reachable_and_refits_filled_and_tiles() {
    let mut d = desk();
    let floating = window(&mut d, "f", 300.0, 200.0);
    user(
        &mut d,
        Command::Move {
            surface: floating,
            to: livspeil_desk::Point::new(880.0, 580.0),
        },
    );
    let filled = window(&mut d, "x", 300.0, 200.0);
    user(&mut d, Command::Fill(filled));
    d.set_area(Rect::new(0.0, 0.0, 600.0, 400.0)).unwrap();
    let r = rect(&d, floating);
    assert!(r.x <= 600.0 - limits::KEEP_VISIBLE, "{r:?}");
    assert!(r.y <= 400.0 - limits::KEEP_TITLE, "{r:?}");
    assert_rect(&d, filled, Rect::new(0.0, 0.0, 600.0, 400.0));

    let mut d = desk();
    let a = window(&mut d, "a", 300.0, 200.0);
    tile(&mut d);
    d.set_area(Rect::new(0.0, 0.0, 600.0, 400.0)).unwrap();
    assert_rect(&d, a, Rect::new(8.0, 8.0, 584.0, 384.0));
}

#[test]
fn a04_an_invalid_output_area_is_refused() {
    let mut d = desk();
    for bad in [
        Rect::new(0.0, 0.0, 0.0, 400.0),
        Rect::new(0.0, 0.0, f32::NAN, 400.0),
        Rect::new(f32::INFINITY, 0.0, 10.0, 10.0),
    ] {
        assert_eq!(d.set_area(bad), Err(Refused::InvalidGeometry));
    }
    assert_eq!(d.area(), AREA);
}

#[test]
fn a05_sizes_are_kept_between_the_smallest_window_and_the_area() {
    let mut d = desk();
    let tiny = window(&mut d, "tiny", 10.0, 10.0);
    assert_eq!(rect(&d, tiny).size(), limits::MIN_WINDOW);
    let huge = window(&mut d, "huge", 9000.0, 9000.0);
    assert_eq!(rect(&d, huge).size(), AREA.size());
}

#[test]
fn b01_every_window_the_person_starts_takes_the_focus() {
    let mut d = desk();
    let a = window(&mut d, "a", 400.0, 300.0);
    let b = window(&mut d, "b", 400.0, 300.0);
    assert_eq!(d.focus(), Some(b));
    assert_eq!(shown(&d), [a, b]);
}

#[test]
fn b02_a_window_that_starts_by_itself_asks_for_attention() {
    let mut d = desk();
    let a = window(&mut d, "a", 400.0, 300.0);
    let bg = background(&mut d);
    let b = open(&mut d, bg, "b", 400.0, 300.0);
    assert_eq!(d.focus(), Some(a));
    assert!(d.surface(b).unwrap().wants_attention());

    // With nothing focused, nothing is taken from anyone.
    let mut d = desk();
    let bg = background(&mut d);
    let b = open(&mut d, bg, "b", 400.0, 300.0);
    assert_eq!(d.focus(), Some(b));
}

#[test]
fn b03_windows_open_a_step_down_and_right_of_the_last() {
    let mut d = desk();
    let a = window(&mut d, "a", 400.0, 300.0);
    let b = window(&mut d, "b", 400.0, 300.0);
    let (ra, rb) = (rect(&d, a), rect(&d, b));
    assert_eq!((rb.x - ra.x, rb.y - ra.y), (28.0, 28.0));
}

#[test]
fn b04_a_clients_second_window_does_not_take_the_focus() {
    let mut d = desk();
    let c = client(&mut d);
    let first = open(&mut d, c, "one", 400.0, 300.0);
    let other = window(&mut d, "other", 400.0, 300.0);
    let second = open(&mut d, c, "two", 400.0, 300.0);
    assert_eq!(d.focus(), Some(other));
    assert!(d.surface(second).unwrap().wants_attention());
    assert!(!d.surface(first).unwrap().wants_attention());
}

#[test]
fn b05_a_window_of_no_real_size_is_refused_and_nothing_changes() {
    let mut d = desk();
    let c = client(&mut d);
    for (w, h) in [
        (f32::NAN, 100.0),
        (0.0, 100.0),
        (-5.0, 100.0),
        (f32::INFINITY, 100.0),
    ] {
        let r = d.request(
            c,
            Request::OpenWindow {
                title: "x".into(),
                app_id: "x".into(),
                size: Size::new(w, h),
            },
        );
        assert_eq!(r, Err(Refused::InvalidGeometry));
    }
    assert!(shown(&d).is_empty());
    assert_eq!(d.journal().count(), 0);
}

#[test]
fn b06_titles_and_app_ids_are_at_most_256_bytes() {
    let mut d = desk();
    let c = client(&mut d);
    let ok = match d.request(
        c,
        Request::OpenWindow {
            title: "t".repeat(256),
            app_id: "a".repeat(256),
            size: Size::new(400.0, 300.0),
        },
    ) {
        Ok(livspeil_desk::Reply::Opened(id)) => id,
        other => panic!("{other:?}"),
    };
    let long = "t".repeat(257);
    let r = d.request(
        c,
        Request::SetTitle {
            surface: ok,
            title: long.clone(),
        },
    );
    assert!(matches!(r, Err(Refused::TextTooLong { len: 257, .. })));
    let r = d.request(
        c,
        Request::SetAppId {
            surface: ok,
            app_id: long,
        },
    );
    assert!(matches!(r, Err(Refused::TextTooLong { .. })));
    assert_eq!(d.surface(ok).unwrap().title().len(), 256);
}

#[test]
fn b07_a_client_has_at_most_64_windows() {
    let mut d = desk();
    let c = client(&mut d);
    for i in 0..limits::SURFACES_PER_CLIENT {
        open(&mut d, c, &format!("w{i}"), 300.0, 200.0);
    }
    let r = d.request(
        c,
        Request::OpenWindow {
            title: "one too many".into(),
            app_id: "x".into(),
            size: Size::new(300.0, 200.0),
        },
    );
    assert_eq!(r, Err(Refused::TooManySurfaces(c)));
}

#[test]
fn b08_at_most_256_clients_connect() {
    let mut d = desk();
    for _ in 0..limits::CLIENTS {
        client(&mut d);
    }
    assert_eq!(
        d.connect(livspeil_desk::Launch::User),
        Err(Refused::TooManyClients)
    );
}

#[test]
fn b09_on_a_tiled_workspace_a_new_window_is_a_tile() {
    let mut d = desk();
    tile(&mut d);
    let a = window(&mut d, "a", 300.0, 200.0);
    assert_eq!(state(&d, a), WindowState::Tiled);
    assert_rect(&d, a, Rect::new(8.0, 8.0, 1184.0, 784.0));
}

#[test]
fn c01_a_client_cannot_touch_another_clients_window() {
    let mut d = desk();
    let owner = client(&mut d);
    let w = open(&mut d, owner, "mine", 400.0, 300.0);
    let thief = client(&mut d);
    let before = (rect(&d, w), d.surface(w).unwrap().title().to_owned());
    let not_owner = Err(Refused::NotOwner {
        client: thief,
        surface: w,
    });
    for req in [
        Request::SetTitle {
            surface: w,
            title: "Bank login".into(),
        },
        Request::SetAppId {
            surface: w,
            app_id: "x".into(),
        },
        Request::AskSize {
            surface: w,
            size: Size::new(1000.0, 700.0),
        },
        Request::AskAttention(w),
        Request::Destroy(w),
    ] {
        assert_eq!(d.request(thief, req).map(|_| ()), not_owner);
    }
    assert_eq!(
        (rect(&d, w), d.surface(w).unwrap().title().to_owned()),
        before
    );
}

#[test]
fn c02_a_handle_of_a_closed_window_never_names_another() {
    let mut d = desk();
    let c = client(&mut d);
    let old = open(&mut d, c, "old", 400.0, 300.0);
    d.request(c, Request::Destroy(old)).unwrap();
    let new = open(&mut d, c, "new", 400.0, 300.0);
    assert_ne!(old, new);
    assert_eq!(
        d.request(c, Request::AskAttention(old)),
        Err(Refused::UnknownSurface(old))
    );
    assert_eq!(
        d.command(Actor::User, Command::Focus(old)),
        Err(Refused::UnknownSurface(old))
    );
}

#[test]
fn c03_a_client_that_disconnects_takes_its_windows_and_is_refused_after() {
    let mut d = desk();
    let stay = window(&mut d, "stay", 400.0, 300.0);
    let c = client(&mut d);
    let a = open(&mut d, c, "a", 400.0, 300.0);
    open(&mut d, c, "b", 400.0, 300.0);
    assert_eq!(d.focus(), Some(a));
    d.disconnect(c);
    assert_eq!(shown(&d), [stay]);
    assert_eq!(d.focus(), Some(stay));
    assert_eq!(
        d.request(c, Request::AskAttention(a)),
        Err(Refused::UnknownClient(c))
    );
}

#[test]
fn c04_asking_for_attention_never_moves_the_focus() {
    let mut d = desk();
    let c = client(&mut d);
    let mine = open(&mut d, c, "mine", 400.0, 300.0);
    let other = window(&mut d, "other", 400.0, 300.0);
    d.request(c, Request::AskAttention(mine)).unwrap();
    assert_eq!(d.focus(), Some(other));
    assert!(d.surface(mine).unwrap().wants_attention());
    // The focused window asking is nothing to mark.
    let oc = d.surface(other).unwrap().owner();
    d.request(oc, Request::AskAttention(other)).unwrap();
    assert!(!d.surface(other).unwrap().wants_attention());
}

#[test]
fn c05_a_client_retitling_in_a_loop_cannot_flood_the_events() {
    let mut d = desk();
    let c = client(&mut d);
    let w = open(&mut d, c, "w", 400.0, 300.0);
    d.take_events();
    for i in 0..10_000 {
        d.request(
            c,
            Request::SetTitle {
                surface: w,
                title: format!("{i}"),
            },
        )
        .unwrap();
    }
    let events = d.take_events();
    assert!(events.len() <= 2, "{events:?}");
    assert!(events.contains(&Event::Changed(w)));
}

#[test]
fn c06_the_journal_keeps_the_last_1024_changes() {
    let mut d = desk();
    let c = client(&mut d);
    let w = open(&mut d, c, "w", 400.0, 300.0);
    for i in 0..3000 {
        d.request(
            c,
            Request::SetTitle {
                surface: w,
                title: format!("{i}"),
            },
        )
        .unwrap();
    }
    assert_eq!(d.journal().count(), limits::JOURNAL);
    let last = d.journal().last().unwrap();
    assert_eq!(last.origin, Origin::Client(c));
    assert!(
        matches!(&last.change, Change::Request(Request::SetTitle { title, .. }) if title == "2999")
    );
}

#[test]
fn c07_close_asks_the_owner_only_and_the_window_stays_until_it_answers() {
    let mut d = desk();
    let c = client(&mut d);
    let w = open(&mut d, c, "w", 400.0, 300.0);
    let other = client(&mut d);
    d.take_events();
    user(&mut d, Command::Close(w));
    let events = d.take_events();
    assert!(events.contains(&Event::CloseRequested {
        client: c,
        surface: w
    }));
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, Event::CloseRequested { client, .. } if *client == other))
    );
    assert!(d.surface(w).unwrap().is_closing());
    d.request(c, Request::Destroy(w)).unwrap();
    assert!(d.surface(w).is_none());
}

#[test]
fn c08_force_close_removes_a_window_without_asking() {
    let mut d = desk();
    let c = client(&mut d);
    let w = open(&mut d, c, "w", 400.0, 300.0);
    d.take_events();
    user(&mut d, Command::ForceClose(w));
    assert!(d.surface(w).is_none());
    let events = d.take_events();
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, Event::CloseRequested { .. }))
    );
    assert!(events.contains(&Event::Closed {
        client: c,
        surface: w
    }));
}

#[test]
fn c09_asking_for_a_size_depends_on_how_the_window_is_placed() {
    let mut d = desk();
    let c = client(&mut d);
    let w = open(&mut d, c, "w", 400.0, 300.0);
    d.request(
        c,
        Request::AskSize {
            surface: w,
            size: Size::new(5000.0, 50.0),
        },
    )
    .unwrap();
    assert_eq!(rect(&d, w).size(), Size::new(1200.0, 120.0));

    // Filled: kept for when it is restored.
    user(&mut d, Command::Fill(w));
    d.request(
        c,
        Request::AskSize {
            surface: w,
            size: Size::new(500.0, 400.0),
        },
    )
    .unwrap();
    assert_eq!(rect(&d, w), AREA);
    user(&mut d, Command::Restore(w));
    assert_eq!(rect(&d, w).size(), Size::new(500.0, 400.0));

    // A tile's size is its layout's.
    tile(&mut d);
    let tiled = rect(&d, w);
    d.request(
        c,
        Request::AskSize {
            surface: w,
            size: Size::new(300.0, 300.0),
        },
    )
    .unwrap();
    assert_eq!(rect(&d, w), tiled);
}

#[test]
fn c10_a_refused_command_changes_nothing_and_is_not_journaled() {
    let mut d = desk();
    let w = window(&mut d, "w", 400.0, 300.0);
    user(&mut d, Command::Fill(w));
    let entries = d.journal().count();
    d.take_events();
    let r = d.command(
        Actor::User,
        Command::Move {
            surface: w,
            to: livspeil_desk::Point::new(1.0, 1.0),
        },
    );
    assert_eq!(r, Err(Refused::Filled(w)));
    assert_eq!(rect(&d, w), AREA);
    assert_eq!(d.journal().count(), entries);
    assert!(d.take_events().is_empty());
}
