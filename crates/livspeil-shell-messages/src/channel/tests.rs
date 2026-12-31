// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

use livspeil_desk::{
    Actor, Arrangement, Command, Desktop, Launch, MenuPlace, Rect, Refused, Request, Size,
};

use super::*;
use crate::message::WindowAsk;
use crate::state::{Edge, Screen, Window, WindowPlace, Workspace};

const AREA: Rect = Rect::new(0.0, 28.0, 1200.0, 772.0);

/// A desktop with two workspaces and a window, for its handles, and the state
/// that says so.
fn state() -> State {
    let mut desk = Desktop::new(AREA);
    let client = desk.connect(Launch::User).unwrap();
    desk.request(
        client,
        Request::OpenWindow {
            title: "A window".to_owned(),
            app_id: "org.example.App".to_owned(),
            size: Size::new(400.0, 300.0),
            style: livspeil_desk::WindowStyle::Framed,
        },
    )
    .unwrap();
    desk.command(Actor::User, Command::AddWorkspace).unwrap();
    let all: Vec<Workspace> = (desk.workspaces().iter())
        .map(|w| Workspace {
            id: w.id(),
            layout: w.layout(),
        })
        .collect();
    let id = desk.stack_on(0).next().unwrap().id();
    State {
        screen: Screen {
            output: Rect::new(0.0, 0.0, 1200.0, 800.0),
            area: AREA,
            fullscreen: None,
            revealed: None,
        },
        shown: all[0].id,
        windows: vec![Window {
            id,
            app: "org.example.App".to_owned(),
            title: "A window".to_owned(),
            workspace: all[0].id,
            place: WindowPlace::Floating,
            minimized: false,
            last_used: 0,
            attention: false,
            menu: Some(MenuPlace::Address {
                service: ":1.7".to_owned(),
                path: "/MenuBar/1".to_owned(),
            }),
        }],
        workspaces: all,
        focus: Some(id),
        launcher: false,
        starts_apps: false,
    }
}

fn titled(state: &State, title: String) -> Change {
    Change::Window(Window {
        title,
        ..state.windows[0].clone()
    })
}

#[test]
fn the_shell_starts_from_everything_and_follows() {
    let start = state();
    let (mut core, mut shell) = channel(start.clone());
    assert_eq!(shell.state(), None);
    assert!(shell.poll().changed);
    assert_eq!(shell.state(), Some(&start));

    core.tell(vec![
        titled(&start, "Other".to_owned()),
        Change::Focus(None),
    ]);
    assert!(shell.poll().changed);
    let now = shell.state().unwrap();
    assert_eq!((now.windows[0].title.as_str(), now.focus), ("Other", None));

    core.tell(vec![Change::Closed(start.windows[0].id)]);
    assert!(shell.poll().changed);
    assert!(shell.state().unwrap().windows.is_empty());
}

#[test]
fn what_the_shell_knows_is_not_told() {
    let start = state();
    let (mut core, mut shell) = channel(start.clone());
    let _ = shell.poll();
    core.tell(vec![
        Change::Window(start.windows[0].clone()),
        Change::Focus(start.focus),
        Change::Screen(start.screen),
    ]);
    assert!(lock(&core.queues.told).is_empty(), "nothing is sent");
    assert_eq!(shell.poll(), Heard::default());
}

/// A shell that does not read is told everything in the place of what it
/// missed, and still gets each answer, after it.
#[test]
fn a_shell_that_falls_behind_is_told_everything() {
    let start = state();
    let (mut core, mut shell) = channel(start.clone());
    let asked = shell.ask(Ask::AddWorkspace).unwrap();
    let (id, _) = core.next_ask().unwrap();
    core.answer(id, Err(Refusal::Desk(Refused::TooManyWorkspaces)));
    for i in 0..TOLD * 3 {
        core.tell(vec![titled(&start, format!("{i}"))]);
        assert!(lock(&core.queues.told).len() <= TOLD, "it is bounded");
    }
    let heard = shell.poll();
    assert!(heard.changed);
    let last = (TOLD * 3 - 1).to_string();
    assert_eq!(shell.state().unwrap().windows[0].title, last);
    let refused = Err(Refusal::Desk(Refused::TooManyWorkspaces));
    assert_eq!(heard.answers, [(asked, refused)]);
    // And it goes on from there.
    core.tell(vec![Change::Focus(None)]);
    assert!(shell.poll().changed);
    assert!(!shell.lost);
}

/// A number is missing: the shell keeps what it had, asks for everything, and
/// hears no answer before what it is about.
#[test]
fn a_missing_number_is_noticed() {
    let start = state();
    let (mut core, mut shell) = channel(start.clone());
    let _ = shell.poll();
    core.tell(vec![titled(&start, "Lost".to_owned())]);
    lock(&core.queues.told).clear();
    let asked = shell.ask(Ask::ShowWorkspace(start.shown)).unwrap();
    let (id, _) = core.next_ask().unwrap();
    core.tell(vec![Change::Focus(None)]);
    core.answer(id, Ok(()));
    assert_eq!(shell.poll(), Heard::default(), "nothing it can rely on");
    assert_eq!(shell.state(), Some(&start));

    assert_eq!(core.next_ask(), None, "it only asked for everything");
    let heard = shell.poll();
    assert!(heard.changed);
    assert_eq!(heard.answers, [(asked, Ok(()))]);
    let now = shell.state().unwrap();
    assert_eq!((now.windows[0].title.as_str(), now.focus), ("Lost", None));
}

#[test]
fn asks_and_answers_are_bounded() {
    let (mut core, mut shell) = channel(state());
    for _ in 0..ASKS {
        shell.ask(Ask::AddWorkspace).unwrap();
    }
    assert_eq!(shell.ask(Ask::AddWorkspace), Err(Refusal::Busy));

    // A shell that asks and never reads: the core stops hearing it.
    let mut answered = 0;
    for _ in 0..TOLD * 2 {
        let _ = shell.ask(Ask::AddWorkspace);
        if let Some((id, _)) = core.next_ask() {
            core.answer(id, Ok(()));
            answered += 1;
        }
    }
    let waiting = lock(&core.queues.told).len();
    assert!(waiting <= TOLD + 1, "the answers, and the state: {waiting}");
    assert_eq!(shell.poll().answers.len(), answered, "none is lost");
    assert!(core.next_ask().is_some(), "it is heard again");
}

/// What the shell has not read yet holds no request back, however much it is:
/// nothing would say that it may go on once the shell has read it.
#[test]
fn unread_changes_hold_no_request_back() {
    let start = state();
    let (mut core, mut shell) = channel(start.clone());
    for i in 1..TOLD {
        core.tell(vec![titled(&start, format!("{i}"))]);
    }
    assert_eq!(lock(&core.queues.told).len(), TOLD, "it is full");
    let asked = shell.ask(Ask::ShowLauncher(false)).unwrap();
    let (id, _) = core.next_ask().expect("it is heard");
    core.answer(id, Ok(()));
    assert_eq!(shell.poll().answers, [(asked, Ok(()))]);
}

/// Two processes will send them as bytes (D112).
#[test]
fn every_message_survives_as_bytes() {
    fn same<T>(value: &T)
    where
        T: serde::Serialize + serde::de::DeserializeOwned + PartialEq + std::fmt::Debug,
    {
        let bytes = postcard::to_allocvec(value).unwrap();
        assert_eq!(&postcard::from_bytes::<T>(&bytes).unwrap(), value);
    }
    let state = state();
    let (window, workspace) = (state.windows[0].clone(), state.shown);
    let changes = vec![
        Change::Window(window.clone()),
        Change::Closed(window.id),
        Change::Workspaces {
            all: state.workspaces.clone(),
            shown: workspace,
        },
        Change::Focus(None),
        Change::Screen(state.screen),
        Change::Launcher(true),
        Change::StartsApps(true),
    ];
    same(&Told::Changed { serial: 7, changes });
    same(&Told::Snapshot { serial: 7, state });
    for result in [
        Ok(()),
        Err(Refusal::Gone),
        Err(Refusal::NotShown),
        Err(Refusal::Busy),
        Err(Refusal::Desk(Refused::Filled(window.id))),
        Err(Refusal::NotInstalled),
        Err(Refusal::NotHere),
        Err(Refusal::NotStarted("No such file".to_owned())),
    ] {
        let ask = AskId(3);
        same(&Told::Answer { ask, result });
    }
    for ask in [
        WindowAsk::Focus,
        WindowAsk::Fill(true),
        WindowAsk::Float(false),
        WindowAsk::Fullscreen(true),
        WindowAsk::Arrange(Arrangement::Centre),
        WindowAsk::SendTo(workspace),
        WindowAsk::Close,
    ] {
        same(&Ask::Window(window.id, ask));
    }
    for ask in [
        Ask::ShowWorkspace(workspace),
        Ask::AddWorkspace,
        Ask::ShowLauncher(true),
        Ask::Start("foot.desktop".to_owned()),
        Ask::RemoveWorkspace(workspace),
        Ask::SetLayout(workspace, livspeil_desk::Layout::Dwindle),
        Ask::Reserve(Edge::Top, 28),
        Ask::CloseApp(window.id),
        Ask::LogOut,
    ] {
        same(&ask);
    }
}
