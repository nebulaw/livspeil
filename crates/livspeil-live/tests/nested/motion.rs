// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! An app's picture while the desktop moves its window from one size to
//! another (A105, D116; the owner's report on Eden 0.1.13). Case ids are those
//! of `docs/test-plan.md`, section N.

use livspeil_desk::Rect;

use super::*;

/// One frame of the host, and what is seen in it: the content of window
/// "one" below its title bar, and the app's content box in it.
#[derive(Debug)]
struct Seen {
    content: livspeil_ui_layout::Rect,
    app: livspeil_ui_layout::Rect,
    picture: livspeil_ui_layout::Rect,
}

fn frame(fx: &mut Fx) -> Seen {
    fx.h.step();
    Seen {
        content: part(fx, "one", &["content"]),
        app: part(fx, "one", &["content", "wayland"]),
        picture: part(fx, "one", &["content", "wayland", "picture"]),
    }
}

/// The apps hear and answer, and the host shows what they drew, without
/// drawing a frame.
fn talk(fx: &mut Fx) {
    let store = fx.nested.store();
    if store.borrow().has(WindowId(1)) {
        store.borrow_mut().show_pending(WindowId(1));
    }
    for c in &mut fx.clients {
        c.queue.roundtrip(&mut c.client).expect("the app lives");
    }
    std::thread::sleep(Duration::from_millis(1));
    fx.nested.pump(&mut fx.h.app);
}

fn command(fx: &mut Fx, command: Command) {
    let live = fx.m.live;
    live.update(&mut fx.h.app, |l, cx| {
        cx.notify();
        l.command(command).expect("done");
    });
}

fn opened(smallest: (u32, u32)) -> (Fx, usize, SurfaceId) {
    let mut fx = fx();
    let i = fx.open("one");
    // As toolkits do, it answers a new size at once.
    fx.clients[i].client.redraw_on_configure(true);
    fx.clients[i].client.smallest = smallest;
    fx.until("drawn", |fx| fx.client(i).frames_drawn > 0);
    for _ in 0..5 {
        fx.host_frame();
    }
    let id = fx.id("one");
    (fx, i, id)
}

/// The app's content box is where the window's content is, to the pixel.
fn assert_fills(seen: &Seen, when: &str) {
    let (a, c) = (seen.app, seen.content);
    for (a, c) in [
        (a.x, c.x),
        (a.y, c.y),
        (a.width, c.width),
        (a.height, c.height),
    ] {
        assert!(
            (a - c).abs() < 1.01,
            "{when}: {:?} in {:?}",
            seen.app,
            seen.content
        );
    }
}

#[test]
fn n238_an_apps_picture_follows_its_window_as_the_desktop_resizes_it() {
    let (mut fx, i, id) = opened((0, 0));
    let rest = frame(&mut fx);
    assert_eq!((rest.picture.width, rest.picture.height), (480.0, 300.0));
    // It grows. The app has not answered in the first frames: its old picture
    // grows with the window; then the new one is there, and it goes on.
    command(&mut fx, Command::Fill(id));
    let mut answered = 0;
    let mut widest = 0.0_f32;
    for n in 0..200 {
        let drawn = fx.client(i).frames_drawn;
        if n >= 3 {
            talk(&mut fx);
        }
        answered += usize::from(fx.client(i).frames_drawn > drawn);
        let seen = frame(&mut fx);
        assert!(seen.content.width >= widest, "it only grows");
        widest = seen.content.width;
        assert_fills(&seen, &format!("growing, frame {n}"));
        let (p, c) = (seen.picture, seen.content);
        assert!(
            (p.width - c.width).abs() < 1.01,
            "frame {n}: {p:?} in {c:?}"
        );
        // Turned round half way, with its picture of the large size.
        if n == 9 {
            break;
        }
    }
    assert!(answered > 0, "the app drew at the new size on the way");
    command(&mut fx, Command::Restore(id));
    for n in 0..200 {
        talk(&mut fx);
        let seen = frame(&mut fx);
        assert_fills(&seen, &format!("shrinking, frame {n}"));
        let (p, c) = (seen.picture, seen.content);
        assert!(
            (p.width - c.width).abs() < 1.01,
            "frame {n}: {p:?} in {c:?}"
        );
        if !fx.h.app.needs_frame() && n > 20 {
            break;
        }
    }
    // At rest it is shown at its own size, to the pixel.
    let rest = frame(&mut fx);
    assert_eq!((rest.picture.width, rest.picture.height), (480.0, 300.0));
    assert_eq!((rest.app.x, rest.app.y), (rest.content.x, rest.content.y));
}

/// An app that draws no smaller than it likes is cut off at the frame, as it
/// is at rest, and nothing jumps when the window arrives.
#[test]
fn n239_an_app_with_a_smallest_size_does_not_jump_at_the_end() {
    let (mut fx, _, id) = opened((400, 250));
    let to = Rect::new(100.0, 100.0, 300.0, 200.0 + TITLE_BAR);
    command(
        &mut fx,
        Command::Place {
            surface: id,
            rect: to,
        },
    );
    let mut last = 480.0;
    for n in 0..200 {
        talk(&mut fx);
        let seen = frame(&mut fx);
        assert_fills(&seen, &format!("frame {n}"));
        let width = seen.picture.width;
        if n > 10 {
            assert!((width - last).abs() < 12.0, "frame {n}: {last} to {width}");
        }
        last = width;
        if !fx.h.app.needs_frame() && n > 20 {
            break;
        }
    }
    let rest = frame(&mut fx);
    assert_eq!((rest.picture.width, rest.picture.height), (400.0, 250.0));
    assert_eq!((rest.content.width, rest.content.height), (300.0, 200.0));
}

/// An app that answers late: its old picture goes on filling the window that
/// has arrived, also once the app has taken the size, until the new one is
/// there.
#[test]
fn n241_an_app_that_answers_late_fills_its_window_until_it_does() {
    let (mut fx, i, id) = opened((0, 0));
    fx.clients[i].client.redraw_on_configure(false);
    command(&mut fx, Command::Fill(id));
    // It takes the size at once, and has not drawn when the window arrives.
    for n in 0..45 {
        talk(&mut fx);
        let seen = frame(&mut fx);
        assert_fills(&seen, &format!("frame {n}"));
        assert!((seen.picture.width - seen.content.width).abs() < 1.01);
    }
    let seen = frame(&mut fx);
    assert!(seen.content.width > 1000.0, "it has arrived: {seen:?}");
    assert_eq!(fx.client(i).size.0, 1200, "it has taken the size");
    let qh = fx.clients[i].queue.handle();
    fx.clients[i].client.draw_now(&qh);
    let deadline = Instant::now() + Duration::from_secs(5);
    while fx.nested.store().borrow().size(WindowId(1)) == Some((480, 300)) {
        assert!(Instant::now() < deadline, "never: the new picture");
        talk(&mut fx);
    }
    let (p, c) = {
        let seen = frame(&mut fx);
        (seen.picture, seen.content)
    };
    assert_eq!((p.width, p.height), (c.width, c.height), "its own size");
}

/// One that never does is shown at its own size after a second, and nothing is
/// drawn for it any more. From there nothing jumps either.
#[test]
fn n248_an_app_that_never_answers_is_not_waited_for() {
    let (mut fx, _, id) = opened((0, 0));
    command(&mut fx, Command::Fill(id));
    let mut drawn = 0;
    while fx.h.app.needs_frame() {
        frame(&mut fx);
        drawn += 1;
        assert!(drawn < 200, "it draws for ever");
    }
    assert!(drawn > 60, "a second after it arrived: {drawn} frames");
    let rest = part(&fx, "one", &["content", "wayland", "picture"]);
    assert_eq!((rest.width, rest.height), (480.0, 300.0));
    command(&mut fx, Command::Restore(id));
    while fx.h.app.needs_frame() {
        let picture = frame(&mut fx).picture;
        assert_eq!((picture.width, picture.height), (480.0, 300.0));
    }
}

/// The pointer meets what is seen under it, also while the picture is
/// stretched.
#[test]
fn n240_the_pointer_meets_what_is_seen_while_the_picture_follows() {
    let (mut fx, i, id) = opened((0, 0));
    command(&mut fx, Command::Fill(id));
    for _ in 0..4 {
        fx.h.step();
    }
    let seen = frame(&mut fx);
    assert!(seen.content.width > 500.0, "on its way: {:?}", seen.content);
    // The middle of the window is the middle of the app's last picture.
    let middle = seen.content.center();
    fx.h.app
        .dispatch(InputEvent::Pointer(livspeil_ui_core::PointerEvent {
            kind: livspeil_ui_core::PointerKind::Move,
            position: middle,
            modifiers: Modifiers::NONE,
            time: fx.h.now(),
        }));
    let deadline = Instant::now() + Duration::from_secs(5);
    while !fx.client(i).pointer_focus {
        assert!(Instant::now() < deadline, "never: the pointer in the app");
        talk(&mut fx);
    }
    let (x, y) = fx.client(i).pointer_at;
    assert!(
        (x - 240.0).abs() < 1.5 && (y - 150.0).abs() < 1.5,
        "{x}, {y}"
    );
}

/// Frames until nothing moves, each checked by `check`.
fn frames(fx: &mut Fx, mut check: impl FnMut(&mut Fx, &Seen, usize)) -> Seen {
    for n in 0..300 {
        talk(fx);
        let seen = frame(fx);
        check(fx, &seen, n);
        if !fx.h.app.needs_frame() && n > 20 {
            return seen;
        }
    }
    panic!("it never comes to rest");
}

/// An app with a smallest size, cut off at the frame, that draws nothing for a
/// size it takes: its picture does not move at all while its window gets
/// smaller, and fills it where that is larger.
#[test]
fn n243_a_picture_cut_off_at_the_frame_stays_as_it_is() {
    let (mut fx, i, id) = opened((400, 250));
    let place = |width: f32, height: f32| Command::Place {
        surface: id,
        rect: Rect::new(100.0, 100.0, width, height + TITLE_BAR),
    };
    command(&mut fx, place(300.0, 200.0));
    let rest = frames(&mut fx, |_, _, _| {});
    assert_eq!((rest.picture.width, rest.picture.height), (400.0, 250.0));
    // From now on it only acknowledges.
    fx.clients[i].client.redraw_on_configure(false);
    let drawn = fx.client(i).frames_drawn;
    for (width, height) in [(200.0, 150.0), (380.0, 240.0), (150.0, 120.0)] {
        command(&mut fx, place(width, height));
        frames(&mut fx, |_, seen, n| {
            let size = (seen.picture.width, seen.picture.height);
            assert_eq!(size, (400.0, 250.0), "to {width}, frame {n}");
        });
    }
    command(&mut fx, place(700.0, 500.0));
    let mut last = 400.0;
    frames(&mut fx, |_, seen, n| {
        let (picture, content) = (seen.picture.width, seen.content.width);
        if n < 40 {
            assert!((picture - content.max(400.0)).abs() < 1.01, "{seen:?}");
            assert!(picture >= last - 0.01, "frame {n}: {last} to {picture}");
        }
        last = picture;
    });
    assert_eq!(fx.client(i).frames_drawn, drawn, "it drew nothing");
}

/// By hand a picture stays at its own size, also when the edge is let go
/// before the app has drawn.
#[test]
fn n244_a_window_resized_by_hand_is_never_stretched() {
    let (mut fx, _, _) = opened((0, 0));
    let edge = part(&fx, "one", &["right"]).center();
    fx.h.pointer_down(edge.x, edge.y);
    for k in 1..=6 {
        fx.h.pointer_move(edge.x + 20.0 * k as f32, edge.y);
        let seen = frame(&mut fx);
        assert_eq!((seen.picture.width, seen.picture.height), (480.0, 300.0));
    }
    fx.h.pointer_up(edge.x + 120.0, edge.y);
    for n in 0..60 {
        let seen = frame(&mut fx);
        assert_eq!(seen.content.width, 600.0, "frame {n}");
        let picture = (seen.picture.width, seen.picture.height);
        assert_eq!(picture, (480.0, 300.0), "frame {n} after letting go");
    }
}

/// A window caught by its title bar on its way to another size keeps that
/// size, and its picture with it: nothing jumps, then or as it is let go.
#[test]
fn n245_a_window_caught_on_its_way_keeps_its_picture_as_it_is() {
    let (mut fx, _, id) = opened((0, 0));
    let to = Rect::new(20.0, 60.0, 900.0, 600.0 + TITLE_BAR);
    command(
        &mut fx,
        Command::Place {
            surface: id,
            rect: to,
        },
    );
    for _ in 0..5 {
        frame(&mut fx);
    }
    let window = |fx: &Fx| part(fx, "one", &[]);
    let bar = window(&fx);
    let (x, y) = (bar.x + 60.0, bar.y + 18.0);
    fx.h.pointer_move(x, y);
    fx.h.pointer_down(x, y);
    fx.h.pointer_move(x + 10.0, y);
    let caught = frame(&mut fx);
    assert!(caught.content.width < 899.0, "on its way: {caught:?}");
    for k in 1..=8 {
        fx.h.pointer_move(x + 10.0 + 5.0 * k as f32, y);
        if k == 4 {
            talk(&mut fx);
        }
        let seen = frame(&mut fx);
        assert_fills(&seen, &format!("held, frame {k}"));
        assert!(
            (seen.picture.width - seen.content.width).abs() < 1.01,
            "{seen:?}"
        );
        assert!((seen.content.width - caught.content.width).abs() < 1.01);
    }
    fx.h.pointer_up(x + 50.0, y);
    let rest = frames(&mut fx, |_, seen, n| {
        assert_fills(seen, &format!("let go, frame {n}"));
    });
    assert_eq!((rest.picture.width, rest.picture.height), (900.0, 600.0));
}

/// A window sent to a workspace where it has another size leaves with its
/// picture filling it.
#[test]
fn n246_a_window_sent_away_leaves_with_its_picture() {
    let (mut fx, _, id) = opened((0, 0));
    command(&mut fx, Command::AddWorkspace);
    command(&mut fx, Command::SetLayout(livspeil_desk::Layout::Dwindle));
    command(&mut fx, Command::ShowWorkspace(0));
    for _ in 0..60 {
        frame(&mut fx);
    }
    command(
        &mut fx,
        Command::ToWorkspace {
            surface: id,
            index: 1,
        },
    );
    let mut seen_leaving = 0;
    for n in 0..12 {
        talk(&mut fx);
        fx.h.step();
        let Some(leaving) = fx.h.app.find("leaving:one") else {
            continue;
        };
        seen_leaving += 1;
        let at = |path: &[&str]| {
            let id = path.iter().fold(leaving, |id, key| id.child(key));
            fx.h.app.visual_bounds(id).expect("laid out")
        };
        let (content, picture) = (at(&["content"]), at(&["content", "wayland", "picture"]));
        assert!(
            (picture.width - content.width).abs() < 1.01
                && (picture.height - content.height).abs() < 1.01,
            "frame {n}: {picture:?} in {content:?}"
        );
    }
    assert!(seen_leaving > 5, "{seen_leaving}");
}

/// A tile held by its title bar while its place gets smaller: its app draws for
/// that, and the picture fills the window in the hand all the same.
#[test]
fn n249_a_held_tile_whose_place_changes_keeps_a_picture_that_fills_it() {
    let (mut fx, _, _) = opened((0, 0));
    command(&mut fx, Command::SetLayout(livspeil_desk::Layout::Dwindle));
    for _ in 0..5 {
        fx.host_frame();
    }
    let bar = part(&fx, "one", &[]);
    let (x, y) = (bar.x + 60.0, bar.y + 18.0);
    fx.h.pointer_move(x, y);
    fx.h.pointer_down(x, y);
    fx.h.pointer_move(x + 10.0, y);
    let held = frame(&mut fx);
    fx.connect("two");
    let deadline = Instant::now() + Duration::from_secs(5);
    while fx.nested.store().borrow().size(WindowId(1))
        == Some((held.content.width as u32, held.content.height as u32))
    {
        assert!(
            Instant::now() < deadline,
            "never: a picture for its new place"
        );
        talk(&mut fx);
        frame(&mut fx);
    }
    for n in 0..10 {
        talk(&mut fx);
        let seen = frame(&mut fx);
        assert_eq!(seen.content.width, held.content.width, "as it was taken");
        assert_fills(&seen, &format!("held, frame {n}"));
        assert!(
            (seen.picture.width - seen.content.width).abs() < 1.01,
            "{seen:?}"
        );
    }
    fx.h.pointer_up(x + 10.0, y);
}

/// On a screen whose size is no whole number of logical pixels an app draws a
/// size rounded from its window's: its picture goes with the window all the
/// same.
#[test]
fn n250_at_a_fractional_scale_a_picture_goes_with_its_window() {
    let (mut fx, _, _) = opened((0, 0));
    fx.h.app.set_scale_factor(1.5);
    fx.h.app
        .set_viewport(livspeil_ui_layout::Size::new(2560.0 / 1.5, 1440.0 / 1.5));
    command(&mut fx, Command::SetLayout(livspeil_desk::Layout::Dwindle));
    frames(&mut fx, |_, _, _| {});
    let tile = fx.window("one").expect("the window").rect();
    assert!(tile.width.fract() > 0.5, "told a size rounded up: {tile:?}");
    command(&mut fx, Command::SetLayout(livspeil_desk::Layout::Floating));
    for n in 0..12 {
        // The app answers in the sixth frame.
        if n > 5 {
            talk(&mut fx);
        }
        let seen = frame(&mut fx);
        assert_fills(&seen, &format!("frame {n}"));
        let (p, c) = (seen.picture, seen.content);
        assert!(
            (p.width - c.width).abs() < 1.5 && (p.height - c.height).abs() < 1.5,
            "frame {n}: {p:?} in {c:?}"
        );
    }
}

/// An app of a fixed size draws its picture again as its window comes back to
/// that size: it was right all the way and stays as it is.
#[test]
fn n251_a_picture_that_is_right_at_both_ends_is_not_scaled_between() {
    let (mut fx, i, id) = opened((0, 0));
    fx.clients[i].client.set_max_size((480, 300));
    fx.clients[i].client.redraw_on_configure(false);
    let qh = fx.clients[i].queue.handle();
    let draw = |fx: &mut Fx| {
        fx.clients[i].client.size = (480, 300);
        fx.clients[i].client.draw_now(&qh);
    };
    command(&mut fx, Command::Fill(id));
    let rest = frames(&mut fx, |fx, _, n| {
        if n == 2 {
            draw(fx);
        }
    });
    assert_eq!((rest.picture.width, rest.picture.height), (480.0, 300.0));
    command(&mut fx, Command::Restore(id));
    frames(&mut fx, |fx, seen, n| {
        if n == 2 {
            draw(fx);
        }
        let size = (seen.picture.width, seen.picture.height);
        assert_eq!(size, (480.0, 300.0), "frame {n}");
    });
}
