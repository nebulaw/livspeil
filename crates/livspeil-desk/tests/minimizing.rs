// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Windows put away and shown again (plan section Y).

mod common;

use common::{AREA, client, desk, open, rect, user, window};
use livspeil_desk::{
    Actor, Command, Desktop, Event, Layout, Refused, Reply, Request, Rules, SurfaceId, WindowState,
};

fn shown(d: &Desktop) -> Vec<SurfaceId> {
    d.stack().map(livspeil_desk::Surface::id).collect()
}

fn state(d: &Desktop, id: SurfaceId) -> WindowState {
    d.surface(id).expect("the window").state()
}

fn away(d: &Desktop, id: SurfaceId) -> bool {
    d.surface(id).expect("the window").is_minimized()
}

/// Three tiles.
fn tiled() -> (Desktop, [SurfaceId; 3]) {
    let mut d = desk();
    user(&mut d, Command::SetLayout(Layout::Dwindle));
    let ids = ["a", "b", "c"].map(|t| window(&mut d, t, 400.0, 300.0));
    (d, ids)
}

#[test]
fn y01_a_floating_window_goes_and_comes_back_as_it_was() {
    let mut d = desk();
    let a = window(&mut d, "a", 400.0, 300.0);
    let b = window(&mut d, "b", 500.0, 300.0);
    let was = rect(&d, b);
    d.take_events();
    user(&mut d, Command::Minimize(b));
    assert!(away(&d, b));
    assert_eq!((shown(&d), d.focus()), (vec![a], Some(a)));
    assert_eq!(d.minimized().map(|s| s.id()).collect::<Vec<_>>(), [b]);
    let events = d.take_events();
    assert!(events.contains(&Event::Changed(b)) && events.contains(&Event::Focus(Some(a))));
    // Again changes nothing.
    user(&mut d, Command::Minimize(b));
    assert!(d.take_events().is_empty());

    user(&mut d, Command::Focus(b));
    assert!(!away(&d, b));
    assert_eq!((shown(&d), d.focus()), (vec![a, b], Some(b)));
    assert_eq!((rect(&d, b), state(&d, b)), (was, WindowState::Floating));
}

#[test]
fn y02_a_tile_closes_up_and_is_a_tile_again() {
    let (mut d, [a, b, c]) = tiled();
    user(&mut d, Command::Minimize(b));
    let two: Vec<SurfaceId> = d.tiles_on(0).iter().map(|t| t.0).collect();
    assert_eq!(two, [a, c]);
    assert!(
        (rect(&d, c).height - AREA.height).abs() < 40.0,
        "it took the room"
    );
    user(&mut d, Command::Focus(b));
    assert_eq!(state(&d, b), WindowState::Tiled);
    assert_eq!(d.tiles_on(0).len(), 3);
}

#[test]
fn y03_filled_and_fullscreen_windows() {
    let (mut d, [a, _, c]) = tiled();
    user(&mut d, Command::Fill(c));
    user(&mut d, Command::Minimize(c));
    assert_eq!(d.tiles_on(0).len(), 2);
    user(&mut d, Command::Focus(c));
    assert!(matches!(
        state(&d, c),
        WindowState::Filled { tiled: true, .. }
    ));
    assert_eq!((rect(&d, c), d.tiles_on(0).len()), (AREA, 3));
    // Fullscreen is left, so nothing comes back over the whole screen.
    user(&mut d, Command::ToggleFullscreen(a));
    user(&mut d, Command::Minimize(a));
    user(&mut d, Command::Focus(a));
    assert_eq!(state(&d, a), WindowState::Tiled);
}

#[test]
fn y04_the_layout_changes_meanwhile() {
    let (mut d, [_, b, _]) = tiled();
    user(&mut d, Command::Minimize(b));
    user(&mut d, Command::SetLayout(Layout::Floating));
    user(&mut d, Command::Focus(b));
    assert_eq!(state(&d, b), WindowState::Floating);
    user(&mut d, Command::Minimize(b));
    user(&mut d, Command::SetLayout(Layout::Dwindle));
    assert_eq!(d.tiles_on(0).len(), 2, "it takes no room while it is away");
    user(&mut d, Command::Focus(b));
    assert_eq!((state(&d, b), d.tiles_on(0).len()), (WindowState::Tiled, 3));
}

#[test]
fn y05_without_room_for_its_tile_it_floats() {
    let mut d = desk();
    user(&mut d, Command::SetLayout(Layout::Dwindle));
    let a = window(&mut d, "a", 400.0, 300.0);
    user(&mut d, Command::Minimize(a));
    let c = client(&mut d);
    while matches!(
        d.request(
            c,
            Request::OpenWindow {
                title: "more".into(),
                app_id: String::new(),
                size: livspeil_desk::Size::new(300.0, 200.0),
                style: livspeil_desk::WindowStyle::Framed,
            },
        ),
        Ok(Reply::Opened(_))
    ) {}
    user(&mut d, Command::Focus(a));
    assert_eq!((state(&d, a), d.focus()), (WindowState::Floating, Some(a)));
}

#[test]
fn y06_it_stays_on_its_workspace_and_is_shown_there() {
    let mut d = desk();
    let a = window(&mut d, "a", 400.0, 300.0);
    let home = d.surface(a).unwrap().workspace();
    user(&mut d, Command::Minimize(a));
    assert_eq!(d.focus(), None);
    user(&mut d, Command::AddWorkspace);
    window(&mut d, "b", 400.0, 300.0);
    user(&mut d, Command::Focus(a));
    assert_eq!((d.shown_workspace(), d.focus()), (0, Some(a)));
    // Sent, or its workspace removed, it goes along and stays away.
    user(&mut d, Command::Minimize(a));
    let send = |index| Command::ToWorkspace { surface: a, index };
    user(&mut d, send(1));
    assert!(away(&d, a) && d.surface(a).unwrap().workspace() != home);
    user(&mut d, send(0));
    assert!(away(&d, a) && d.surface(a).unwrap().workspace() == home);
    user(&mut d, Command::RemoveWorkspace);
    let s = d.surface(a).unwrap();
    assert!(s.is_minimized() && s.workspace() != home);
    user(&mut d, Command::Focus(a));
    assert_eq!(d.focus(), Some(a));
}

#[test]
fn y07_keys_do_not_find_it_and_commands_on_it_are_refused() {
    let mut d = desk();
    let a = window(&mut d, "a", 400.0, 300.0);
    let b = window(&mut d, "b", 400.0, 300.0);
    user(&mut d, Command::Minimize(a));
    user(&mut d, Command::Cycle { back: false });
    assert_eq!(d.focus(), Some(b));
    for command in [
        Command::Fill(a),
        Command::ToggleFloat(a),
        Command::ToggleFullscreen(a),
        Command::Raise(a),
    ] {
        let refused = d.command(Actor::User, command);
        assert_eq!(refused, Err(Refused::Minimized(a)), "{command:?}");
    }
    user(&mut d, Command::Close(a));
    user(&mut d, Command::ForceClose(a));
    assert!(d.surface(a).is_none());
}

#[test]
fn y08_an_app_puts_its_own_window_away_and_only_asks_to_be_back() {
    let mut d = desk();
    let c = client(&mut d);
    let a = open(&mut d, c, "a", 400.0, 300.0);
    let b = window(&mut d, "b", 400.0, 300.0);
    let ask = |surface, minimized| Request::SetMinimized { surface, minimized };
    assert!(matches!(
        d.request(c, ask(b, true)),
        Err(Refused::NotOwner { .. })
    ));
    d.request(c, ask(a, true)).unwrap();
    assert!(away(&d, a));
    d.request(c, ask(a, false)).unwrap();
    assert!(away(&d, a) && d.surface(a).unwrap().wants_attention());
    assert_eq!(d.focus(), Some(b), "it takes nothing from the person");
    // A game that puts itself away when it loses the keyboard does not.
    user(&mut d, Command::Focus(a));
    user(&mut d, Command::ToggleFullscreen(a));
    assert_eq!(d.request(c, ask(a, true)), Err(Refused::Fullscreen(a)));
    assert!(!away(&d, a));
}

/// A window that is away may be told apart by its new title.
#[test]
fn y10_a_rule_says_how_it_is_when_it_is_shown_again() {
    let rule = |state: &str| {
        let text = format!("[[rule]]\nmatch = {{ title = \"now\" }}\nstate = \"{state}\"\n");
        Rules::parse(&text).unwrap()
    };
    for (first, state, then) in [
        (false, "tiled", WindowState::Tiled),
        (true, "floating", WindowState::Floating),
    ] {
        let mut d = desk();
        d.set_rules(rule(state));
        user(&mut d, Command::SetLayout(Layout::Dwindle));
        let c = client(&mut d);
        let a = open(&mut d, c, "a", 400.0, 300.0);
        window(&mut d, "b", 400.0, 300.0);
        if !first {
            user(&mut d, Command::ToggleFloat(a));
        }
        user(&mut d, Command::Minimize(a));
        let title = "now".to_owned();
        d.request(c, Request::SetTitle { surface: a, title })
            .unwrap();
        assert_eq!(d.tiles_on(0).len(), 1, "{state}: it takes no room");
        user(&mut d, Command::Focus(a));
        assert_eq!(d.surface(a).unwrap().state(), then);
        assert_eq!(d.tiles_on(0).len(), 1 + usize::from(!first));
    }
}

#[test]
fn y09_a_locked_layout_keeps_windows_where_they_are() {
    let mut d = desk();
    let a = window(&mut d, "a", 400.0, 300.0);
    let b = window(&mut d, "b", 400.0, 300.0);
    user(&mut d, Command::Minimize(b));
    d.set_layout_locked(true);
    for command in [Command::Minimize(a), Command::Focus(b)] {
        assert_eq!(d.command(Actor::User, command), Err(Refused::LayoutLocked));
    }
}
