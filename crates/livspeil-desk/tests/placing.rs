// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Focus, moving floating windows, filling and arrangements (plan sections
//! D to F).

mod common;

use common::*;
use livspeil_desk::{
    Actor, Arrangement, Command, Desktop, Direction, Event, Point, Rect, Refused, SurfaceId,
    WindowState, limits,
};

/// Put `id` at `r` as the person would by dragging and resizing.
fn place(d: &mut Desktop, id: SurfaceId, r: Rect) {
    user(
        d,
        Command::Place {
            surface: id,
            rect: r,
        },
    );
}

#[test]
fn d01_focusing_a_window_brings_it_to_the_front() {
    let mut d = desk();
    let a = window(&mut d, "a", 400.0, 300.0);
    let b = window(&mut d, "b", 400.0, 300.0);
    user(&mut d, Command::Focus(a));
    assert_eq!(d.focus(), Some(a));
    assert_eq!(shown(&d), [b, a]);
}

#[test]
fn d02_closing_the_focused_window_gives_the_focus_to_the_front_one() {
    let mut d = desk();
    let a = window(&mut d, "a", 400.0, 300.0);
    let b = window(&mut d, "b", 400.0, 300.0);
    let c = window(&mut d, "c", 400.0, 300.0);
    user(&mut d, Command::Focus(a));
    user(&mut d, Command::ForceClose(a));
    assert_eq!(d.focus(), Some(c));
    user(&mut d, Command::ForceClose(c));
    assert_eq!(d.focus(), Some(b));
    d.take_events();
    user(&mut d, Command::ForceClose(b));
    assert_eq!(d.focus(), None);
    assert!(d.take_events().contains(&Event::Focus(None)));
}

/// Three windows: `a` on the left, `b` straight to its right and far,
/// `c` up and to the right and nearer.
fn three(d: &mut Desktop) -> (SurfaceId, SurfaceId, SurfaceId) {
    let a = window(d, "a", 200.0, 200.0);
    let b = window(d, "b", 200.0, 200.0);
    let c = window(d, "c", 200.0, 200.0);
    place(d, a, Rect::new(0.0, 300.0, 200.0, 200.0));
    place(d, b, Rect::new(600.0, 300.0, 200.0, 200.0));
    place(d, c, Rect::new(300.0, 0.0, 200.0, 200.0));
    user(d, Command::Focus(a));
    (a, b, c)
}

#[test]
fn d03_focus_moves_to_the_nearest_window_that_way_straight_ahead_first() {
    let mut d = desk();
    let (_, b, c) = three(&mut d);
    user(&mut d, Command::FocusToward(Direction::Right));
    assert_eq!(
        d.focus(),
        Some(b),
        "straight ahead wins over nearer at a slant"
    );
    let a = shown(&d)[0];
    user(&mut d, Command::Focus(a));
    user(&mut d, Command::FocusToward(Direction::Up));
    assert_eq!(d.focus(), Some(c));
}

#[test]
fn d04_with_no_window_that_way_the_focus_stays() {
    let mut d = desk();
    let (a, _, _) = three(&mut d);
    user(&mut d, Command::FocusToward(Direction::Left));
    assert_eq!(d.focus(), Some(a));
    user(&mut d, Command::FocusToward(Direction::Down));
    assert_eq!(d.focus(), Some(a));
}

#[test]
fn d05_shown_windows_are_never_left_without_focus_and_an_empty_desktop_has_none() {
    let mut d = desk();
    user(&mut d, Command::FocusToward(Direction::Right));
    assert_eq!(d.focus(), None);
    let bg = background(&mut d);
    let a = open(&mut d, bg, "a", 300.0, 200.0);
    let bg2 = background(&mut d);
    let b = open(&mut d, bg2, "b", 300.0, 200.0);
    // a took the focus from no one; b only asked for attention.
    assert_eq!(d.focus(), Some(a));
    user(&mut d, Command::ForceClose(a));
    assert_eq!(d.focus(), Some(b));
}

#[test]
fn d06_cycling_brings_the_backmost_window_forward() {
    let mut d = desk();
    let a = window(&mut d, "a", 300.0, 200.0);
    let b = window(&mut d, "b", 300.0, 200.0);
    let c = window(&mut d, "c", 300.0, 200.0);
    user(&mut d, Command::Cycle { back: false });
    assert_eq!((d.focus(), shown(&d)), (Some(a), vec![b, c, a]));
    user(&mut d, Command::Cycle { back: false });
    assert_eq!((d.focus(), shown(&d)), (Some(b), vec![c, a, b]));
    user(&mut d, Command::Cycle { back: false });
    assert_eq!(d.focus(), Some(c));
}

#[test]
fn d07_cycling_back_sends_the_focused_window_to_the_back() {
    let mut d = desk();
    let a = window(&mut d, "a", 300.0, 200.0);
    let b = window(&mut d, "b", 300.0, 200.0);
    let c = window(&mut d, "c", 300.0, 200.0);
    user(&mut d, Command::Cycle { back: true });
    assert_eq!((d.focus(), shown(&d)), (Some(b), vec![c, a, b]));
}

#[test]
fn d08_cycling_one_window_changes_nothing() {
    let mut d = desk();
    let a = window(&mut d, "a", 300.0, 200.0);
    user(&mut d, Command::Cycle { back: false });
    user(&mut d, Command::Cycle { back: true });
    assert_eq!((d.focus(), shown(&d)), (Some(a), vec![a]));
}

#[test]
fn d09_focusing_a_window_clears_its_attention() {
    let mut d = desk();
    window(&mut d, "a", 300.0, 200.0);
    let bg = background(&mut d);
    let b = open(&mut d, bg, "b", 300.0, 200.0);
    assert!(d.surface(b).unwrap().wants_attention());
    user(&mut d, Command::Focus(b));
    assert!(!d.surface(b).unwrap().wants_attention());
}

#[test]
fn e01_a_moved_window_can_always_be_grabbed_again() {
    let mut d = desk();
    let w = window(&mut d, "w", 400.0, 300.0);
    user(
        &mut d,
        Command::Move {
            surface: w,
            to: Point::new(-5000.0, -5000.0),
        },
    );
    let keep = limits::KEEP_VISIBLE;
    assert_rect(&d, w, Rect::new(keep - 400.0, 0.0, 400.0, 300.0));
    user(
        &mut d,
        Command::Move {
            surface: w,
            to: Point::new(5000.0, 5000.0),
        },
    );
    assert_rect(
        &d,
        w,
        Rect::new(1200.0 - keep, 800.0 - limits::KEEP_TITLE, 400.0, 300.0),
    );
}

#[test]
fn e02_filled_and_tiled_windows_are_not_moved_and_nan_is_refused() {
    let mut d = desk();
    let w = window(&mut d, "w", 400.0, 300.0);
    let nan = Point::new(f32::NAN, 0.0);
    assert_eq!(
        d.command(
            Actor::User,
            Command::Move {
                surface: w,
                to: nan
            }
        ),
        Err(Refused::InvalidGeometry)
    );
    user(&mut d, Command::Fill(w));
    let to = Point::new(10.0, 10.0);
    assert_eq!(
        d.command(Actor::User, Command::Move { surface: w, to }),
        Err(Refused::Filled(w))
    );
    user(&mut d, Command::Restore(w));
    tile(&mut d);
    assert_eq!(
        d.command(Actor::User, Command::Move { surface: w, to }),
        Err(Refused::Tiled(w))
    );
}

#[test]
fn e03_reachable_says_where_a_move_ends() {
    let mut d = desk();
    let w = window(&mut d, "w", 400.0, 300.0);
    for to in [
        Point::new(-900.0, 40.0),
        Point::new(300.0, 790.0),
        Point::new(50.0, 60.0),
    ] {
        let said = d.reachable(w, to).unwrap();
        user(&mut d, Command::Move { surface: w, to });
        assert_eq!(rect(&d, w).origin(), said);
    }
}

#[test]
fn e04_placing_fits_the_size_between_the_smallest_window_and_the_area() {
    let mut d = desk();
    let w = window(&mut d, "w", 400.0, 300.0);
    place(&mut d, w, Rect::new(10.0, 10.0, 50.0, 50.0));
    assert_rect(&d, w, Rect::new(10.0, 10.0, 200.0, 120.0));
    place(&mut d, w, Rect::new(0.0, 0.0, 3000.0, 3000.0));
    assert_rect(&d, w, AREA);
    assert_eq!(state(&d, w), WindowState::Floating);
}

#[test]
fn e05_a_nudge_moves_64_pixels_and_stops_at_the_edge() {
    let mut d = desk();
    let w = window(&mut d, "w", 400.0, 300.0);
    let start = rect(&d, w);
    user(
        &mut d,
        Command::Nudge {
            surface: w,
            direction: Direction::Right,
        },
    );
    assert_eq!(rect(&d, w).x, start.x + 64.0);
    user(
        &mut d,
        Command::Nudge {
            surface: w,
            direction: Direction::Down,
        },
    );
    assert_eq!(rect(&d, w).y, start.y + 64.0);
    for _ in 0..100 {
        user(
            &mut d,
            Command::Nudge {
                surface: w,
                direction: Direction::Up,
            },
        );
    }
    assert_eq!(rect(&d, w).y, 0.0);
}

#[test]
fn e06_placing_a_filled_window_makes_it_float_there() {
    let mut d = desk();
    let w = window(&mut d, "w", 400.0, 300.0);
    user(&mut d, Command::Fill(w));
    place(&mut d, w, Rect::new(100.0, 100.0, 500.0, 400.0));
    assert_eq!(state(&d, w), WindowState::Floating);
    assert_rect(&d, w, Rect::new(100.0, 100.0, 500.0, 400.0));
}

#[test]
fn f01_fill_takes_the_area_and_restore_returns() {
    let mut d = desk();
    let w = window(&mut d, "w", 400.0, 300.0);
    let before = rect(&d, w);
    user(&mut d, Command::Fill(w));
    assert_eq!(rect(&d, w), AREA);
    assert!(d.surface(w).unwrap().is_filled());
    user(&mut d, Command::Restore(w));
    assert_eq!(rect(&d, w), before);
    assert_eq!(state(&d, w), WindowState::Floating);
}

#[test]
fn f02_toggle_fill_twice_is_where_it_was() {
    let mut d = desk();
    let w = window(&mut d, "w", 400.0, 300.0);
    let before = rect(&d, w);
    user(&mut d, Command::ToggleFill(w));
    user(&mut d, Command::ToggleFill(w));
    assert_eq!(rect(&d, w), before);
}

#[test]
fn f03_a_filled_window_comes_to_the_front() {
    let mut d = desk();
    let a = window(&mut d, "a", 400.0, 300.0);
    let b = window(&mut d, "b", 400.0, 300.0);
    user(&mut d, Command::Fill(a));
    assert_eq!(shown(&d), [b, a]);
}

#[test]
fn f04_halves_and_quarters_leave_8_pixel_gaps() {
    let mut d = desk();
    let w = window(&mut d, "w", 400.0, 300.0);
    let cases = [
        (Arrangement::LeftHalf, Rect::new(8.0, 8.0, 588.0, 784.0)),
        (Arrangement::RightHalf, Rect::new(604.0, 8.0, 588.0, 784.0)),
        (Arrangement::TopLeft, Rect::new(8.0, 8.0, 588.0, 388.0)),
        (Arrangement::TopRight, Rect::new(604.0, 8.0, 588.0, 388.0)),
        (Arrangement::BottomLeft, Rect::new(8.0, 404.0, 588.0, 388.0)),
        (
            Arrangement::BottomRight,
            Rect::new(604.0, 404.0, 588.0, 388.0),
        ),
    ];
    for (to, want) in cases {
        user(&mut d, Command::Arrange { surface: w, to });
        assert_rect(&d, w, want);
        assert_eq!(state(&d, w), WindowState::Floating);
    }
}

#[test]
fn f05_centre_keeps_the_size() {
    let mut d = desk();
    let w = window(&mut d, "w", 400.0, 300.0);
    place(&mut d, w, Rect::new(0.0, 0.0, 400.0, 300.0));
    user(
        &mut d,
        Command::Arrange {
            surface: w,
            to: Arrangement::Centre,
        },
    );
    assert_rect(&d, w, Rect::new(400.0, 250.0, 400.0, 300.0));
}

#[test]
fn f06_centring_a_filled_window_uses_its_size_before_filling() {
    let mut d = desk();
    let w = window(&mut d, "w", 400.0, 300.0);
    user(&mut d, Command::Fill(w));
    user(
        &mut d,
        Command::Arrange {
            surface: w,
            to: Arrangement::Centre,
        },
    );
    assert_rect(&d, w, Rect::new(400.0, 250.0, 400.0, 300.0));
    assert_eq!(state(&d, w), WindowState::Floating);
}

#[test]
fn f07_arranging_a_tile_floats_it_and_the_others_close_up() {
    let mut d = desk();
    let a = window(&mut d, "a", 400.0, 300.0);
    let b = window(&mut d, "b", 400.0, 300.0);
    tile(&mut d);
    user(
        &mut d,
        Command::Arrange {
            surface: a,
            to: Arrangement::RightHalf,
        },
    );
    assert_eq!(state(&d, a), WindowState::Floating);
    assert_rect(&d, a, Rect::new(604.0, 8.0, 588.0, 784.0));
    assert_rect(&d, b, Rect::new(8.0, 8.0, 1184.0, 784.0));
}

#[test]
fn f08_a_filled_tile_returns_to_its_tile() {
    let mut d = desk();
    let a = window(&mut d, "a", 400.0, 300.0);
    window(&mut d, "b", 400.0, 300.0);
    tile(&mut d);
    let tile_rect = rect(&d, a);
    user(&mut d, Command::Fill(a));
    assert_eq!(rect(&d, a), AREA);
    user(&mut d, Command::Restore(a));
    assert_eq!(state(&d, a), WindowState::Tiled);
    assert_rect(&d, a, tile_rect);
}

#[test]
fn e07_the_keyboard_resizes_a_floating_window_by_one_edge() {
    let mut d = desk();
    let w = window(&mut d, "w", 400.0, 300.0);
    user(
        &mut d,
        Command::Place {
            surface: w,
            rect: Rect::new(100.0, 100.0, 400.0, 300.0),
        },
    );
    let resize = |d: &mut Desktop, side, by| {
        user(
            d,
            Command::Resize {
                surface: w,
                side,
                by,
            },
        );
    };
    resize(&mut d, Direction::Right, 64.0);
    assert_rect(&d, w, Rect::new(100.0, 100.0, 464.0, 300.0));
    resize(&mut d, Direction::Left, 64.0);
    assert_rect(&d, w, Rect::new(36.0, 100.0, 528.0, 300.0));
    resize(&mut d, Direction::Up, -64.0);
    assert_rect(&d, w, Rect::new(36.0, 164.0, 528.0, 236.0));
    resize(&mut d, Direction::Down, 64.0);
    assert_rect(&d, w, Rect::new(36.0, 164.0, 528.0, 300.0));
    // The other edge stays when the smallest size stops it.
    resize(&mut d, Direction::Left, -1000.0);
    assert_rect(&d, w, Rect::new(364.0, 164.0, 200.0, 300.0));
    // At most the area tall; its top stays where it was, within reach.
    resize(&mut d, Direction::Down, 5000.0);
    assert_rect(&d, w, Rect::new(364.0, 164.0, 200.0, 800.0));
    // Growing up past the top keeps the title bar on the area.
    resize(&mut d, Direction::Down, -600.0);
    assert_rect(&d, w, Rect::new(364.0, 164.0, 200.0, 200.0));
    resize(&mut d, Direction::Up, 5000.0);
    assert_rect(&d, w, Rect::new(364.0, 0.0, 200.0, 800.0));
}

#[test]
fn e08_the_keyboard_cannot_resize_a_filled_window_or_by_nan() {
    let mut d = desk();
    let w = window(&mut d, "w", 400.0, 300.0);
    let before = rect(&d, w);
    let r = d.command(
        Actor::User,
        Command::Resize {
            surface: w,
            side: Direction::Right,
            by: f32::NAN,
        },
    );
    assert_eq!(r, Err(Refused::InvalidGeometry));
    assert_eq!(rect(&d, w), before);
    user(&mut d, Command::Fill(w));
    let r = d.command(
        Actor::User,
        Command::Resize {
            surface: w,
            side: Direction::Right,
            by: 10.0,
        },
    );
    assert_eq!(r, Err(Refused::Filled(w)));
    assert_eq!(rect(&d, w), AREA);
}

/// The output: the area and a 20 px strip above it.
const OUTPUT: Rect = Rect::new(0.0, -20.0, 1200.0, 820.0);

/// Ask, as `surface`'s client, to be fullscreen or not.
fn ask_fullscreen(
    d: &mut Desktop,
    surface: SurfaceId,
    fullscreen: bool,
) -> Result<livspeil_desk::Reply, Refused> {
    let owner = d.surface(surface).expect("the window").owner();
    d.request(
        owner,
        livspeil_desk::Request::SetFullscreen {
            surface,
            fullscreen,
        },
    )
}

fn full_desk() -> Desktop {
    let mut d = desk();
    d.set_output(OUTPUT).expect("an output");
    d
}

#[test]
fn f09_a_focused_window_goes_fullscreen_over_the_output_and_comes_back() {
    let mut d = full_desk();
    let a = window(&mut d, "a", 400.0, 300.0);
    let b = window(&mut d, "b", 500.0, 300.0);
    user(&mut d, Command::Focus(a));
    let was = rect(&d, a);
    ask_fullscreen(&mut d, a, true).expect("fullscreen");
    assert!(d.surface(a).is_some_and(|s| s.is_fullscreen()));
    assert_eq!(rect(&d, a), OUTPUT, "the strip included");
    assert_eq!(shown(&d), [b, a], "in front");
    assert_eq!(d.focus(), Some(a));
    assert_eq!(d.window_at(Point::new(600.0, -10.0)), Some(a));
    // Asking again changes nothing.
    ask_fullscreen(&mut d, a, true).expect("again");
    assert_eq!(rect(&d, a), OUTPUT);
    ask_fullscreen(&mut d, a, false).expect("back");
    assert_eq!(state(&d, a), WindowState::Floating);
    assert_eq!(rect(&d, a), was);
}

#[test]
fn f10_a_window_without_the_focus_cannot_go_fullscreen() {
    let mut d = full_desk();
    let a = window(&mut d, "a", 400.0, 300.0);
    let _b = window(&mut d, "b", 400.0, 300.0);
    let was = rect(&d, a);
    assert_eq!(ask_fullscreen(&mut d, a, true), Err(Refused::NotFocused(a)));
    assert_eq!(state(&d, a), WindowState::Floating);
    assert_eq!(rect(&d, a), was);
    // Leaving when it is not fullscreen changes nothing.
    d.take_events();
    ask_fullscreen(&mut d, a, false).expect("nothing to leave");
    assert!(d.take_events().is_empty());
}

#[test]
fn f11_a_fullscreen_tile_keeps_its_tile_and_the_others_stay() {
    let mut d = full_desk();
    let a = window(&mut d, "a", 400.0, 300.0);
    let b = window(&mut d, "b", 400.0, 300.0);
    tile(&mut d);
    user(&mut d, Command::Focus(a));
    let (ta, tb) = (rect(&d, a), rect(&d, b));
    ask_fullscreen(&mut d, a, true).expect("fullscreen");
    assert_eq!(rect(&d, a), OUTPUT);
    assert_rect(&d, b, tb);
    assert_eq!(d.tiles_on(0).len(), 2, "its tile is kept, empty");
    ask_fullscreen(&mut d, a, false).expect("back");
    assert_eq!(state(&d, a), WindowState::Tiled);
    assert_rect(&d, a, ta);
    assert_rect(&d, b, tb);
}

#[test]
fn f12_a_filled_window_fills_again_after_fullscreen() {
    let mut d = full_desk();
    let a = window(&mut d, "a", 400.0, 300.0);
    let was = rect(&d, a);
    user(&mut d, Command::Fill(a));
    user(&mut d, Command::ToggleFullscreen(a));
    assert_eq!(rect(&d, a), OUTPUT);
    user(&mut d, Command::ToggleFullscreen(a));
    assert!(d.surface(a).is_some_and(|s| s.is_filled()));
    assert_eq!(rect(&d, a), AREA);
    user(&mut d, Command::Restore(a));
    assert_eq!(rect(&d, a), was);
}

#[test]
fn f13_the_focus_going_to_another_window_ends_fullscreen() {
    let mut d = full_desk();
    let a = window(&mut d, "a", 400.0, 300.0);
    let b = window(&mut d, "b", 400.0, 300.0);
    // A window that starts by itself opens behind, without the focus.
    let c = common::background(&mut d);
    user(&mut d, Command::ToggleFullscreen(b));
    let late = common::open(&mut d, c, "late", 300.0, 200.0);
    assert_eq!(d.focus(), Some(b));
    assert_eq!(shown(&d).last(), Some(&b));
    assert!(shown(&d).contains(&late));
    // The person focuses another: what has the keyboard is seen.
    user(&mut d, Command::Focus(a));
    assert!(!d.surface(b).is_some_and(|s| s.is_fullscreen()));
    // A window the person starts takes the focus, so the same.
    user(&mut d, Command::ToggleFullscreen(a));
    let n = window(&mut d, "new", 300.0, 200.0);
    assert_eq!(d.focus(), Some(n));
    assert!(!d.surface(a).is_some_and(|s| s.is_fullscreen()));
    // Cycling back leaves it too.
    user(&mut d, Command::ToggleFullscreen(n));
    user(&mut d, Command::Cycle { back: true });
    assert!(!d.surface(n).is_some_and(|s| s.is_fullscreen()));
}

#[test]
fn f14_one_fullscreen_window_per_workspace_and_it_has_the_focus_back() {
    let mut d = full_desk();
    let a = window(&mut d, "a", 400.0, 300.0);
    let b = window(&mut d, "b", 400.0, 300.0);
    user(&mut d, Command::ToggleFullscreen(a));
    user(&mut d, Command::ToggleFullscreen(b));
    assert!(!d.surface(a).is_some_and(|s| s.is_fullscreen()));
    assert!(d.surface(b).is_some_and(|s| s.is_fullscreen()));
    user(&mut d, Command::AddWorkspace);
    let other = window(&mut d, "other", 400.0, 300.0);
    user(&mut d, Command::ToggleFullscreen(other));
    assert!(
        d.surface(other).is_some_and(|s| s.is_fullscreen()),
        "one each"
    );
    user(&mut d, Command::ShowWorkspace(0));
    assert_eq!(d.focus(), Some(b));
    assert!(d.surface(b).is_some_and(|s| s.is_fullscreen()));
}

#[test]
fn f15_a_fullscreen_window_is_placed_by_nothing_else() {
    let mut d = full_desk();
    let a = window(&mut d, "a", 400.0, 300.0);
    user(&mut d, Command::ToggleFullscreen(a));
    let refused = [
        Command::Move {
            surface: a,
            to: Point::new(10.0, 10.0),
        },
        Command::Place {
            surface: a,
            rect: Rect::new(10.0, 10.0, 300.0, 300.0),
        },
        Command::Arrange {
            surface: a,
            to: Arrangement::LeftHalf,
        },
        Command::Resize {
            surface: a,
            side: Direction::Right,
            by: 64.0,
        },
        Command::Nudge {
            surface: a,
            direction: Direction::Left,
        },
        Command::Fill(a),
        Command::ToggleFill(a),
        Command::ToggleFloat(a),
    ];
    for cmd in refused {
        assert_eq!(
            d.command(Actor::User, cmd),
            Err(Refused::Fullscreen(a)),
            "{cmd:?}"
        );
        assert_eq!(rect(&d, a), OUTPUT);
    }
    // Restore ends it.
    user(&mut d, Command::Restore(a));
    assert_eq!(state(&d, a), WindowState::Floating);
    // Sent to another workspace, it leaves fullscreen.
    user(&mut d, Command::ToggleFullscreen(a));
    user(&mut d, Command::AddWorkspace);
    user(&mut d, Command::ShowWorkspace(0));
    user(
        &mut d,
        Command::ToWorkspace {
            surface: a,
            index: 1,
        },
    );
    assert_eq!(state(&d, a), WindowState::Floating);
}

#[test]
fn f16_fullscreen_follows_the_output_not_the_area() {
    let mut d = full_desk();
    let a = window(&mut d, "a", 400.0, 300.0);
    user(&mut d, Command::ToggleFullscreen(a));
    d.set_area(Rect::new(0.0, 0.0, 1000.0, 700.0))
        .expect("area");
    assert_eq!(rect(&d, a), OUTPUT);
    let bigger = Rect::new(0.0, -20.0, 1400.0, 920.0);
    d.set_output(bigger).expect("output");
    assert_eq!(rect(&d, a), bigger);
    assert_eq!(
        d.set_output(Rect::new(0.0, 0.0, f32::NAN, 1.0)),
        Err(Refused::InvalidGeometry)
    );
}

/// Close window `id` the way its client does.
fn close(d: &mut Desktop, id: SurfaceId) {
    let owner = d.surface(id).expect("the window").owner();
    d.request(owner, livspeil_desk::Request::Destroy(id))
        .expect("destroy");
}

#[test]
fn p01_a_window_opens_at_its_apps_last_floating_size_centred() {
    let mut d = desk();
    let a = window(&mut d, "editor", 400.0, 300.0);
    place(&mut d, a, Rect::new(30.0, 40.0, 700.0, 500.0));
    close(&mut d, a);
    // The app asks for its old size; the desk opens it as it last floated,
    // centred (the default position).
    let b = window(&mut d, "editor", 400.0, 300.0);
    assert_rect(&d, b, Rect::new(250.0, 150.0, 700.0, 500.0));
    // Another app is not affected.
    let c = window(&mut d, "other", 400.0, 300.0);
    assert_eq!(rect(&d, c).size(), livspeil_desk::Size::new(400.0, 300.0));
}

#[test]
fn p02_a_window_can_open_where_its_app_last_floated() {
    let mut d = desk();
    d.set_rules(rules("open_position = \"remembered\""));
    let a = window(&mut d, "editor", 400.0, 300.0);
    place(&mut d, a, Rect::new(30.0, 40.0, 700.0, 500.0));
    close(&mut d, a);
    let b = window(&mut d, "editor", 400.0, 300.0);
    assert_rect(&d, b, Rect::new(30.0, 40.0, 700.0, 500.0));
}

#[test]
fn p03_with_sizes_not_remembered_a_window_opens_at_the_size_it_asks() {
    let mut d = desk();
    d.set_rules(rules("remember_size = false"));
    let a = window(&mut d, "editor", 400.0, 300.0);
    place(&mut d, a, Rect::new(30.0, 40.0, 700.0, 500.0));
    close(&mut d, a);
    let b = window(&mut d, "editor", 400.0, 300.0);
    assert_rect(&d, b, Rect::new(400.0, 250.0, 400.0, 300.0));
}

#[test]
fn p04_a_tile_is_not_remembered_as_its_apps_size() {
    let mut d = desk();
    user(&mut d, Command::SetLayout(livspeil_desk::Layout::Dwindle));
    let a = window(&mut d, "editor", 400.0, 300.0);
    window(&mut d, "other", 400.0, 300.0);
    close(&mut d, a);
    user(&mut d, Command::SetLayout(livspeil_desk::Layout::Floating));
    let b = window(&mut d, "editor", 400.0, 300.0);
    assert_eq!(rect(&d, b).size(), livspeil_desk::Size::new(400.0, 300.0));
}

#[test]
fn p05_places_carry_over_to_another_desktop() {
    let mut d = desk();
    let a = window(&mut d, "editor", 400.0, 300.0);
    place(&mut d, a, Rect::new(30.0, 40.0, 700.0, 500.0));
    let saved = d.places().to_toml();
    let mut next = desk();
    next.set_places(livspeil_desk::Places::parse(&saved));
    let b = window(&mut next, "editor", 400.0, 300.0);
    assert_eq!(
        rect(&next, b).size(),
        livspeil_desk::Size::new(700.0, 500.0)
    );
}

fn rules(text: &str) -> livspeil_desk::Rules {
    livspeil_desk::Rules::parse(text).unwrap_or_else(|e| panic!("{e}"))
}

/// While the layout is locked the person's layout commands are refused
/// and change nothing; focus and stacking still work, and a client's own
/// request for a size still applies. Unlocked, the same command works.
#[test]
fn d10_a_locked_layout_refuses_the_persons_layout_commands() {
    let mut d = desk();
    let c = client(&mut d);
    let a = open(&mut d, c, "a", 400.0, 300.0);
    let b = open(&mut d, c, "b", 400.0, 300.0);
    let before = (rect(&d, a), rect(&d, b));
    d.set_layout_locked(true);
    assert!(d.layout_locked());
    let refused = [
        Command::Move {
            surface: a,
            to: Point::new(10.0, 10.0),
        },
        Command::Place {
            surface: a,
            rect: Rect::new(0.0, 0.0, 500.0, 500.0),
        },
        Command::Nudge {
            surface: a,
            direction: Direction::Right,
        },
        Command::Fill(a),
        Command::ToggleFloat(a),
        Command::Swap(a, b),
    ];
    for command in refused {
        assert_eq!(
            d.command(Actor::User, command),
            Err(Refused::LayoutLocked),
            "{command:?}"
        );
    }
    assert_eq!((rect(&d, a), rect(&d, b)), before, "nothing moved");
    assert_eq!(state(&d, a), WindowState::Floating);
    user(&mut d, Command::Focus(a));
    assert_eq!(d.focus(), Some(a));
    d.request(
        c,
        livspeil_desk::Request::AskSize {
            surface: b,
            size: livspeil_desk::Size::new(600.0, 400.0),
        },
    )
    .unwrap();
    assert_eq!(rect(&d, b).size(), livspeil_desk::Size::new(600.0, 400.0));
    d.set_layout_locked(false);
    user(&mut d, Command::Fill(a));
    assert!(matches!(state(&d, a), WindowState::Filled { .. }));
}
