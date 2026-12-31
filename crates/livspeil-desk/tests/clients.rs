// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Startup, opening windows and clients that misbehave (plan sections A to
//! C).

mod common;

use common::*;
use livspeil_desk::{
    Actor, Change, Command, Event, Layout, MenuPlace, Origin, Rect, Refused, Request, Size,
    WindowState, limits,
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
    // A tiny one opens at the default size, 60% of the area each way.
    let tiny = window(&mut d, "tiny", 10.0, 10.0);
    let size = rect(&d, tiny).size();
    assert!(
        (size.width - 720.0).abs() < 0.01 && (size.height - 480.0).abs() < 0.01,
        "{size:?}"
    );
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
                style: livspeil_desk::WindowStyle::Framed,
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
            style: livspeil_desk::WindowStyle::Framed,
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
    for (service, path) in [(":1.7", &*"/x".repeat(129)), (&*"x".repeat(257), "/x")] {
        let menu = Some(MenuPlace::Address {
            service: service.into(),
            path: path.into(),
        });
        let r = d.request(c, Request::SetMenu { surface: ok, menu });
        assert!(matches!(r, Err(Refused::TextTooLong { .. })));
    }
    assert_eq!(d.surface(ok).unwrap().title().len(), 256);
    assert_eq!(d.surface(ok).unwrap().menu(), None);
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
            style: livspeil_desk::WindowStyle::Framed,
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
        Request::SetMenu {
            surface: w,
            menu: Some(MenuPlace::Process(7)),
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

/// Open a window titled `title` with the application id `app_id`.
fn titled(
    d: &mut livspeil_desk::Desktop,
    c: livspeil_desk::ClientId,
    title: &str,
    app_id: &str,
) -> Result<livspeil_desk::SurfaceId, Refused> {
    match d.request(
        c,
        Request::OpenWindow {
            title: title.into(),
            app_id: app_id.into(),
            size: Size::new(400.0, 300.0),
            style: livspeil_desk::WindowStyle::Framed,
        },
    )? {
        livspeil_desk::Reply::Opened(id) => Ok(id),
        other => panic!("{other:?}"),
    }
}

#[test]
fn b10_line_breaks_tabs_and_controls_in_a_title_become_one_space() {
    let mut d = desk();
    let c = client(&mut d);
    let w = titled(&mut d, c, "Bank\r\nlogin\t\u{7}\u{1b}x\u{85}y", "a\u{0}b").unwrap();
    let s = d.surface(w).unwrap();
    assert_eq!((s.title(), s.app_id()), ("Bank login x y", "a b"));
    assert_eq!(livspeil_desk::clean_text("a\u{7f}\u{2028}b"), "a b");
}

#[test]
fn b11_characters_that_reorder_text_are_dropped() {
    let mut d = desk();
    let c = client(&mut d);
    // Shown right to left, "\u{202E}fdp.exe" would read "exe.pdf".
    let w = titled(
        &mut d,
        c,
        "\u{202A}\u{202B}\u{202C}\u{202D}\u{202E}fdp.exe \u{2066}\u{2067}\u{2068}x\u{2069}",
        "app\u{202E}",
    )
    .unwrap();
    let s = d.surface(w).unwrap();
    assert_eq!((s.title(), s.app_id()), ("fdp.exe x", "app"));
    // Other text, Georgian among it, is kept as it is.
    assert_eq!(
        livspeil_desk::clean_text("ქართული  ტექსტი"),
        "ქართული  ტექსტი"
    );
}

#[test]
fn b12_the_byte_limit_counts_the_text_as_sent() {
    let mut d = desk();
    let c = client(&mut d);
    let w = titled(&mut d, c, &"\n".repeat(256), "app").unwrap();
    assert_eq!(d.surface(w).unwrap().title(), "");
    assert!(matches!(
        titled(&mut d, c, &format!("{}x", "\n".repeat(256)), "app"),
        Err(Refused::TextTooLong { len: 257, .. })
    ));
}

#[test]
fn b13_spaces_at_either_end_are_trimmed() {
    let mut d = desk();
    let c = client(&mut d);
    let w = titled(&mut d, c, "\t  Editor \u{2069}\n", " app ").unwrap();
    let s = d.surface(w).unwrap();
    assert_eq!((s.title(), s.app_id()), ("Editor", "app"));
}

#[test]
fn b14_a_window_with_no_room_for_its_tile_is_not_made() {
    let mut d = desk();
    tile(&mut d);
    fill_tiles(&mut d);
    let c = client(&mut d);
    let entries = d.journal().count();
    d.take_events();
    assert_eq!(titled(&mut d, c, "w", "app"), Err(Refused::TilesFull));
    assert_eq!(shown(&d).len(), 16);
    assert_eq!(d.journal().count(), entries);
    assert!(d.take_events().is_empty());
    // The app can still open 64 windows elsewhere.
    user(&mut d, Command::AddWorkspace);
    assert!(titled(&mut d, c, "w", "app").is_ok());
}

#[test]
fn c11_a_retitle_or_new_app_id_is_cleaned_the_same_way() {
    let mut d = desk();
    let c = client(&mut d);
    let w = open(&mut d, c, "w", 400.0, 300.0);
    d.request(
        c,
        Request::SetTitle {
            surface: w,
            title: "\u{202E}Bank\nlogin ".into(),
        },
    )
    .unwrap();
    d.request(
        c,
        Request::SetAppId {
            surface: w,
            app_id: "\tbank\r".into(),
        },
    )
    .unwrap();
    let s = d.surface(w).unwrap();
    assert_eq!((s.title(), s.app_id()), ("Bank login", "bank"));
}

/// B15: a client that hosts several apps (XWayland) gets one focus grant
/// for each app the backend says started behind it; each opening window
/// spends one, grants pile up to a bound, and a client the desktop does
/// not know is refused.
#[test]
fn b15_each_app_launched_behind_a_client_may_focus_its_first_window() {
    let mut d = desk();
    let host = client(&mut d);
    let first = open(&mut d, host, "first", 400.0, 300.0);
    let other = window(&mut d, "other", 400.0, 300.0);
    // The host's own launch is spent: its next window asks for attention.
    let behind = open(&mut d, host, "behind", 400.0, 300.0);
    assert_eq!(d.focus(), Some(other));
    assert!(d.surface(behind).unwrap().wants_attention());
    // Two apps start behind it before either window opens: both focus.
    d.launched(host).unwrap();
    d.launched(host).unwrap();
    let a = open(&mut d, host, "a", 400.0, 300.0);
    assert_eq!(d.focus(), Some(a));
    let b = open(&mut d, host, "b", 400.0, 300.0);
    assert_eq!(d.focus(), Some(b));
    let after = open(&mut d, host, "after", 400.0, 300.0);
    assert_eq!(d.focus(), Some(b), "every grant was spent");
    assert!(d.surface(after).unwrap().wants_attention());
    // Grants are bounded.
    for _ in 0..100 {
        d.launched(host).unwrap();
    }
    let mut took = 0;
    for n in 0..20 {
        let w = open(&mut d, host, &format!("w{n}"), 400.0, 300.0);
        took += usize::from(d.focus() == Some(w));
        user(&mut d, Command::Focus(first));
    }
    assert_eq!(took, usize::from(limits::FOCUS_GRANTS));
    // A client it does not know.
    d.disconnect(host);
    assert_eq!(d.launched(host), Err(Refused::UnknownClient(host)));
}
