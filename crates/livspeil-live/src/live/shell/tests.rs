// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

use livspeil_desk::{
    Arrangement, Direction, Launch, Layout, MenuPlace, Point, Rect, Refused, Request, Size,
};
use livspeil_shell_messages::{Heard, window_entries};
use livspeil_ui_core::{Element, div};
use livspeil_ui_theme::Theme;

use super::*;
use crate::client::{Client, ClientEvent, Outbox};

/// An app with `0` windows, which closes one when it is asked to.
struct Opens(usize);

impl Client for Opens {
    fn start(&mut self, out: &mut Outbox) {
        for i in 0..self.0 {
            out.send(Request::OpenWindow {
                title: format!("window {i}"),
                app_id: "test.opens".into(),
                size: Size::new(400.0, 300.0),
                style: livspeil_desk::WindowStyle::Framed,
            });
        }
    }

    fn event(&mut self, event: ClientEvent, out: &mut Outbox) {
        if let ClientEvent::CloseRequested(id) = event {
            out.send(Request::Destroy(id));
        }
    }

    fn content(&mut self, _: SurfaceId, _: &Theme) -> Element {
        div()
    }
}

/// A desktop with three windows on the first of two workspaces, and a shell
/// that has heard of them.
fn fixture() -> (Live, ShellEnd, Vec<SurfaceId>) {
    let mut live = Live::new(Rect::new(0.0, 28.0, 1200.0, 772.0));
    live.launch(Launch::User, Box::new(Opens(3))).unwrap();
    live.command(Command::AddWorkspace).unwrap();
    live.command(Command::ShowWorkspace(0)).unwrap();
    let mut shell = live.connect_shell();
    let _ = shell.poll();
    let windows = shell.state().unwrap().windows.iter().map(|w| w.id);
    let windows = windows.collect();
    (live, shell, windows)
}

/// Ask for `ask`, and what the shell hears.
fn asked(live: &mut Live, shell: &mut ShellEnd, ask: Ask) -> Result<(), Refusal> {
    let id = shell.ask(ask).unwrap();
    live.hear_shell();
    let Heard { answers, .. } = shell.poll();
    let [(answered, result)] = &answers[..] else {
        panic!("one answer: {answers:?}");
    };
    assert_eq!(*answered, id);
    result.clone()
}

/// The desktop as a state, made anew.
fn as_it_is(live: &Live) -> State {
    let (_, mut shell) = Port::connect(live.desktop(), live.starter.can());
    let _ = shell.poll();
    State {
        launcher: live.launcher_is_open(),
        ..sorted(shell.state().unwrap())
    }
}

fn sorted(state: &State) -> State {
    let mut state = state.clone();
    state.windows.sort_by_key(|w| w.id);
    state
}

#[test]
fn a_window_is_sent_away_and_the_shell_knows_when_it_reads_done() {
    let (mut live, mut shell, windows) = fixture();
    let to = shell.state().unwrap().workspaces[1].id;
    let send = Ask::Window(windows[2], WindowAsk::SendTo(to));
    assert_eq!(asked(&mut live, &mut shell, send), Ok(()));
    let state = shell.state().unwrap();
    assert_eq!(state.window(windows[2]).unwrap().workspace, to);
    assert_ne!(state.focus, Some(windows[2]), "the focus went on");
    assert_eq!(sorted(state), as_it_is(&live));
    let last = live.desktop().journal().last().unwrap();
    assert_eq!(last.origin, livspeil_desk::Origin::Actor(Actor::Shell));
}

/// The shell's copy is a moment old: what it asks is about what is gone.
#[test]
fn what_is_gone_is_refused_and_changes_nothing() {
    let (mut live, mut shell, windows) = fixture();
    let second = shell.state().unwrap().workspaces[1].id;
    live.command(Command::Close(windows[0])).unwrap();
    let fill = Ask::Window(windows[0], WindowAsk::Fill(true));
    assert_eq!(asked(&mut live, &mut shell, fill), Err(Refusal::Gone));

    // Another workspace is shown by a key: this one is not removed for it.
    let first = shell.state().unwrap().shown;
    live.command(Command::ShowWorkspace(1)).unwrap();
    for ask in [
        Ask::RemoveWorkspace(first),
        Ask::SetLayout(first, Layout::Dwindle),
    ] {
        assert_eq!(asked(&mut live, &mut shell, ask), Err(Refusal::NotShown));
    }
    assert_eq!(live.desktop().workspaces().len(), 2);

    live.command(Command::RemoveWorkspace).unwrap();
    for ask in [
        Ask::ShowWorkspace(second),
        Ask::RemoveWorkspace(second),
        Ask::Window(windows[1], WindowAsk::SendTo(second)),
    ] {
        assert_eq!(asked(&mut live, &mut shell, ask), Err(Refusal::Gone));
    }
    assert_eq!(sorted(shell.state().unwrap()), as_it_is(&live));
}

/// Asked twice, a thing is as it was asked, not the other way round.
#[test]
fn asking_for_what_is_so_does_nothing() {
    let (mut live, mut shell, windows) = fixture();
    let id = windows[2];
    let shown = shell.state().unwrap().shown;
    let place = |shell: &ShellEnd| shell.state().unwrap().window(id).unwrap().place;
    let tiled = Ask::SetLayout(shown, Layout::Dwindle);
    assert_eq!(asked(&mut live, &mut shell, tiled), Ok(()));
    for (ask, then) in [
        (WindowAsk::Float(false), WindowPlace::Tiled),
        (WindowAsk::Float(true), WindowPlace::Floating),
        (WindowAsk::Fill(true), WindowPlace::Filled),
        (WindowAsk::Fill(false), WindowPlace::Floating),
        (WindowAsk::Fullscreen(true), WindowPlace::Fullscreen),
        (WindowAsk::Fullscreen(false), WindowPlace::Floating),
    ] {
        for _ in 0..2 {
            let ask = Ask::Window(id, ask);
            assert_eq!(asked(&mut live, &mut shell, ask.clone()), Ok(()), "{ask:?}");
            assert_eq!(place(&shell), then, "{ask:?}");
        }
    }
    let fill = Ask::Window(id, WindowAsk::Fill(true));
    assert_eq!(asked(&mut live, &mut shell, fill), Ok(()));
    let float = Ask::Window(id, WindowAsk::Float(false));
    let refused = Err(Refusal::Desk(Refused::Filled(id)));
    assert_eq!(asked(&mut live, &mut shell, float), refused);
}

#[test]
fn a_drag_tells_nothing() {
    let (mut live, mut shell, windows) = fixture();
    let _ = shell.poll();
    for i in 0..100u8 {
        let to = Point::new(100.0 + f32::from(i), 100.0);
        let surface = windows[2];
        live.command(Command::Move { surface, to }).unwrap();
        assert_eq!(shell.poll(), Heard::default());
    }
}

#[test]
fn the_screen_is_told_also_without_a_window() {
    let mut live = Live::new(Rect::new(0.0, 0.0, 1200.0, 800.0));
    let mut shell = live.connect_shell();
    let _ = shell.poll();
    let area = Rect::new(0.0, 28.0, 1200.0, 772.0);
    live.set_area(area);
    assert!(shell.poll().changed);
    assert_eq!(shell.state().unwrap().screen.area, area);
}

#[test]
fn an_app_is_asked_to_close_all_its_windows_and_no_others() {
    let (mut live, mut shell, windows) = fixture();
    let other = live.launch(Launch::User, Box::new(crate::Blank::new("Other")));
    other.unwrap();
    let second = shell.state().unwrap().workspaces[1].id;
    let away = Ask::Window(windows[0], WindowAsk::SendTo(second));
    assert_eq!(asked(&mut live, &mut shell, away), Ok(()));
    let quit = Ask::CloseApp(windows[2]);
    assert_eq!(asked(&mut live, &mut shell, quit.clone()), Ok(()));
    let titles = shell.state().unwrap().windows.iter().map(|w| &w.title);
    assert_eq!(titles.collect::<Vec<_>>(), ["Other"], "on any workspace");
    assert_eq!(asked(&mut live, &mut shell, quit), Err(Refusal::Gone));
}

/// The shell cannot take the screen from the windows.
#[test]
fn the_rooms_at_the_edges_are_bounded() {
    let (mut live, mut shell, _) = fixture();
    assert_eq!(live.reserved(800.0), Rooms::default());
    for (asks, gets) in [(28, 28.0), (u16::MAX, 200.0), (0, 0.0)] {
        let mut rooms = Rooms::default();
        for edge in [Edge::Top, Edge::Bottom] {
            let room = Ask::Reserve(edge, asks);
            assert_eq!(asked(&mut live, &mut shell, room), Ok(()));
            *rooms.at(edge) = gets;
        }
        assert_eq!(live.reserved(800.0), rooms);
    }
    assert_eq!(live.reserved(-1.0), Rooms::default());
}

/// An edge calls out what is there over a fullscreen window only, and until
/// the pointer leaves its room; each is told once.
#[test]
fn an_edge_calls_out_what_is_there() {
    let (mut live, mut shell, windows) = fixture();
    assert_eq!(live.desktop().output().bottom(), 800.0);
    for room in [Ask::Reserve(Edge::Top, 28), Ask::Reserve(Edge::Bottom, 64)] {
        assert_eq!(asked(&mut live, &mut shell, room), Ok(()));
    }
    assert!(!live.reveal(Some(0.0)), "nothing covers it");
    let fullscreen = |on| Ask::Window(windows[2], WindowAsk::Fullscreen(on));
    assert_eq!(asked(&mut live, &mut shell, fullscreen(true)), Ok(()));
    let mut at = |live: &mut Live, y| {
        let new = live.reveal(y);
        assert_eq!(shell.poll().changed, new, "{y:?}");
        shell.state().unwrap().screen.revealed
    };
    let (top, bottom) = (Some(Edge::Top), Some(Edge::Bottom));
    for (y, out) in [
        (1.0, None),
        (0.0, top),
        (27.0, top),
        (28.0, None),
        (798.0, None),
        (799.5, bottom),
        (736.0, bottom),
        (735.0, None),
        (799.0, bottom),
        // From one to the other at once.
        (0.0, top),
        (799.0, bottom),
    ] {
        assert_eq!(at(&mut live, Some(y)), out, "{y}");
    }
    assert_eq!(at(&mut live, None), None, "it is gone, or held");
    assert_eq!(at(&mut live, Some(0.0)), top);
    // It is not still out the next time.
    for on in [false, true] {
        assert_eq!(asked(&mut live, &mut shell, fullscreen(on)), Ok(()));
        assert_eq!(shell.state().unwrap().screen.revealed, None);
    }
}

/// A key that a menu names is one the desktop has, for a window in any state.
#[test]
fn the_keys_in_the_menus_are_the_desktops() {
    let (mut live, mut shell, windows) = fixture();
    let keymap = crate::keys::keymap("super", false, true);
    let states = [
        WindowAsk::Focus,
        WindowAsk::Fill(true),
        WindowAsk::Fullscreen(true),
    ];
    let mut seen = 0;
    for ask in states {
        let ask = Ask::Window(windows[2], ask);
        assert_eq!(asked(&mut live, &mut shell, ask), Ok(()));
        let state = shell.state().unwrap();
        for entry in window_entries(state, state.focused().unwrap()) {
            let actions = match entry {
                Entry::Do(action) => vec![action],
                Entry::More(_, actions) => actions,
                Entry::Separator => Vec::new(),
            };
            for action in actions {
                let key = action.key.expect(&action.label);
                let bound = keymap.bindings().iter().any(|b| *b.action == *key);
                assert!(bound, "{}: {key}", action.label);
                seen += 1;
            }
        }
    }
    assert!(seen > 20, "{seen}");
}

/// Whether the launcher is open is the core's to say, and one state: asked
/// twice, or by the key and the shell, it is the same.
#[test]
fn the_core_says_whether_the_launcher_is_open() {
    let (mut live, mut shell, _) = fixture();
    assert!(!live.launcher_is_open());
    assert!(!live.set_launcher(true) && live.set_launcher(true));
    let _ = shell.poll();
    assert!(shell.state().unwrap().launcher && live.launcher_is_open());
    for _ in 0..2 {
        let close = Ask::ShowLauncher(false);
        assert_eq!(asked(&mut live, &mut shell, close), Ok(()));
        assert!(!shell.state().unwrap().launcher && !live.launcher_is_open());
    }
    // A shell that starts again has nothing open.
    live.set_launcher(true);
    let mut again = live.connect_shell();
    let _ = again.poll();
    assert!(!again.state().unwrap().launcher && !live.launcher_is_open());
}

/// An app is started by its id only, once it is known how, and a refusal says
/// why.
#[test]
fn an_app_is_started_by_its_id() {
    use std::cell::RefCell;
    use std::rc::Rc;

    let (mut live, mut shell, _) = fixture();
    let foot = || Ask::Start("foot.desktop".to_owned());
    assert_eq!(asked(&mut live, &mut shell, foot()), Err(Refusal::NotHere));
    assert!(!shell.state().unwrap().starts_apps);

    let started = Rc::new(RefCell::new(Vec::new()));
    let log = Rc::clone(&started);
    live.start_apps_with(move |argv| {
        log.borrow_mut().push(argv.join(" "));
        match log.borrow().len() {
            1 => Ok(()),
            _ => Err(std::io::Error::other("no room")),
        }
    });
    assert_eq!(
        asked(&mut live, &mut shell, foot()),
        Err(Refusal::NotInstalled)
    );
    assert!(shell.state().unwrap().starts_apps);

    let entry = "[Desktop Entry]\nType=Application\nName=Foot\nExec=foot %u\n";
    let foot_entry = livspeil_apps::parse("foot.desktop", entry).unwrap();
    live.set_apps(livspeil_apps::Catalog::fixed(vec![foot_entry]));
    assert_eq!(asked(&mut live, &mut shell, foot()), Ok(()));
    let refused = Err(Refusal::NotStarted("no room".to_owned()));
    assert_eq!(asked(&mut live, &mut shell, foot()), refused);
    for command in ["foot", "/usr/bin/foot", "", "sh -c foot"] {
        let ask = Ask::Start(command.to_owned());
        let refused = Err(Refusal::NotInstalled);
        assert_eq!(asked(&mut live, &mut shell, ask), refused, "{command}");
    }
    assert_eq!(*started.borrow(), ["foot", "foot"]);

    // One that connects later knows it too.
    let mut later = live.connect_shell();
    let _ = later.poll();
    assert!(later.state().unwrap().starts_apps);
}

/// Whatever the person, the apps and the shell do, in any order, and however
/// seldom the shell looks: its copy is the desktop.
#[test]
fn the_shells_copy_is_the_desktop() {
    for seed in 1..=60u64 {
        let mut random = seed;
        let mut next = |n: usize| {
            random = random
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            ((random >> 33) as usize) % n
        };
        let (mut live, mut shell, mut windows) = fixture();
        let mut places: Vec<WorkspaceId> = Vec::new();
        for step in 0..300 {
            // Also handles of what is gone.
            let window = windows[next(windows.len())];
            if let Some(state) = shell.state() {
                places.extend(state.workspaces.iter().map(|w| w.id));
                places.sort_unstable();
                places.dedup();
            }
            let place = places[next(places.len())];
            let on = next(2) == 0;
            let ask = match next(13) {
                0 => Ask::ShowWorkspace(place),
                1 => Ask::AddWorkspace,
                2 => Ask::RemoveWorkspace(place),
                3 if on => Ask::SetLayout(place, Layout::Dwindle),
                3 => Ask::SetLayout(place, Layout::Floating),
                4 => Ask::Window(window, WindowAsk::Focus),
                5 => Ask::Window(window, WindowAsk::Fill(on)),
                6 => Ask::Window(window, WindowAsk::Float(on)),
                7 => Ask::Window(window, WindowAsk::Fullscreen(on)),
                8 => Ask::Window(window, WindowAsk::Arrange(Arrangement::LeftHalf)),
                9 => Ask::Window(window, WindowAsk::SendTo(place)),
                10 if on => Ask::Window(window, WindowAsk::Close),
                10 => {
                    let _ = live.launch(Launch::Background, Box::new(Opens(1)));
                    continue;
                }
                11 => Ask::ShowLauncher(on),
                _ => {
                    let direction = [Direction::Left, Direction::Down][next(2)];
                    let _ = live.command(match next(5) {
                        0 => Command::RemoveWorkspace,
                        1 => Command::ForceClose(window),
                        2 => Command::Nudge {
                            surface: window,
                            direction,
                        },
                        3 => Command::StepWorkspace { back: on },
                        _ => Command::Cycle { back: on },
                    });
                    live.set_area(Rect::new(0.0, 28.0, 900.0 + next(300) as f32, 772.0));
                    continue;
                }
            };
            let _ = shell.ask(ask);
            if next(3) == 0 {
                live.hear_shell();
            }
            if next(4) == 0 {
                live.hear_shell();
                let _ = shell.poll();
                let state = shell.state().unwrap();
                assert_eq!(sorted(state), as_it_is(&live), "seed {seed}, step {step}");
                windows.extend(state.windows.iter().map(|w| w.id));
                windows.sort_unstable();
                windows.dedup();
            }
        }
    }
}

/// Q19: the shell hears where a window's menus are, and that it has none any
/// more.
#[test]
fn the_shell_hears_where_a_windows_menus_are() {
    let (mut live, mut shell, windows) = fixture();
    let owner = live.desktop.surface(windows[0]).unwrap().owner();
    for menu in [Some(MenuPlace::Process(7)), None] {
        let request = Request::SetMenu {
            surface: windows[0],
            menu: menu.clone(),
        };
        live.desktop.request(owner, request).unwrap();
        live.pump();
        assert!(shell.poll().changed);
        let state = shell.state().unwrap();
        assert_eq!(state.window(windows[0]).unwrap().menu, menu);
        assert_eq!(state.window(windows[1]).unwrap().menu, None);
    }
}

#[test]
fn q21_a_window_is_put_away_and_shown_again() {
    let (mut live, mut shell, windows) = fixture();
    let w = windows[1];
    let ask = |ask| Ask::Window(w, ask);
    asked(&mut live, &mut shell, ask(WindowAsk::Focus)).unwrap();
    let used = shell.state().unwrap().window(w).unwrap().last_used;
    asked(&mut live, &mut shell, ask(WindowAsk::Minimize)).unwrap();
    let state = shell.state().unwrap();
    assert!(state.window(w).unwrap().minimized, "it is told of, still");
    assert!(state.focus.is_some() && state.focus != Some(w));
    let now = state.focused().unwrap();
    assert!(now.last_used > used, "who had the keyboard last is told");
    assert_eq!(sorted(state), as_it_is(&live));
    asked(&mut live, &mut shell, ask(WindowAsk::Focus)).unwrap();
    let state = shell.state().unwrap();
    assert!(!state.window(w).unwrap().minimized && state.focus == Some(w));
    assert_eq!(sorted(state), as_it_is(&live));
    let entries = window_entries(state, state.window(w).unwrap());
    let minimise = |e: &Entry| matches!(e, Entry::Do(a) if a.label == "Minimise");
    assert!(entries.iter().any(minimise));
}

/// However they are stacked now, or put away.
#[test]
fn q22_windows_are_told_in_the_order_they_were_opened() {
    let (mut live, _, windows) = fixture();
    live.command(Command::Focus(windows[0])).unwrap();
    live.command(Command::Minimize(windows[1])).unwrap();
    let mut shell = live.connect_shell();
    let _ = shell.poll();
    let told = shell.state().unwrap().windows.iter().map(|w| w.id);
    assert_eq!(told.collect::<Vec<_>>(), windows);
}
