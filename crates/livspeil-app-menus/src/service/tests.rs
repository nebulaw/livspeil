// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

use super::pace::{AGAIN, AGAIN_MOST, SETTLES, SETTLES_MOST};
use super::*;
use crate::menu::Item;

const APP: &str = ":1.5";
const FILE: &str = "/menu/1";

fn at(path: &str) -> Address {
    Address::new(APP, path).unwrap()
}

fn place(path: &str) -> MenuPlace {
    MenuPlace::Address {
        service: APP.to_owned(),
        path: path.to_owned(),
    }
}

/// The service with a window shown.
fn shows(n: u64, place: MenuPlace) -> (Service, Vec<Effect>) {
    let mut service = Service::default();
    let effects = service.step(show(n, place));
    (service, effects)
}

fn show(n: u64, place: MenuPlace) -> Happened {
    Happened::Asked(Command::Show(Some((n, place))))
}

fn submenu(tree: u32, item: i32, rows: Rows) -> Row {
    Row::Submenu {
        id: ItemId::new(tree, item),
        label: format!("menu {item}"),
        enabled: true,
        rows,
    }
}

fn item(tree: u32, item: i32) -> Row {
    Row::Item(Item {
        id: ItemId::new(tree, item),
        label: format!("item {item}"),
        enabled: true,
        checked: None,
        keys: None,
    })
}

/// The read that was asked for, and how long it waits.
fn read_of(effects: &[Effect]) -> Option<(u64, Duration)> {
    effects.iter().find_map(|e| match e {
        Effect::Read { read, after, .. } => Some((*read, *after)),
        _ => None,
    })
}

fn told(effects: &[Effect]) -> Option<&[Row]> {
    effects.iter().find_map(|e| match e {
        Effect::Tell(menus) => Some(menus.menus.as_slice()),
        _ => None,
    })
}

fn answer(read: u64, rows: Vec<Row>) -> Happened {
    Happened::Read {
        read,
        result: Ok(rows),
    }
}

fn silent(read: u64) -> Happened {
    Happened::Read {
        read,
        result: Err(NoAnswer::Silent),
    }
}

/// The service with window 1 shown and `rows` read.
fn has(rows: Vec<Row>) -> Service {
    let (mut service, _) = shows(1, place(FILE));
    let (read, _) = read_of(&service.step(Happened::Listening(1))).unwrap();
    let effects = service.step(answer(read, rows.clone()));
    assert_eq!(told(&effects), Some(rows.as_slice()));
    service
}

#[test]
fn a_windows_menus_are_heard_and_then_read() {
    let (mut service, effects) = shows(1, place(FILE));
    assert_eq!(effects, [Effect::Listen(1, at(FILE))]);
    let effects = service.step(Happened::Listening(1));
    assert_eq!(read_of(&effects), Some((1, Duration::ZERO)));
    assert_eq!(told(&effects), None, "not known is not none");
    let rows = vec![submenu(1, 1, Rows::Waiting)];
    let effects = service.step(answer(1, rows.clone()));
    let menus = WindowMenus {
        window: 1,
        menus: rows,
    };
    assert_eq!(effects, [Effect::Tell(menus)]);
}

/// VS Code: empty until it is opened, and then only for who reads again.
#[test]
fn a_menu_is_filled_when_it_is_opened() {
    let mut service = has(vec![submenu(1, 3, Rows::Waiting)]);
    let id = ItemId::new(1, 3);
    let effects = service.step(Happened::Asked(Command::Open(id)));
    assert_eq!(effects, [Effect::Prepare(id, at(FILE))]);
    let effects = service.step(Happened::Prepared { id, result: Ok(()) });
    assert_eq!(effects[0], Effect::Say(id, at(FILE), Done::Opened));
    let (read, after) = read_of(&effects).unwrap();
    assert_eq!(after, Duration::ZERO);
    let full = vec![submenu(1, 3, Rows::Known(vec![item(1, 4)]))];
    assert_eq!(
        told(&service.step(answer(read, full.clone()))),
        Some(full.as_slice())
    );
    let effects = service.step(Happened::Asked(Command::Close(id)));
    assert_eq!(effects, [Effect::Say(id, at(FILE), Done::Closed)]);
    let id = ItemId::new(1, 4);
    let effects = service.step(Happened::Asked(Command::Choose(id)));
    assert_eq!(effects, [Effect::Say(id, at(FILE), Done::Clicked)]);
}

/// Only what was read after the app filled it says that there is nothing.
#[test]
fn an_empty_menu_is_known_to_be_empty() {
    let rows = vec![submenu(1, 3, Rows::Waiting)];
    let mut service = has(rows.clone());
    let id = ItemId::new(1, 3);
    let (old, _) = read_of(&service.step(Happened::Changed(1))).unwrap();
    service.step(Happened::Asked(Command::Open(id)));
    assert_eq!(told(&service.step(answer(old, rows.clone()))), None);
    let (read, _) = read_of(&service.step(Happened::Prepared { id, result: Ok(()) })).unwrap();
    let empty = [submenu(1, 3, Rows::Known(vec![]))];
    assert_eq!(
        told(&service.step(answer(read, rows.clone()))),
        Some(&empty[..])
    );
    // Closed, it is not known what will be in it the next time.
    let effects = service.step(Happened::Asked(Command::Close(id)));
    assert_eq!(told(&effects), Some(rows.as_slice()));
}

#[test]
fn an_app_that_hangs_is_said_to_and_asked_again() {
    let mut service = has(vec![submenu(1, 3, Rows::Waiting)]);
    let id = ItemId::new(1, 3);
    service.step(Happened::Asked(Command::Open(id)));
    let why = Err(NoAnswer::Silent);
    let effects = service.step(Happened::Prepared { id, result: why });
    assert_eq!(told(&effects), Some(&[submenu(1, 3, Rows::Silent)][..]));
    let (mut read, mut after) = read_of(&effects).unwrap();
    assert_eq!(after, AGAIN);
    for _ in 0..10 {
        let effects = service.step(silent(read));
        assert_eq!(told(&effects), None, "its menus stay");
        (read, after) = read_of(&effects).unwrap();
    }
    assert_eq!(after, AGAIN_MOST);
    // It is back, and hears what it missed.
    let effects = service.step(answer(read, vec![submenu(1, 3, Rows::Waiting)]));
    assert!(effects.contains(&Effect::Prepare(id, at(FILE))));
}

/// Changes that come one by one are read together, and an app that says it
/// changed each time it is read does not keep the service busy.
#[test]
fn an_app_that_never_stops_changing_is_read_now_and_then() {
    let rows = vec![submenu(1, 3, Rows::Known(vec![item(1, 4)]))];
    let mut service = has(rows.clone());
    let (mut read, mut after) = read_of(&service.step(Happened::Changed(1))).unwrap();
    assert!(after >= SETTLES);
    for _ in 0..10 {
        for _ in 0..100 {
            assert_eq!(service.step(Happened::Changed(1)), []);
        }
        (read, after) = read_of(&service.step(answer(read, rows.clone()))).unwrap();
    }
    assert_eq!(after, SETTLES_MOST);
    // Opening one does not wait for that.
    let id = ItemId::new(1, 3);
    service.step(Happened::Asked(Command::Open(id)));
    let effects = service.step(Happened::Prepared { id, result: Ok(()) });
    assert_eq!(read_of(&effects).unwrap().1, Duration::ZERO);
    assert_eq!(
        service.step(answer(read, vec![])),
        [],
        "that one is given up"
    );
}

/// Electron: no address, and a number that says nothing.
#[test]
fn menus_are_found_by_the_process() {
    let (mut service, effects) = shows(1, MenuPlace::Process(100));
    assert_eq!(told(&effects), Some(&[][..]));
    let register = |owner: &str, window, path: &str| Happened::Registered {
        owner: owner.to_owned(),
        window,
        path: path.to_owned(),
    };
    let process = |owner: &str, process| Happened::Process {
        owner: owner.to_owned(),
        process,
    };
    let effects = service.step(register(APP, 1, FILE));
    assert_eq!(effects, [Effect::FindProcess(APP.to_owned())]);
    let effects = service.step(process(APP, Some(100)));
    assert_eq!(effects, [Effect::Listen(1, at(FILE))]);
    // Another program's are not its.
    service.step(register(":1.9", 1, "/menu/9"));
    assert_eq!(service.step(process(":1.9", Some(200))), []);
    // Its next window, and that one closed.
    let effects = service.step(register(APP, 2, "/menu/2"));
    assert_eq!(effects, [Effect::Listen(2, at("/menu/2"))]);
    let gone = |owner: &str, window| Happened::Unregistered {
        owner: owner.to_owned(),
        window,
    };
    assert_eq!(service.step(gone(":1.9", 2)), [], "not its to take back");
    assert_eq!(service.step(gone(APP, 2)), [Effect::Listen(1, at(FILE))]);
    let effects = service.step(Happened::Left(APP.to_owned()));
    assert_eq!(effects, [Effect::Forget], "none were told yet");
}

/// A program cannot register menus for another's X11 window, and has no say
/// before it is known who it is.
#[test]
fn an_x11_windows_menus_are_its_own_apps() {
    let place = |process| MenuPlace::X11 { window: 7, process };
    let mut registrar = Registrar::default();
    assert!(registrar.register(APP.to_owned(), 7, FILE));
    assert!(registrar.register(":1.66".to_owned(), 7, "/evil"));
    assert_eq!(registrar.find(&place(None)), None);
    registrar.set_process(APP, Some(100));
    registrar.set_process(":1.66", Some(666));
    assert_eq!(registrar.find(&place(Some(100))), Some(at(FILE)));
    assert_eq!(registrar.find(&place(Some(1))), None);
}

#[test]
fn the_registrar_is_bounded() {
    let mut registrar = Registrar::default();
    for owner in 0..100 {
        for window in 0..100 {
            registrar.register(format!(":1.{owner}"), window, FILE);
        }
    }
    assert_eq!(registrar.len(), 1024);
    registrar.left(":1.0");
    assert_eq!(registrar.len(), 1024 - 64);
    assert!(!registrar.register(APP.to_owned(), 1, "not a path"));
}

/// Two windows of an app with the same menus, and back to one shown before:
/// the items are the same, and the menus are told for the new window.
#[test]
fn going_back_to_a_window_finds_the_same_items() {
    let rows = vec![submenu(1, 3, Rows::Waiting)];
    let mut service = has(rows.clone());
    let effects = service.step(show(2, place(FILE)));
    let menus = WindowMenus {
        window: 2,
        menus: rows,
    };
    assert_eq!(effects, [Effect::Tell(menus)], "nothing is read");
    let effects = service.step(show(3, place("/menu/3")));
    assert_eq!(effects, [Effect::Listen(2, at("/menu/3"))]);
    // What was open there closes, wherever the keyboard is.
    let id = ItemId::new(1, 4);
    let effects = service.step(Happened::Asked(Command::Choose(id)));
    assert_eq!(effects, [Effect::Say(id, at(FILE), Done::Clicked)]);
    assert_eq!(service.step(Happened::Changed(1)), []);
    assert_eq!(service.step(answer(1, vec![])), []);
    let effects = service.step(show(1, place(FILE)));
    assert_eq!(effects[0], Effect::Listen(1, at(FILE)));
    let effects = service.step(Happened::Asked(Command::Show(None)));
    assert_eq!(effects, [Effect::Forget]);
}

/// Qt gives an address, takes the object away and gives another.
#[test]
fn an_object_that_is_gone_has_no_menus() {
    let (mut service, _) = shows(1, place(FILE));
    service.step(Happened::Listening(1));
    let refused = Happened::Read {
        read: 1,
        result: Err(NoAnswer::Refused),
    };
    let effects = service.step(refused);
    assert_eq!(told(&effects), Some(&[][..]));
    assert_eq!(read_of(&effects), Some((2, AGAIN)), "or not yet there");
    let effects = service.step(show(1, place("/MenuBar/2")));
    assert_eq!(effects, [Effect::Listen(2, at("/MenuBar/2"))]);
    // No address at all.
    let effects = service.step(show(1, place("nonsense")));
    assert_eq!(effects[0], Effect::Forget);
}

fn refused(read: u64) -> Happened {
    Happened::Read {
        read,
        result: Err(NoAnswer::Refused),
    }
}

/// Open a menu, and what comes of it once its app is ready.
fn open(service: &mut Service, id: ItemId) -> (u64, Duration) {
    service.step(Happened::Asked(Command::Open(id)));
    read_of(&service.step(Happened::Prepared { id, result: Ok(()) })).unwrap()
}

/// Back to a window whose app hangs by now: its menus are the ones it had,
/// and one that is opened says that the app does not answer.
#[test]
fn an_app_that_hangs_while_another_is_used_is_said_to() {
    let rows = vec![submenu(1, 3, Rows::Waiting)];
    let mut service = has(rows.clone());
    service.step(show(2, MenuPlace::Process(9)));
    let effects = service.step(show(1, place(FILE)));
    assert_eq!(told(&effects), Some(&rows[..]), "as they were");
    let (read, _) = read_of(&service.step(Happened::Listening(1))).unwrap();
    let id = ItemId::new(1, 3);
    service.step(Happened::Asked(Command::Open(id)));
    assert_eq!(told(&service.step(silent(read))), None);
    let result = Err(NoAnswer::Silent);
    let effects = service.step(Happened::Prepared { id, result });
    assert_eq!(told(&effects), Some(&[submenu(1, 3, Rows::Silent)][..]));
}

/// One that hangs before its menus were ever read has none, and whoever shows
/// others for it is told.
#[test]
fn an_app_that_hangs_at_once_has_no_menus() {
    let (mut service, _) = shows(1, place(FILE));
    let (read, _) = read_of(&service.step(Happened::Listening(1))).unwrap();
    assert_eq!(told(&service.step(silent(read))), Some(&[][..]));
}

/// The reads made because menus are opened say nothing about how often the app
/// changes: its next change is seen as soon as ever.
#[test]
fn a_change_after_much_opening_is_seen_at_once() {
    let rows = vec![submenu(1, 3, Rows::Known(vec![item(1, 4)]))];
    let mut service = has(rows.clone());
    let id = ItemId::new(1, 3);
    for _ in 0..10 {
        let (read, after) = open(&mut service, id);
        assert_eq!(after, Duration::ZERO);
        service.step(answer(read, rows.clone()));
        service.step(Happened::Asked(Command::Close(id)));
    }
    let (_, after) = read_of(&service.step(Happened::Changed(1))).unwrap();
    assert_eq!(after, SETTLES);
}

/// An app that takes its time to start: as soon as it says anything it is
/// asked, however long it has refused, and not without a pause.
#[test]
fn an_app_that_is_ready_late_is_read_when_it_says_so() {
    let register = Happened::Registered {
        owner: APP.to_owned(),
        window: 1,
        path: FILE.to_owned(),
    };
    for word in [Happened::Changed(1), register] {
        let (mut service, _) = shows(1, place(FILE));
        let (mut read, mut after) = read_of(&service.step(Happened::Listening(1))).unwrap();
        for _ in 0..10 {
            (read, after) = read_of(&service.step(refused(read))).unwrap();
        }
        assert_eq!(after, AGAIN_MOST);
        let (next, after) = read_of(&service.step(word)).unwrap();
        assert_eq!(after, SETTLES);
        assert_eq!(service.step(refused(read)), [], "that one is given up");
        let effects = service.step(answer(next, vec![item(1, 1)]));
        assert_eq!(told(&effects), Some(&[item(1, 1)][..]));
    }
    // One that says so all the time and refuses all the time.
    let (mut service, _) = shows(1, place(FILE));
    let (mut read, mut after) = read_of(&service.step(Happened::Listening(1))).unwrap();
    for _ in 0..20 {
        let effects = service.step(refused(read));
        (read, after) = read_of(&effects).unwrap();
        if let Some(sooner) = read_of(&service.step(Happened::Changed(1))) {
            (read, after) = sooner;
        }
    }
    assert_eq!(after, SETTLES_MOST);
}

/// Menus registered again for the same window, at the same place or another,
/// are its own at once: its process is known.
#[test]
fn menus_registered_again_are_there_at_once() {
    let mut registrar = Registrar::default();
    assert!(registrar.register(APP.to_owned(), 1, FILE));
    assert!(
        !registrar.register(APP.to_owned(), 1, FILE),
        "asked already"
    );
    registrar.set_process(APP, Some(100));
    for path in [FILE, "/menu/2"] {
        assert!(!registrar.register(APP.to_owned(), 1, path));
        let its = MenuPlace::Process(100);
        assert_eq!(registrar.find(&its), Some(at(path)));
    }
}

/// An app that calls its items something else each time it is read, so that the
/// open menu is another one each time, is not read without a pause.
#[test]
fn an_app_that_renames_what_is_open_is_not_read_without_a_pause() {
    let mut service = has(vec![submenu(1, 1, Rows::Waiting)]);
    let mut waited = Duration::ZERO;
    for n in 1..20 {
        let (read, after) = open(&mut service, ItemId::new(1, n));
        waited += after;
        service.step(answer(read, vec![submenu(1, n + 1, Rows::Waiting)]));
        service.step(Happened::Asked(Command::Close(ItemId::new(1, n))));
    }
    assert!(waited > 10 * SETTLES_MOST, "{waited:?}");
}

/// Cut off the bus and back: what was on its way is asked for again, and apps
/// that left meanwhile are found out.
#[test]
fn connected_again_it_asks_for_everything_again() {
    let (mut service, effects) = shows(1, place(FILE));
    let Some(Effect::Listen(tree, _)) = effects.first() else {
        panic!("{effects:?}");
    };
    let tree = *tree;
    let (read, _) = read_of(&service.step(Happened::Listening(tree))).unwrap();
    let rows = vec![
        submenu(tree, 1, Rows::Waiting),
        submenu(tree, 2, Rows::Waiting),
    ];
    service.step(answer(read, rows.clone()));
    let (asked, open) = (ItemId::new(tree, 1), ItemId::new(tree, 2));
    service.step(Happened::Asked(Command::Open(asked)));
    service.step(Happened::Asked(Command::Open(open)));
    let filled = Happened::Prepared {
        id: open,
        result: Ok(()),
    };
    let (given_up, _) = read_of(&service.step(filled)).unwrap();
    service.step(Happened::Registered {
        owner: ":1.7".to_owned(),
        window: 1,
        path: FILE.to_owned(),
    });

    let effects = service.step(Happened::Connected);
    assert_eq!(told(&effects), Some(&rows[..]), "they stay as they were");
    let expected = [
        Effect::FindProcess(":1.7".to_owned()),
        Effect::Prepare(asked, at(FILE)),
        Effect::Listen(tree, at(FILE)),
    ];
    assert_eq!(effects[..3], expected);
    assert_eq!(effects.len(), 4);

    // An answer to a read of before is none.
    assert_eq!(service.step(answer(given_up, Vec::new())), []);
    let (read, _) = read_of(&service.step(Happened::Listening(tree))).unwrap();
    let effects = service.step(answer(read, rows));
    let now = told(&effects).unwrap();
    assert_eq!(now[1], submenu(tree, 2, Rows::Known(Vec::new())));
    let gone = Happened::Process {
        owner: ":1.7".to_owned(),
        process: None,
    };
    service.step(gone);
    assert_eq!(service.registrar.len(), 0);
}
