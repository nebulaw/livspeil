// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Dwindle tiling and workspaces (plan sections G and H). The area is
//! 1200 by 800 with 8 px gaps, so tiles lie in (8, 8, 1184, 784).

mod common;

use common::*;
use livspeil_desk::{
    Actor, Command, Direction, Event, Layout, Point, Rect, Refused, WindowState, limits,
};

const FULL: Rect = Rect::new(8.0, 8.0, 1184.0, 784.0);
const LEFT: Rect = Rect::new(8.0, 8.0, 588.0, 784.0);
const RIGHT: Rect = Rect::new(604.0, 8.0, 588.0, 784.0);
const RIGHT_TOP: Rect = Rect::new(604.0, 8.0, 588.0, 388.0);
const RIGHT_BOTTOM: Rect = Rect::new(604.0, 404.0, 588.0, 388.0);

#[test]
fn g01_one_tile_fills_the_area_inside_the_gaps() {
    let mut d = desk();
    let a = window(&mut d, "a", 400.0, 300.0);
    tile(&mut d);
    assert_eq!(state(&d, a), WindowState::Tiled);
    assert_rect(&d, a, FULL);
}

#[test]
fn g02_two_tiles_side_by_side_on_a_wide_area() {
    let mut d = desk();
    let a = window(&mut d, "a", 400.0, 300.0);
    let b = window(&mut d, "b", 400.0, 300.0);
    tile(&mut d);
    assert_rect(&d, a, LEFT);
    assert_rect(&d, b, RIGHT);
}

#[test]
fn g03_a_new_window_splits_the_focused_tile_across_its_longer_side() {
    let mut d = desk();
    let a = window(&mut d, "a", 400.0, 300.0);
    let b = window(&mut d, "b", 400.0, 300.0);
    tile(&mut d);
    assert_eq!(d.focus(), Some(b));
    let c = window(&mut d, "c", 400.0, 300.0);
    assert_rect(&d, a, LEFT);
    assert_rect(&d, b, RIGHT_TOP);
    assert_rect(&d, c, RIGHT_BOTTOM);
}

#[test]
fn g04_closing_a_tile_gives_its_space_back() {
    let mut d = desk();
    window(&mut d, "a", 400.0, 300.0);
    let b = window(&mut d, "b", 400.0, 300.0);
    tile(&mut d);
    let c = window(&mut d, "c", 400.0, 300.0);
    user(&mut d, Command::ForceClose(c));
    assert_rect(&d, b, RIGHT);
}

#[test]
fn g05_swapping_trades_two_tiles() {
    let mut d = desk();
    let a = window(&mut d, "a", 400.0, 300.0);
    let b = window(&mut d, "b", 400.0, 300.0);
    tile(&mut d);
    user(&mut d, Command::Swap(a, b));
    assert_rect(&d, a, RIGHT);
    assert_rect(&d, b, LEFT);
}

#[test]
fn g06_a_nudge_trades_places_with_the_tile_that_way() {
    let mut d = desk();
    let a = window(&mut d, "a", 400.0, 300.0);
    let b = window(&mut d, "b", 400.0, 300.0);
    tile(&mut d);
    user(
        &mut d,
        Command::Nudge {
            surface: a,
            direction: Direction::Right,
        },
    );
    assert_rect(&d, a, RIGHT);
    assert_rect(&d, b, LEFT);
    // Nothing further right: nothing changes.
    user(
        &mut d,
        Command::Nudge {
            surface: a,
            direction: Direction::Right,
        },
    );
    assert_rect(&d, a, RIGHT);
}

#[test]
fn g07_a_tile_that_never_floated_lifts_off_and_tiles_back() {
    let mut d = desk();
    tile(&mut d);
    let a = window(&mut d, "a", 400.0, 300.0);
    let b = window(&mut d, "b", 400.0, 300.0);
    user(&mut d, Command::Focus(a));
    user(&mut d, Command::ToggleFloat(b));
    assert_eq!(state(&d, b), WindowState::Floating);
    // 80% of its tile, centred where it was, and in front.
    assert_rect(&d, b, Rect::new(662.8, 86.4, 470.4, 627.2));
    assert_eq!(shown(&d).last(), Some(&b));
    assert_rect(&d, a, FULL);
    user(&mut d, Command::ToggleFloat(b));
    assert_eq!(state(&d, b), WindowState::Tiled);
    assert_rect(&d, a, LEFT);
    assert_rect(&d, b, RIGHT);
}

#[test]
fn g17_a_tile_that_floated_before_floats_where_it_was() {
    let mut d = desk();
    window(&mut d, "a", 400.0, 300.0);
    let b = window(&mut d, "b", 400.0, 300.0);
    user(
        &mut d,
        Command::Place {
            surface: b,
            rect: Rect::new(50.0, 60.0, 500.0, 350.0),
        },
    );
    tile(&mut d);
    user(&mut d, Command::ToggleFloat(b));
    assert_rect(&d, b, Rect::new(50.0, 60.0, 500.0, 350.0));
}

#[test]
fn g08_resizing_a_tile_moves_the_split_beside_it() {
    let mut d = desk();
    let a = window(&mut d, "a", 400.0, 300.0);
    let b = window(&mut d, "b", 400.0, 300.0);
    tile(&mut d);
    user(
        &mut d,
        Command::Place {
            surface: a,
            rect: Rect::new(8.0, 8.0, 392.0, 784.0),
        },
    );
    assert_rect(&d, a, Rect::new(8.0, 8.0, 392.0, 784.0));
    assert_rect(&d, b, Rect::new(408.0, 8.0, 784.0, 784.0));
}

#[test]
fn g09_a_split_keeps_at_least_a_tenth_on_each_side() {
    let mut d = desk();
    let a = window(&mut d, "a", 400.0, 300.0);
    let b = window(&mut d, "b", 400.0, 300.0);
    tile(&mut d);
    user(
        &mut d,
        Command::Place {
            surface: a,
            rect: Rect::new(8.0, 8.0, 12.0, 784.0),
        },
    );
    assert_rect(&d, a, Rect::new(8.0, 8.0, 117.6, 784.0));
    assert_rect(&d, b, Rect::new(133.6, 8.0, 1058.4, 784.0));
}

#[test]
fn g10_a_side_on_the_edge_of_the_area_has_no_split_and_stays() {
    let mut d = desk();
    let a = window(&mut d, "a", 400.0, 300.0);
    let b = window(&mut d, "b", 400.0, 300.0);
    tile(&mut d);
    user(
        &mut d,
        Command::Place {
            surface: a,
            rect: Rect::new(100.0, 8.0, 496.0, 784.0),
        },
    );
    assert_rect(&d, a, LEFT);
    assert_rect(&d, b, RIGHT);
}

#[test]
fn g11_the_resize_preview_is_what_the_resize_does() {
    let mut d = desk();
    let a = window(&mut d, "a", 400.0, 300.0);
    let b = window(&mut d, "b", 400.0, 300.0);
    tile(&mut d);
    let c = window(&mut d, "c", 400.0, 300.0);
    let to = Rect::new(500.0, 8.0, 692.0, 300.0);
    let preview = d.placed_tiles(b, to).expect("b is a tile");
    user(
        &mut d,
        Command::Place {
            surface: b,
            rect: to,
        },
    );
    for (id, r) in preview {
        assert_rect(&d, id, r);
    }
    assert!(d.placed_tiles(a, to).is_some());
    user(&mut d, Command::ToggleFloat(c));
    assert!(
        d.placed_tiles(c, to).is_none(),
        "a floating window has no tiles"
    );
}

#[test]
fn g12_back_to_floating_returns_windows_where_they_floated() {
    let mut d = desk();
    let a = window(&mut d, "a", 400.0, 300.0);
    let b = window(&mut d, "b", 400.0, 300.0);
    let (ra, rb) = (rect(&d, a), rect(&d, b));
    tile(&mut d);
    user(&mut d, Command::SetLayout(Layout::Floating));
    assert_eq!(
        (state(&d, a), state(&d, b)),
        (WindowState::Floating, WindowState::Floating)
    );
    assert_rect(&d, a, ra);
    assert_rect(&d, b, rb);

    // Windows that never floated stay where their tiles were.
    let mut d = desk();
    tile(&mut d);
    let a = window(&mut d, "a", 400.0, 300.0);
    let b = window(&mut d, "b", 400.0, 300.0);
    user(&mut d, Command::SetLayout(Layout::Floating));
    assert_rect(&d, a, LEFT);
    assert_rect(&d, b, RIGHT);
}

#[test]
fn g13_a_filled_window_joins_the_tiles_and_restores_into_one() {
    let mut d = desk();
    let a = window(&mut d, "a", 400.0, 300.0);
    let b = window(&mut d, "b", 400.0, 300.0);
    user(&mut d, Command::Fill(a));
    tile(&mut d);
    assert!(matches!(
        state(&d, a),
        WindowState::Filled { tiled: true, .. }
    ));
    assert_eq!(rect(&d, a), AREA);
    user(&mut d, Command::Restore(a));
    assert_eq!(state(&d, a), WindowState::Tiled);
    // Tiled back to front: b first, then a, which was in front.
    assert_rect(&d, b, LEFT);
    assert_rect(&d, a, RIGHT);
}

#[test]
fn g14_floating_on_a_floating_workspace_changes_nothing() {
    let mut d = desk();
    let a = window(&mut d, "a", 400.0, 300.0);
    let before = rect(&d, a);
    user(&mut d, Command::ToggleFloat(a));
    assert_eq!((state(&d, a), rect(&d, a)), (WindowState::Floating, before));
}

#[test]
fn g15_with_a_floating_window_focused_a_new_tile_splits_the_last_one() {
    let mut d = desk();
    let a = window(&mut d, "a", 400.0, 300.0);
    let b = window(&mut d, "b", 400.0, 300.0);
    tile(&mut d);
    user(&mut d, Command::ToggleFloat(b));
    assert_eq!(d.focus(), Some(b));
    let c = window(&mut d, "c", 400.0, 300.0);
    assert_rect(&d, a, LEFT);
    assert_rect(&d, c, RIGHT);
}

#[test]
fn g16_only_tiles_of_one_workspace_swap() {
    let mut d = desk();
    let a = window(&mut d, "a", 400.0, 300.0);
    let b = window(&mut d, "b", 400.0, 300.0);
    tile(&mut d);
    user(&mut d, Command::ToggleFloat(b));
    assert_eq!(
        d.command(Actor::User, Command::Swap(a, b)),
        Err(Refused::UnknownSurface(b))
    );
}

#[test]
fn h01_a_new_workspace_is_shown_empty() {
    let mut d = desk();
    window(&mut d, "a", 400.0, 300.0);
    d.take_events();
    user(&mut d, Command::AddWorkspace);
    assert_eq!((d.workspaces().len(), d.shown_workspace()), (2, 1));
    assert!(shown(&d).is_empty());
    assert_eq!(d.focus(), None);
    let events = d.take_events();
    assert!(events.contains(&Event::Workspaces));
    assert!(events.contains(&Event::Focus(None)));
}

#[test]
fn h02_a_removed_workspaces_windows_go_to_its_neighbour() {
    let mut d = desk();
    let a = window(&mut d, "a", 400.0, 300.0);
    user(&mut d, Command::AddWorkspace);
    let b = window(&mut d, "b", 400.0, 300.0);
    user(&mut d, Command::RemoveWorkspace);
    assert_eq!((d.workspaces().len(), d.shown_workspace()), (1, 0));
    // Showing the neighbour gives back its focus, so `a` is in front.
    assert_eq!(shown(&d), [b, a]);

    // The first one's go to the next.
    let mut d = desk();
    let a = window(&mut d, "a", 400.0, 300.0);
    user(&mut d, Command::AddWorkspace);
    let b = window(&mut d, "b", 400.0, 300.0);
    user(&mut d, Command::ShowWorkspace(0));
    user(&mut d, Command::RemoveWorkspace);
    assert_eq!((d.workspaces().len(), d.shown_workspace()), (1, 0));
    let mut both = shown(&d);
    both.sort();
    let mut want = vec![a, b];
    want.sort();
    assert_eq!(both, want);
}

#[test]
fn h03_the_last_workspace_stays() {
    let mut d = desk();
    assert_eq!(
        d.command(Actor::User, Command::RemoveWorkspace),
        Err(Refused::LastWorkspace)
    );
}

#[test]
fn h04_showing_a_workspace_again_gives_back_its_focus() {
    let mut d = desk();
    let a = window(&mut d, "a", 400.0, 300.0);
    window(&mut d, "b", 400.0, 300.0);
    user(&mut d, Command::Focus(a));
    user(&mut d, Command::AddWorkspace);
    let c = window(&mut d, "c", 400.0, 300.0);
    user(&mut d, Command::ShowWorkspace(0));
    assert_eq!(d.focus(), Some(a));
    user(&mut d, Command::ShowWorkspace(1));
    assert_eq!(d.focus(), Some(c));
}

#[test]
fn h05_stepping_through_workspaces_wraps_around() {
    let mut d = desk();
    user(&mut d, Command::AddWorkspace);
    user(&mut d, Command::AddWorkspace);
    assert_eq!(d.shown_workspace(), 2);
    user(&mut d, Command::StepWorkspace { back: false });
    assert_eq!(d.shown_workspace(), 0);
    user(&mut d, Command::StepWorkspace { back: true });
    assert_eq!(d.shown_workspace(), 2);
}

#[test]
fn h06_a_window_sent_away_leaves_and_the_focus_stays_here() {
    let mut d = desk();
    let a = window(&mut d, "a", 400.0, 300.0);
    let b = window(&mut d, "b", 400.0, 300.0);
    user(&mut d, Command::AddWorkspace);
    user(&mut d, Command::ShowWorkspace(0));
    user(
        &mut d,
        Command::ToWorkspace {
            surface: b,
            index: 1,
        },
    );
    assert_eq!(d.shown_workspace(), 0);
    assert_eq!(shown(&d), [a]);
    assert_eq!(d.focus(), Some(a));
    let there: Vec<_> = d.stack_on(1).map(|s| s.id()).collect();
    assert_eq!(there, [b]);
}

#[test]
fn h07_a_window_sent_to_a_tiling_workspace_becomes_a_tile() {
    let mut d = desk();
    let a = window(&mut d, "a", 400.0, 300.0);
    let b = window(&mut d, "b", 400.0, 300.0);
    tile(&mut d);
    user(&mut d, Command::AddWorkspace);
    tile(&mut d);
    user(&mut d, Command::ShowWorkspace(0));
    user(
        &mut d,
        Command::ToWorkspace {
            surface: b,
            index: 1,
        },
    );
    assert_rect(&d, a, FULL);
    assert_eq!(state(&d, b), WindowState::Tiled);
    assert_rect(&d, b, FULL);
}

#[test]
fn h08_a_workspace_that_does_not_exist_is_refused() {
    let mut d = desk();
    let a = window(&mut d, "a", 400.0, 300.0);
    assert_eq!(
        d.command(Actor::User, Command::ShowWorkspace(3)),
        Err(Refused::UnknownWorkspace(3))
    );
    assert_eq!(
        d.command(
            Actor::User,
            Command::ToWorkspace {
                surface: a,
                index: 3
            }
        ),
        Err(Refused::UnknownWorkspace(3))
    );
}

#[test]
fn h09_there_are_at_most_32_workspaces() {
    let mut d = desk();
    for _ in 1..limits::WORKSPACES {
        user(&mut d, Command::AddWorkspace);
    }
    assert_eq!(
        d.command(Actor::User, Command::AddWorkspace),
        Err(Refused::TooManyWorkspaces)
    );
}

#[test]
fn h10_only_shown_windows_are_found_under_the_pointer() {
    let mut d = desk();
    let a = window(&mut d, "a", 400.0, 300.0);
    let b = window(&mut d, "b", 400.0, 300.0);
    let middle = Point::new(600.0, 400.0);
    assert_eq!(d.window_at(middle), Some(b));
    assert_eq!(d.window_at_except(middle, b), Some(a));
    user(&mut d, Command::AddWorkspace);
    user(&mut d, Command::ShowWorkspace(0));
    user(
        &mut d,
        Command::ToWorkspace {
            surface: b,
            index: 1,
        },
    );
    assert_eq!(d.window_at(middle), Some(a));
    assert_eq!(d.window_at(Point::new(5.0, 5.0)), None);
}

#[test]
fn h11_a_new_window_opens_on_the_shown_workspace() {
    let mut d = desk();
    user(&mut d, Command::AddWorkspace);
    let a = window(&mut d, "a", 400.0, 300.0);
    assert_eq!(shown(&d), [a]);
    assert_eq!(d.stack_on(0).count(), 0);
}

#[test]
fn h12_tiles_moved_to_a_floating_workspace_float_where_they_were() {
    // Windows that floated before go back there.
    let mut d = desk();
    let a = window(&mut d, "a", 400.0, 300.0);
    user(&mut d, Command::AddWorkspace);
    let b = window(&mut d, "b", 400.0, 300.0);
    let rb = rect(&d, b);
    window(&mut d, "c", 400.0, 300.0);
    tile(&mut d);
    user(&mut d, Command::RemoveWorkspace);
    assert_eq!(shown(&d).len(), 3);
    assert_eq!(state(&d, a), WindowState::Floating);
    assert_rect(&d, b, rb);

    // Windows born as tiles keep their tiles' places: none closes up as
    // the others leave.
    let mut d = desk();
    window(&mut d, "a", 400.0, 300.0);
    user(&mut d, Command::AddWorkspace);
    tile(&mut d);
    let b = window(&mut d, "b", 400.0, 300.0);
    let c = window(&mut d, "c", 400.0, 300.0);
    user(&mut d, Command::RemoveWorkspace);
    for w in [b, c] {
        assert_eq!(state(&d, w), WindowState::Floating);
    }
    assert_rect(&d, b, LEFT);
    assert_rect(&d, c, RIGHT);
}

#[test]
fn h13_focusing_a_window_on_another_workspace_shows_that_workspace() {
    let mut d = desk();
    let a = window(&mut d, "a", 400.0, 300.0);
    user(&mut d, Command::AddWorkspace);
    window(&mut d, "b", 400.0, 300.0);
    user(&mut d, Command::Focus(a));
    assert_eq!(d.shown_workspace(), 0);
    assert_eq!(d.focus(), Some(a));
}

#[test]
fn h14_a_window_sent_to_the_shown_empty_workspace_takes_the_focus() {
    let mut d = desk();
    let a = window(&mut d, "a", 400.0, 300.0);
    user(&mut d, Command::AddWorkspace);
    assert_eq!(d.focus(), None);
    // From the hidden workspace to the shown one.
    user(
        &mut d,
        Command::ToWorkspace {
            surface: a,
            index: 1,
        },
    );
    assert_eq!(shown(&d), [a]);
    assert_eq!(d.focus(), Some(a));
}
