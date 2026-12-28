// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The launcher against a core that is played by the test.

use livspeil_apps::{Catalog, Installed, parse};
use livspeil_desk::{Desktop, Rect};
use livspeil_shell_messages::{
    ASKS, Change, CoreEnd, Refusal, Screen, State as Told, TOLD, Workspace,
};
use livspeil_ui_core::{Render, TestHost, View, ViewContext, div};
use livspeil_ui_layout::Size;
use livspeil_ui_widgets::Toasts;

use super::*;
use crate::{Clock, Shell};

struct Empty;

impl Render for Empty {
    fn render(&mut self, _: &mut ViewContext<'_, Self>) -> livspeil_ui_core::Element {
        div().w_full().h_full()
    }
}

struct Fx {
    h: TestHost,
    shell: Shell,
    core: CoreEnd,
    toasts: View<Toasts>,
}

/// An empty desktop, as the core tells it.
fn desktop() -> Told {
    let area = Rect::new(0.0, 0.0, 800.0, 600.0);
    let desk = Desktop::new(area);
    let first = &desk.workspaces()[0];
    Told {
        screen: Screen {
            output: area,
            area,
            fullscreen: None,
            revealed: None,
        },
        workspaces: vec![Workspace {
            id: first.id(),
            layout: first.layout(),
        }],
        shown: first.id(),
        windows: Vec::new(),
        focus: None,
        launcher: false,
        starts_apps: true,
    }
}

fn entry(name: &str) -> String {
    format!("[Desktop Entry]\nType=Application\nName={name}\nExec=true\n")
}

fn fixture(catalog: Catalog) -> Fx {
    let mut app = App::new();
    let env = Env::headless(&mut app);
    let content = app.new_view(Empty);
    let root = env.root(&mut app, content);
    app.set_root(root);
    let toasts = Toasts::new(&env, &mut app);
    let (core, end) = livspeil_shell_messages::channel(desktop());
    let clock = Clock::stopped((2026, 12, 26, 14, 5)).unwrap();
    let shell = Shell::mount(&mut app, &env, end, toasts, clock, 0.0);
    shell.set_apps(&mut app, catalog);
    let mut f = Fx {
        h: TestHost::new(app, Size::new(800.0, 600.0)),
        shell,
        core,
        toasts,
    };
    f.hear();
    // The menubar's room and the dock's.
    for (room, ask) in f.asked() {
        assert!(matches!(ask, Ask::Reserve(..)), "{ask:?}");
        f.core.answer(room, Ok(()));
    }
    f.hear();
    f
}

/// "One" and "Two".
fn two() -> Fx {
    let app = |id: &str, name: &str| parse(id, &entry(name)).unwrap();
    fixture(Catalog::fixed(vec![
        app("one.desktop", "One"),
        app("two.desktop", "Two"),
    ]))
}

impl Fx {
    fn hear(&mut self) {
        self.shell.hear(&mut self.h.app);
        self.h.run_until_idle(300);
    }

    fn tell(&mut self, change: Change) {
        self.core.tell(vec![change]);
        self.hear();
    }

    fn key(&mut self, key: &str) {
        self.h.key(key);
        self.h.run_until_idle(300);
    }

    /// A few frames: less than a toast stays.
    fn briefly(&mut self) {
        for _ in 0..30 {
            self.h.step();
        }
    }

    fn open(&self) -> bool {
        self.shell.shows_launcher(&self.h.app)
    }

    /// Everything it asks for now.
    fn asked(&mut self) -> Vec<(AskId, Ask)> {
        std::iter::from_fn(|| self.core.next_ask()).collect()
    }

    fn says(&self, words: &str) -> bool {
        let scene = self.h.scene().unwrap();
        self.h.app.dump_scene(scene).contains(words)
    }
}

#[test]
fn it_is_open_as_the_core_says() {
    let mut f = two();
    f.tell(Change::Launcher(true));
    assert!(f.open());
    f.tell(Change::Launcher(false));
    assert!(!f.open());
    assert!(f.asked().is_empty(), "the core knows");
}

/// What the core said before it hears of the Escape does not open it again,
/// and what it says after that does, also read in one go.
#[test]
fn closed_by_the_person_it_stays_closed_until_the_core_opens_it() {
    let mut f = two();
    f.tell(Change::Launcher(true));
    f.key("escape");
    assert!(!f.open());
    f.tell(Change::StartsApps(false));
    assert!(!f.open(), "the core had not heard");
    let [(close, Ask::ShowLauncher(false))] = f.asked()[..] else {
        panic!("it asks once");
    };
    f.core.tell(vec![Change::Launcher(false)]);
    f.core.answer(close, Ok(()));
    f.core.tell(vec![Change::Launcher(true)]);
    f.hear();
    assert!(f.open(), "its key was pressed again");
    // A shell that fell behind follows the state it is told.
    f.key("escape");
    for i in 0..=TOLD {
        f.core.tell(vec![Change::StartsApps(i % 2 == 0)]);
    }
    f.hear();
    assert!(!f.open());
}

#[test]
fn an_app_is_asked_for_by_its_id_and_remembered_once_it_started() {
    let mut f = two();
    f.tell(Change::Launcher(true));
    f.h.type_text("two");
    f.key("enter");
    let asked = f.asked();
    let [(close, Ask::ShowLauncher(false)), (start, Ask::Start(id))] = &asked[..] else {
        panic!("{asked:?}");
    };
    assert_eq!(id, "two.desktop");
    f.core.tell(vec![Change::Launcher(false)]);
    f.core.answer(*close, Ok(()));
    f.hear();
    assert!(f.shell.recents(&f.h.app).is_empty(), "not started yet");
    f.core.answer(*start, Ok(()));
    f.hear();
    assert_eq!(f.shell.recents(&f.h.app), ["two.desktop"]);
}

/// A core that has too much to do to take the request hears it later; until
/// then the launcher stays closed.
#[test]
fn closed_while_the_core_is_busy_it_stays_closed() {
    let mut f = two();
    f.tell(Change::Launcher(true));
    let core = f.shell.core;
    for _ in 0..ASKS {
        ask(&mut f.h.app, core, Ask::AddWorkspace).unwrap();
    }
    f.key("escape");
    for (ask, what) in f.asked() {
        assert_eq!(what, Ask::AddWorkspace);
        f.core.answer(ask, Ok(()));
    }
    f.hear();
    assert!(!f.open(), "it opened by itself");
    let [(close, Ask::ShowLauncher(false))] = f.asked()[..] else {
        panic!("it asks again");
    };
    f.core.tell(vec![Change::Launcher(false)]);
    f.core.answer(close, Ok(()));
    f.tell(Change::Launcher(true));
    assert!(f.open());
}

/// The core closed it and opened it again before the shell read anything, and
/// the shell fell behind: the state is as it was, and it is open again.
#[test]
fn opened_again_unseen_it_is_open() {
    let mut f = two();
    f.tell(Change::Launcher(true));
    f.key("escape");
    let [(close, _)] = f.asked()[..] else {
        panic!("it asks once");
    };
    f.core.tell(vec![Change::Launcher(false)]);
    f.core.answer(close, Ok(()));
    f.core.tell(vec![Change::Launcher(true)]);
    // One more than there is room for beside those three: the state is told,
    // and it is the one the shell has.
    for i in 0..TOLD - 2 {
        f.core.tell(vec![Change::StartsApps(i % 2 == 1)]);
    }
    f.hear();
    assert!(f.open());
}

/// An app that fails again is told once, and no longer once one starts.
#[test]
fn a_notice_does_not_stack_and_goes_when_an_app_starts() {
    let mut f = two();
    let start = |f: &mut Fx, result: Result<(), Refusal>| {
        // Never until idle: a notice goes by itself after a while.
        f.core.tell(vec![Change::Launcher(true)]);
        f.shell.hear(&mut f.h.app);
        f.briefly();
        f.h.key("enter");
        f.core.tell(vec![Change::Launcher(false)]);
        for (ask, what) in f.asked() {
            let start = matches!(what, Ask::Start(_));
            f.core
                .answer(ask, if start { result.clone() } else { Ok(()) });
        }
        f.shell.hear(&mut f.h.app);
        f.briefly();
        f.toasts.read(&f.h.app).active().len()
    };
    assert_eq!(start(&mut f, Err(Refusal::NotInstalled)), 1);
    assert_eq!(start(&mut f, Err(Refusal::NotInstalled)), 1, "it stacks");
    assert_eq!(start(&mut f, Ok(())), 0, "it stays");
}

/// Each refusal says which app and why, and is not remembered.
#[test]
fn an_app_that_does_not_start_is_told() {
    let mut f = two();
    let refusals = [
        (Refusal::NotInstalled, "One: it is not installed"),
        (Refusal::NotStarted("No space".into()), "One: No space"),
        (Refusal::NotHere, NOT_HERE),
    ];
    for (refusal, words) in refusals {
        f.tell(Change::Launcher(true));
        f.h.key("enter");
        f.core.tell(vec![Change::Launcher(false)]);
        for (ask, what) in f.asked() {
            let start = matches!(what, Ask::Start(_));
            let result = if start { Err(refusal.clone()) } else { Ok(()) };
            f.core.answer(ask, result);
        }
        f.shell.hear(&mut f.h.app);
        f.briefly();
        assert!(f.says(words), "{words}");
    }
    assert!(f.shell.recents(&f.h.app).is_empty());
}

/// The core takes no more requests: that is told too.
#[test]
fn an_app_that_cannot_be_asked_for_is_told() {
    let mut f = two();
    f.tell(Change::Launcher(true));
    let core = f.shell.core;
    for _ in 0..ASKS {
        ask(&mut f.h.app, core, Ask::AddWorkspace).unwrap();
    }
    f.h.key("enter");
    f.briefly();
    assert!(f.says("One: too many requests wait"));
}

/// The apps are read again while the list is up (a window of an app that was
/// just installed opened): the row still means the app it shows.
#[test]
fn a_row_means_its_app_when_the_apps_are_others_meanwhile() {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("applications");
    std::fs::create_dir(&folder).unwrap();
    let install = |name: &str| {
        let file = format!("{}.desktop", name.to_lowercase());
        std::fs::write(folder.join(file), entry(name)).unwrap();
    };
    install("Beta");
    install("Gamma");
    let installed = Installed::new(vec![folder.clone()], None);
    let mut f = fixture(Catalog::read(installed));
    f.tell(Change::Launcher(true));
    f.key("down");
    install("Alpha");
    f.shell.look_again(&mut f.h.app);
    f.key("enter");
    let asked = f.asked();
    let start = asked.iter().find_map(|(_, ask)| match ask {
        Ask::Start(id) => Some(id.as_str()),
        _ => None,
    });
    assert_eq!(start, Some("gamma.desktop"));
    // Opening looks for new ones itself.
    install("Aardvark");
    f.core.tell(vec![Change::Launcher(false)]);
    asked
        .iter()
        .for_each(|(ask, _)| f.core.answer(*ask, Ok(())));
    f.hear();
    f.tell(Change::Launcher(true));
    for name in ["Aardvark", "Alpha", "Beta", "Gamma"] {
        assert!(
            f.h.app.find(&format!("launcher:{name}")).is_some(),
            "{name}"
        );
    }
}
