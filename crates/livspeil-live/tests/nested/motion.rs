// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! An app while the desktop takes its window from one size to another (A112,
//! D119; the owner's reports on Eden 0.1.13 and 0.1.14): it draws once, for a
//! size that covers its window all the way, and its picture is never scaled.
//! Case ids are those of `docs/test-plan.md`, section N.

use livspeil_desk::Rect;

use super::*;

/// One frame of the host, and what is seen in it: the content of window
/// "one" below its title bar, and the app's picture in it.
#[derive(Debug)]
struct Seen {
    content: livspeil_ui_layout::Rect,
    picture: livspeil_ui_layout::Rect,
}

fn frame(fx: &mut Fx) -> Seen {
    fx.h.step();
    Seen {
        content: part(fx, "one", &["content"]),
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

/// Whether Live has the picture that app "one" drew for the size it heard of
/// last.
fn is_answered(fx: &Fx) -> bool {
    let client = fx.client(0);
    let Some(&(Some(w), Some(h), _)) = client.history.last() else {
        return true;
    };
    let (w, h) = (w.max(client.smallest.0), h.max(client.smallest.1));
    #[allow(clippy::cast_precision_loss)]
    let heard = (w as f32, h as f32);
    drawn(fx) == heard
}

/// App "one" hears what it was asked, draws, and Live has its picture: an app
/// that answers within a frame, however busy the machine is. The Floor sends
/// the next size when the last is answered, so this looks twice.
fn answer(fx: &mut Fx) {
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut settled = 0;
    while settled < 2 {
        assert!(Instant::now() < deadline, "never: the app's answer");
        talk(fx);
        settled = if is_answered(fx) { settled + 1 } else { 0 };
    }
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

/// What the app was told since its `from`th message: each size, and whether
/// it was by hand.
fn told(fx: &Fx, i: usize, from: usize) -> Vec<(u32, u32, bool)> {
    let history = &fx.client(i).history[from..];
    let sized = history.iter().filter_map(|c| Some((c.0?, c.1?, c.2)));
    sized.collect()
}

/// The sizes the app was asked for since its `from`th message, each once: a
/// message that only says something else of the window (that it is no longer
/// tiled) names the size it has.
fn sizes(fx: &Fx, i: usize, from: usize) -> Vec<(u32, u32)> {
    let mut sizes: Vec<_> = told(fx, i, from).iter().map(|c| (c.0, c.1)).collect();
    sizes.dedup();
    sizes
}

/// The size of the app's last picture.
fn drawn(fx: &Fx) -> (f32, f32) {
    let (w, h) = fx.nested.store().borrow().size(WindowId(1)).expect("drawn");
    #[allow(clippy::cast_precision_loss)]
    (w as f32, h as f32)
}

/// Frames until nothing moves and the app has heard where its window is, each
/// checked by `check`, with an app that answers within the frame. In every one its picture is seen at its own size:
/// it is never scaled.
fn frames(fx: &mut Fx, mut check: impl FnMut(&mut Fx, &Seen, usize)) -> Seen {
    let mut still = 0;
    for n in 0..300 {
        answer(fx);
        let seen = frame(fx);
        let (p, own) = (seen.picture, drawn(fx));
        // A picture is whole in real pixels: at a fractional scale that is up
        // to one of them from the whole size its app was asked for.
        let scale = fx.h.app.scale_factor();
        let grain = if scale.fract() == 0.0 {
            0.01
        } else {
            1.0 / scale
        };
        let off = (p.width - own.0).abs().max((p.height - own.1).abs());
        assert!(off < grain, "frame {n}: scaled, {p:?} of {own:?}");
        assert_eq!((p.x, p.y), (seen.content.x, seen.content.y), "frame {n}");
        check(fx, &seen, n);
        // At rest, and the app has heard so and drawn for it.
        still = if fx.h.app.needs_frame() { 0 } else { still + 1 };
        if still >= 2 && n > 20 {
            return seen;
        }
    }
    panic!("it never comes to rest");
}

/// Whether the picture covers the window's content: a picture is whole
/// pixels, and its app is asked for the whole size that covers.
fn covers(seen: &Seen) -> bool {
    let (p, c) = (seen.picture, seen.content);
    p.width > c.width - 0.01 && p.height > c.height - 0.01
}

/// The size of the content of window `id` as the desktop has it, on whatever
/// workspace it is.
fn placed(fx: &Fx, id: SurfaceId) -> (u32, u32) {
    let rect = fx.desktop().surface(id).expect("the window").rect();
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    (
        rect.width.round() as u32,
        (rect.height - TITLE_BAR).round() as u32,
    )
}

/// D119: a change of size is one redraw. Growing, the app draws for its place
/// at once and the frame comes to it; shrinking, it keeps its picture, cut off
/// at the frame, and draws for its place when the window is there. Nothing is
/// scaled, and nothing is bare once its picture is there.
#[test]
fn n238_an_app_draws_once_for_a_change_of_size_and_is_never_scaled() {
    let (mut fx, i, id) = opened((0, 0));
    let from = fx.client(i).history.len();
    command(&mut fx, Command::Fill(id));
    let filled = placed(&fx, id);
    let mut widths = Vec::new();
    frames(&mut fx, |fx, seen, n| {
        // From its first picture on: the app answers within the frame.
        assert!(n < 1 || covers(seen), "frame {n}: {seen:?}");
        assert!(n < 1 || drawn(fx) == (filled.0 as f32, filled.1 as f32));
        widths.push(seen.content.width);
    });
    widths.dedup();
    assert!(widths.len() > 10, "the frame comes to it: {widths:?}");
    assert_eq!(told(&fx, i, from), [(filled.0, filled.1, false)], "once");

    // Back: it keeps its picture until it is there.
    let from = fx.client(i).history.len();
    command(&mut fx, Command::Restore(id));
    let mut kept = 0;
    frames(&mut fx, |fx, seen, n| {
        assert!(covers(seen), "frame {n}: {seen:?}");
        if seen.content.width > 481.0 {
            assert_eq!(drawn(fx), (filled.0 as f32, filled.1 as f32), "frame {n}");
            kept += 1;
        }
    });
    assert!(kept > 10, "on the way: {kept}");
    // It hears at once that it no longer fills the screen, at the size it
    // has, and of its place when it is there.
    assert_eq!(sizes(&fx, i, from), [filled, (480, 300)]);
    assert!(told(&fx, i, from).iter().all(|c| !c.2), "none by hand");
    assert_eq!(drawn(&fx), (480.0, 300.0));
}

/// Turned round half way, a window keeps the picture it has, which covers it,
/// and its app draws again when it is where it goes now.
#[test]
fn n239_a_window_turned_round_half_way_keeps_its_picture() {
    let (mut fx, i, id) = opened((0, 0));
    command(&mut fx, Command::Fill(id));
    for _ in 0..8 {
        answer(&mut fx);
        frame(&mut fx);
    }
    let filled = placed(&fx, id);
    assert_eq!(drawn(&fx), (filled.0 as f32, filled.1 as f32));
    let from = fx.client(i).history.len();
    command(&mut fx, Command::Restore(id));
    frames(&mut fx, |_, seen, n| {
        assert!(covers(seen), "frame {n}: {seen:?}")
    });
    assert_eq!(sizes(&fx, i, from), [filled, (480, 300)]);
}

/// An app that draws no smaller than it likes is cut off at the frame all the
/// way, as it is at rest.
#[test]
fn n240_an_app_with_a_smallest_size_is_cut_off_and_never_scaled() {
    let (mut fx, _, id) = opened((400, 250));
    let to = Rect::new(100.0, 100.0, 300.0, 200.0 + TITLE_BAR);
    command(
        &mut fx,
        Command::Place {
            surface: id,
            rect: to,
        },
    );
    let rest = frames(&mut fx, |_, seen, n| assert!(covers(seen), "frame {n}"));
    assert_eq!((rest.picture.width, rest.picture.height), (400.0, 250.0));
    assert_eq!((rest.content.width, rest.content.height), (300.0, 200.0));
}

/// An app that is slow, or never answers, holds nothing up: the window goes
/// its way with the picture it has, and nothing is drawn once it is there.
#[test]
fn n241_an_app_that_does_not_answer_holds_nothing_up() {
    let (mut fx, i, id) = opened((0, 0));
    fx.clients[i].client.redraw_on_configure(false);
    command(&mut fx, Command::Fill(id));
    let mut drawn_frames = 0;
    while fx.h.app.needs_frame() {
        talk(&mut fx);
        let seen = frame(&mut fx);
        assert_eq!((seen.picture.width, seen.picture.height), (480.0, 300.0));
        drawn_frames += 1;
        assert!(drawn_frames < 60, "frames go on for it");
    }
    assert!(
        part(&fx, "one", &["content"]).width > 1000.0,
        "it has arrived"
    );
    // It hears where its window is now, however late; when it draws for
    // that, its picture is there at its own size.
    let filled = placed(&fx, id);
    fx.until("told where it is", |fx| {
        told(fx, i, 0).last() == Some(&(filled.0, filled.1, false))
    });
    let qh = fx.clients[i].queue.handle();
    fx.clients[i].client.draw_now(&qh);
    fx.until("the new picture", |fx| {
        drawn(fx) == (filled.0 as f32, filled.1 as f32)
    });
}

/// The pointer meets what is seen under it while the window changes size.
#[test]
fn n243_the_pointer_meets_what_is_seen_on_the_way() {
    let (mut fx, i, id) = opened((0, 0));
    command(&mut fx, Command::Fill(id));
    for _ in 0..4 {
        talk(&mut fx);
        frame(&mut fx);
    }
    let seen = frame(&mut fx);
    let at = livspeil_ui_layout::Point::new(seen.content.x + 100.0, seen.content.y + 50.0);
    fx.h.app
        .dispatch(InputEvent::Pointer(livspeil_ui_core::PointerEvent {
            kind: livspeil_ui_core::PointerKind::Move,
            position: at,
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
        (x - 100.0).abs() < 1.5 && (y - 50.0).abs() < 1.5,
        "{x}, {y}"
    );
}

/// By hand nothing changes: each size the pointer gives, then the last, and a
/// picture at its own size also when the edge is let go before the app drew.
#[test]
fn n244_a_window_resized_by_hand_is_asked_as_before_and_never_scaled() {
    let (mut fx, i, _) = opened((0, 0));
    fx.clients[i].client.redraw_on_configure(false);
    let from = fx.client(i).history.len();
    let edge = part(&fx, "one", &["right"]).center();
    fx.h.pointer_down(edge.x, edge.y);
    for k in 1..=6 {
        fx.h.pointer_move(edge.x + 20.0 * k as f32, edge.y);
        talk(&mut fx);
        let seen = frame(&mut fx);
        assert_eq!((seen.picture.width, seen.picture.height), (480.0, 300.0));
    }
    fx.h.pointer_up(edge.x + 120.0, edge.y);
    for n in 0..40 {
        talk(&mut fx);
        let seen = frame(&mut fx);
        assert_eq!(seen.content.width, 600.0, "frame {n}");
        assert_eq!((seen.picture.width, seen.picture.height), (480.0, 300.0));
    }
    // An app that does not answer is told the next size a moment later.
    fx.until("told where it is", |fx| {
        told(fx, i, from).last() == Some(&(600, 300, false))
    });
    let way = told(&fx, i, from);
    let widths: Vec<_> = way.iter().map(|c| (c.0, c.2)).collect();
    assert_eq!(widths.first(), Some(&(500, true)), "{way:?}");
    assert_eq!(widths.last(), Some(&(600, false)), "{way:?}");
    assert!(way.iter().rev().skip(1).all(|c| c.2), "{way:?}");

    // Given up with Escape, it goes back.
    fx.clients[i].client.redraw_on_configure(true);
    let from = fx.client(i).history.len();
    let edge = part(&fx, "one", &["right"]).center();
    fx.h.pointer_down(edge.x, edge.y);
    fx.h.pointer_move(edge.x + 200.0, edge.y);
    fx.until("drawn for it", |fx| drawn(fx) == (800.0, 300.0));
    fx.h.key("escape");
    frames(&mut fx, |_, _, _| {});
    fx.h.pointer_up(edge.x + 200.0, edge.y);
    fx.until("told where it is", |fx| {
        told(fx, i, from).last() == Some(&(600, 300, false))
    });
    // By hand at 800; given up, it keeps that picture on the way back, and
    // draws for where it is when it is there.
    let way = told(&fx, i, from);
    let back = [(800, 300, true), (800, 300, false), (600, 300, false)];
    assert_eq!(way, back);
}

/// A window caught by its title bar on its way stays as large as it is seen:
/// its app is asked for that size, and for the others once it is let go.
#[test]
fn n245_a_window_caught_on_its_way_is_asked_for_the_size_it_is_held_at() {
    let (mut fx, i, id) = opened((0, 0));
    let to = Rect::new(20.0, 60.0, 900.0, 600.0 + TITLE_BAR);
    command(
        &mut fx,
        Command::Place {
            surface: id,
            rect: to,
        },
    );
    for _ in 0..5 {
        talk(&mut fx);
        frame(&mut fx);
    }
    let bar = part(&fx, "one", &[]);
    let (x, y) = (bar.x + 60.0, bar.y + 18.0);
    fx.h.pointer_move(x, y);
    fx.h.pointer_down(x, y);
    fx.h.pointer_move(x + 10.0, y);
    let caught = frame(&mut fx);
    assert!(caught.content.width < 899.0, "on its way: {caught:?}");
    for k in 1..=8 {
        fx.h.pointer_move(x + 10.0 + 5.0 * k as f32, y);
        talk(&mut fx);
        frame(&mut fx);
    }
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let held = (
        caught.content.width.round() as u32,
        caught.content.height.round() as u32,
        false,
    );
    assert_eq!(
        fx.client(i).history.last().map(|c| (c.0, c.1, c.2)),
        Some((Some(held.0), Some(held.1), false))
    );
    fx.until("drawn for it", |fx| {
        drawn(fx) == (held.0 as f32, held.1 as f32)
    });
    let seen = frame(&mut fx);
    assert_eq!(seen.picture.width, seen.content.width.round());
    fx.h.pointer_up(x + 50.0, y);
    let rest = frames(&mut fx, |_, _, _| {});
    assert_eq!((rest.picture.width, rest.picture.height), (900.0, 600.0));
}

/// A window sent to a workspace where it has another size keeps its size and
/// its picture while it leaves; its app hears of the new size when it is there.
#[test]
fn n246_a_window_sent_away_is_asked_for_its_new_size_when_it_is_there() {
    let (mut fx, i, id) = opened((0, 0));
    command(&mut fx, Command::AddWorkspace);
    command(&mut fx, Command::SetLayout(livspeil_desk::Layout::Dwindle));
    command(&mut fx, Command::ShowWorkspace(0));
    frames(&mut fx, |_, _, _| {});
    let from = fx.client(i).history.len();
    command(
        &mut fx,
        Command::ToWorkspace {
            surface: id,
            index: 1,
        },
    );
    let mut leaving = 0;
    for n in 0..60 {
        talk(&mut fx);
        fx.h.step();
        if let Some(el) = fx.h.app.find("leaving:one") {
            leaving += 1;
            let picture = el.child("content").child("wayland").child("picture");
            let seen = fx.h.app.visual_bounds(picture).expect("laid out");
            assert_eq!((seen.width, seen.height), (480.0, 300.0), "frame {n}");
            let sizes = told(&fx, i, from);
            assert!(sizes.iter().all(|c| (c.0, c.1) == (480, 300)), "{sizes:?}");
        }
    }
    assert!(leaving > 5, "{leaving}");
    let tile = placed(&fx, id);
    assert_ne!((tile.0, tile.1), (480, 300));
    assert_eq!(told(&fx, i, from).last(), Some(&(tile.0, tile.1, false)));
}

/// A tile held by its title bar while its place gets smaller keeps its size:
/// its app hears of the new place when it is let go.
#[test]
fn n248_a_held_tile_whose_place_changes_is_asked_when_it_is_let_go() {
    let (mut fx, i, id) = opened((0, 0));
    command(&mut fx, Command::SetLayout(livspeil_desk::Layout::Dwindle));
    frames(&mut fx, |_, _, _| {});
    let whole = placed(&fx, id);
    let bar = part(&fx, "one", &[]);
    let (x, y) = (bar.x + 60.0, bar.y + 18.0);
    fx.h.pointer_move(x, y);
    fx.h.pointer_down(x, y);
    fx.h.pointer_move(x + 10.0, y);
    frame(&mut fx);
    let from = fx.client(i).history.len();
    fx.connect("two");
    fx.until("the other window", |fx| fx.window("two").is_some());
    for _ in 0..10 {
        talk(&mut fx);
        let seen = frame(&mut fx);
        assert_eq!(seen.picture.width, whole.0 as f32, "as it was taken");
    }
    let sizes = told(&fx, i, from);
    assert!(sizes.iter().all(|c| (c.0, c.1) == whole), "{sizes:?}");
    fx.h.pointer_up(x + 10.0, y);
    frames(&mut fx, |_, _, _| {});
    let half = placed(&fx, id);
    assert!(half.0 < whole.0);
    assert_eq!(told(&fx, i, from).last(), Some(&(half.0, half.1, false)));
}

/// On a screen whose size is no whole number of logical pixels an app is asked
/// for whole ones, and its picture is at its own size all the way.
#[test]
fn n249_at_a_fractional_scale_an_app_is_asked_for_whole_pixels() {
    let (mut fx, i, _) = opened((0, 0));
    fx.h.app.set_scale_factor(1.5);
    fx.h.app
        .set_viewport(livspeil_ui_layout::Size::new(2560.0 / 1.5, 1440.0 / 1.5));
    command(&mut fx, Command::SetLayout(livspeil_desk::Layout::Dwindle));
    frames(&mut fx, |_, _, _| {});
    let tile = fx.window("one").expect("the window").rect();
    assert!(tile.width.fract() > 0.5, "no whole number: {tile:?}");
    let from = fx.client(i).history.len();
    command(&mut fx, Command::SetLayout(livspeil_desk::Layout::Floating));
    frames(&mut fx, |_, seen, n| {
        assert!(covers(seen), "frame {n}: {seen:?}")
    });
    assert_eq!(
        sizes(&fx, i, from).len(),
        2,
        "the one it has, then its place"
    );
}

/// A99 with D119: a press in a window that is on its way to another size. Its
/// app has the keyboard before it hears the press, and both from the press
/// itself: no frame is drawn in between.
#[test]
fn n250_a_window_pressed_on_its_way_has_the_keyboard_before_the_press() {
    let (mut fx, i, _) = opened((0, 0));
    command(&mut fx, Command::SetLayout(livspeil_desk::Layout::Dwindle));
    frames(&mut fx, |_, _, _| {});
    let whole = part(&fx, "one", &["content"]).width;
    // Another window opens beside it and takes the keyboard: it shrinks.
    fx.connect("two");
    let deadline = Instant::now() + Duration::from_secs(5);
    while fx.window("two").is_none() || fx.client(i).keyboard_focus {
        assert!(Instant::now() < deadline, "never: the other window");
        talk(&mut fx);
    }
    for _ in 0..3 {
        talk(&mut fx);
        frame(&mut fx);
    }
    let at = part(&fx, "one", &["content", "wayland"]);
    assert!(at.width < whole - 20.0, "it shrinks: {at:?}");
    assert!(fx.h.app.needs_frame(), "and is on its way");
    fx.clients[i].client.heard.clear();
    fx.h.click(at.x + 20.0, at.y + 20.0);
    let pressed = |h: &Heard| matches!(h, Heard::Button { pressed: true, .. });
    while !(fx.client(i).heard.iter().any(pressed) && fx.client(i).keyboard_focus) {
        assert!(
            Instant::now() < deadline,
            "never: the press and the keyboard"
        );
        talk(&mut fx);
    }
    let heard = &fx.client(i).heard;
    let keyboard = heard
        .iter()
        .position(|h| matches!(h, Heard::KeyboardEnter { .. }));
    assert!(
        keyboard.is_some() && keyboard < heard.iter().position(pressed),
        "{heard:?}"
    );
}
