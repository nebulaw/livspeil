// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The dock against a desktop whose core is played by the test.

use std::time::Duration;

use livspeil_apps::{Catalog, parse};
use livspeil_desk::{
    Actor, Command, Desktop, Launch, Rect, Reply, Request, Size as DeskSize, SurfaceId,
};
use livspeil_shell_messages::{
    Ask, AskId, Change, CoreEnd, Edge, Refusal, Screen, State, Window, WindowAsk, WindowPlace,
    Workspace, channel,
};
use livspeil_ui_core::{
    App, Element, InputEvent, Modifiers, MouseButton, PointerEvent, PointerKind, Render, TestHost,
    ViewContext, div,
};
use livspeil_ui_layout::{Point, Size};
use livspeil_ui_theme::{MotionConfig, Theme};
use livspeil_ui_widgets::{Env, Toasts};

use crate::{Clock, Kept, Shell};

const W: f32 = 1200.0;
const H: f32 = 800.0;

/// A desktop's view: the shell's dock in a place that has the keyboard.
struct Desk(Shell);

impl Render for Desk {
    fn render(&mut self, _: &mut ViewContext<'_, Self>) -> Element {
        div()
            .name("desktop")
            .w_full()
            .h_full()
            .focusable()
            .focus_home()
            .child(
                div()
                    .absolute(livspeil_ui_layout::Rect::new(0.0, 0.0, W, 28.0))
                    .child(self.0.menubar()),
            )
            .child(self.0.dock())
    }
}

struct Fx {
    h: TestHost,
    shell: Shell,
    core: CoreEnd,
    desk: Desktop,
    asked: Vec<Ask>,
}

fn told(desk: &Desktop) -> State {
    let window = |s: &livspeil_desk::Surface| Window {
        id: s.id(),
        app: s.app_id().to_owned(),
        title: s.title().to_owned(),
        workspace: s.workspace(),
        place: if s.is_fullscreen() {
            WindowPlace::Fullscreen
        } else {
            WindowPlace::Floating
        },
        minimized: s.is_minimized(),
        last_used: s.last_used(),
        attention: s.wants_attention(),
        menu: None,
    };
    let shown = (0..desk.workspaces().len()).flat_map(|i| desk.stack_on(i));
    let area = Rect::new(0.0, 0.0, W, H);
    State {
        screen: Screen {
            output: area,
            area,
            fullscreen: desk.stack().find(|s| s.is_fullscreen()).map(|s| s.id()),
            revealed: None,
        },
        workspaces: (desk.workspaces().iter())
            .map(|w| Workspace {
                id: w.id(),
                layout: w.layout(),
            })
            .collect(),
        shown: desk.workspaces()[desk.shown_workspace()].id(),
        windows: shown.chain(desk.minimized()).map(window).collect(),
        focus: desk.focus(),
        launcher: false,
        starts_apps: true,
    }
}

/// The apps "Ant" to "Hen" and more, of which `kept` are in the dock.
fn fx(kept: &[&str]) -> Fx {
    let mut app = App::new();
    let env = Env::headless(&mut app);
    let toasts = Toasts::new(&env, &mut app);
    let desk = Desktop::new(Rect::new(0.0, 0.0, W, H));
    let (core, end) = channel(told(&desk));
    let clock = Clock::stopped((2026, 12, 28, 14, 5)).unwrap();
    let shell = Shell::mount(&mut app, &env, end, toasts, clock, 0.0);
    let content = app.new_view(Desk(shell));
    let root = env.root(&mut app, content);
    app.set_root(root);
    let names = [
        "Ant", "Bee", "Cat", "Dog", "Eel", "Fox", "Gnu", "Hen", "Ibis", "Jay",
    ];
    let apps = names.iter().map(|name| {
        let id = format!("{}.desktop", name.to_lowercase());
        let text = format!("[Desktop Entry]\nType=Application\nName={name}\nExec=true\n");
        parse(&id, &text).unwrap()
    });
    shell.set_apps(&mut app, Catalog::fixed(apps.collect()));
    let kept = kept.iter().map(|id| format!("{id}.desktop")).collect();
    shell.set_kept(&mut app, Kept::new(kept));
    let mut f = Fx {
        h: TestHost::new(app, Size::new(W, H)),
        shell,
        core,
        desk,
        asked: Vec::new(),
    };
    f.hear();
    let desktop = f.h.app.find("desktop").unwrap();
    f.h.app.focus(desktop);
    f
}

impl Fx {
    /// The shell hears everything, asks, and is answered as a desktop would.
    fn hear(&mut self) {
        for _ in 0..4 {
            self.shell.hear(&mut self.h.app);
            self.h.run_until_idle(400);
            let asks: Vec<(AskId, Ask)> = std::iter::from_fn(|| self.core.next_ask()).collect();
            for (id, ask) in asks {
                let result = self.do_ask(&ask);
                self.core.answer(id, result);
                self.asked.push(ask);
            }
        }
    }

    fn do_ask(&mut self, ask: &Ask) -> Result<(), Refusal> {
        if let Ask::Window(id, ask) = ask {
            let command = match ask {
                WindowAsk::Focus => Command::Focus(*id),
                WindowAsk::Minimize => Command::Minimize(*id),
                _ => return Ok(()),
            };
            self.desk.command(Actor::Shell, command).unwrap();
            self.tell();
        }
        Ok(())
    }

    /// Tell the shell of the desktop as it is.
    fn tell(&mut self) {
        let State {
            screen,
            workspaces,
            shown,
            windows,
            focus,
            ..
        } = told(&self.desk);
        let mut changes = vec![Change::Workspaces {
            all: workspaces,
            shown,
        }];
        changes.extend(windows.into_iter().map(Change::Window));
        changes.extend([Change::Focus(focus), Change::Screen(screen)]);
        self.core.tell(changes);
    }

    fn command(&mut self, command: Command) {
        self.desk.command(Actor::User, command).unwrap();
        self.tell();
        self.hear();
    }

    /// A window of `app` opens.
    fn open(&mut self, app: &str) -> SurfaceId {
        let client = self.desk.connect(Launch::User).unwrap();
        let request = Request::OpenWindow {
            title: format!("{app} {}", self.desk.stack().count() + 1),
            app_id: app.to_owned(),
            size: DeskSize::new(400.0, 300.0),
            style: livspeil_desk::WindowStyle::Framed,
        };
        let Ok(Reply::Opened(id)) = self.desk.request(client, request) else {
            panic!("no window");
        };
        self.tell();
        self.hear();
        id
    }

    fn at(&self, name: &str) -> livspeil_ui_layout::Rect {
        let found = self.h.app.find(name).unwrap_or_else(|| panic!("no {name}"));
        self.h.app.visual_bounds(found).unwrap()
    }

    fn is_there(&self, name: &str) -> bool {
        self.h.app.find(name).is_some()
    }

    /// The middle of the icon of `name`: its place goes on to the edge.
    fn middle(&self, name: &str) -> Point {
        let at = self.at(name);
        Point::new(at.center().x, at.y + 25.0)
    }

    fn press(&mut self, name: &str) {
        let at = self.middle(name);
        self.h.click(at.x, at.y);
        self.hear();
    }

    /// What is in the row, from left to right and from top to bottom.
    fn row(&self) -> Vec<String> {
        let names = [
            "Ant", "Bee", "Cat", "Dog", "Eel", "Fox", "Gnu", "Hen", "Ibis", "Jay",
        ];
        let mut found: Vec<(f32, f32, String)> = names
            .iter()
            .filter(|n| self.is_there(&format!("dock:{n}")))
            .map(|n| {
                let at = self.at(&format!("dock:{n}"));
                (at.y.round(), at.x, (*n).to_owned())
            })
            .collect();
        found.sort_by(|a, b| (a.0, a.1).partial_cmp(&(b.0, b.1)).unwrap());
        found.into_iter().map(|(.., name)| name).collect()
    }

    fn kept(&self) -> Vec<String> {
        let kept = self.shell.kept(&self.h.app);
        kept.iter().map(|id| id.replace(".desktop", "")).collect()
    }

    fn drag(&mut self, from: Point, to: Point, let_go: bool) {
        self.h.pointer_move(from.x, from.y);
        self.h.pointer_down(from.x, from.y);
        for part in 1..=8 {
            let part = part as f32 / 8.0;
            let (x, y) = (
                from.x + (to.x - from.x) * part,
                from.y + (to.y - from.y) * part,
            );
            self.h.pointer_move(x, y);
            self.h.step();
        }
        self.h.run_until_idle(400);
        if let_go {
            self.h.pointer_up(to.x, to.y);
            self.hear();
        }
    }

    fn right_click(&mut self, position: Point) {
        for kind in [
            PointerKind::Down(MouseButton::Right),
            PointerKind::Up(MouseButton::Right),
        ] {
            self.h.app.dispatch(InputEvent::Pointer(PointerEvent {
                kind,
                position,
                modifiers: Modifiers::NONE,
                time: self.h.now(),
            }));
        }
    }

    fn started(&mut self) -> Vec<String> {
        let asked = std::mem::take(&mut self.asked);
        let started = asked.into_iter().filter_map(|a| match a {
            Ask::Start(id) => Some(id.replace(".desktop", "")),
            _ => None,
        });
        started.collect()
    }

    fn says(&self, words: &str) -> bool {
        let scene = self.h.scene().unwrap();
        self.h.app.dump_scene(scene).contains(words)
    }

    fn expanded(&self) -> bool {
        self.shell.shows_board(&self.h.app)
    }
}

#[test]
fn k41_it_has_the_kept_apps_and_the_others_that_are_open() {
    let mut f = fx(&["cat", "ant", "gone"]);
    assert_eq!(
        f.row(),
        ["Cat", "Ant"],
        "what is not installed is not shown"
    );
    assert!(f.asked.contains(&Ask::Reserve(Edge::Bottom, 64)));
    f.open("bee");
    f.open("ant");
    f.open("bee");
    assert_eq!(f.row(), ["Cat", "Ant", "Bee"], "each app once");
    // An app without a desktop file, and one that does not say what it is.
    f.open("org.example.Odd");
    let nameless = f.open("");
    assert!(f.is_there("dock:Odd"));
    let title = f.desk.surface(nameless).unwrap().title().to_owned();
    assert!(f.is_there(&format!("dock:{title}")));
    let left = |name: &str| f.at(name).x;
    assert!(left("dock-expand") < left("dock-find") && left("dock-find") < left("dock:Ant"));
    assert_eq!(f.kept(), ["cat", "ant", "gone"], "it may be back");
}

#[test]
fn k42_a_press_starts_an_app_shows_it_and_goes_through_its_windows() {
    let mut f = fx(&["ant", "bee"]);
    f.press("dock:Ant");
    assert_eq!(f.started(), ["ant"]);
    f.press("dock:Ant");
    assert!(f.started().is_empty(), "it is on its way");
    let [a, b, c] = [f.open("ant"), f.open("ant"), f.open("bee")];
    assert_eq!(f.desk.focus(), Some(c));
    f.press("dock:Ant");
    assert_eq!(f.desk.focus(), Some(b), "the one used last");
    f.press("dock:Ant");
    assert_eq!(f.desk.focus(), Some(a), "then the next");
    f.press("dock:Ant");
    assert_eq!(f.desk.focus(), Some(b));
    f.press("dock:Bee");
    f.asked.clear();
    f.press("dock:Bee");
    assert!(f.asked.is_empty(), "it has the one window");
    // One that is put away comes last.
    f.command(Command::Minimize(b));
    f.command(Command::Focus(c));
    f.press("dock:Ant");
    assert_eq!(f.desk.focus(), Some(a));
    f.command(Command::Minimize(a));
    f.command(Command::Focus(c));
    f.press("dock:Ant");
    assert!(f.desk.focus() == Some(a) || f.desk.focus() == Some(b));
    // The keyboard stays with the desktop all along.
    let desktop = f.h.app.find("desktop").unwrap();
    assert!(f.h.app.keys_reach(desktop));
}

#[test]
fn k43_a_press_at_the_edge_of_the_screen_counts() {
    let mut f = fx(&["ant"]);
    let x = f.middle("dock:Ant").x;
    f.h.click(x, H - 1.0);
    f.hear();
    assert_eq!(f.started(), ["ant"]);
    // Beside the dock there is nothing of it.
    let under = |f: &Fx, x: f32, y: f32| f.h.app.hit_test(Point::new(x, y));
    let desktop = f.h.app.find("desktop");
    assert_eq!(under(&f, 100.0, H - 1.0), desktop);
    assert_ne!(under(&f, x, H - 1.0), desktop);
}

#[test]
fn k44_it_expands_to_the_board_and_back() {
    let mut f = fx(&["ant", "bee"]);
    let expand = f.at("dock-expand");
    f.press("dock-expand");
    assert!(f.expanded() && f.is_there("dock-apps:Jay"));
    assert_eq!(f.at("dock-expand"), expand, "it stays under the pointer");
    let board = f.at("board");
    f.press("dock-expand");
    assert!(!f.expanded() && !f.is_there("board"));
    // Escape, a press beside it, and an app that is chosen close it too.
    f.press("dock-expand");
    f.h.key("escape");
    f.hear();
    assert!(!f.expanded());
    f.press("dock-expand");
    f.h.click(20.0, 20.0);
    f.hear();
    assert!(!f.expanded());
    f.press("dock-expand");
    f.press("dock-apps:Jay");
    assert!(!f.expanded());
    assert_eq!(f.started(), ["jay"]);
    let desktop = f.h.app.find("desktop").unwrap();
    assert!(f.h.app.keys_reach(desktop), "the keyboard is back");
    // It is as large whatever is kept, and windows never make room for it.
    for id in ["cat", "dog", "eel", "fox", "gnu", "hen", "ibis"] {
        f.open(id);
    }
    assert_eq!(f.row().len(), 10, "with the one on its way");
    let y = f.at("dock:Ant").y;
    assert!(f.row().iter().all(|n| f.at(&format!("dock:{n}")).y == y));
    f.press("dock-expand");
    assert_eq!(
        f.at("board"),
        livspeil_ui_layout::Rect {
            y: f.at("board").y,
            ..board
        }
    );
    assert!(f.at("dock:Ibis").y > f.at("dock:Ant").y, "it wraps");
    let rooms = f.asked.iter().filter(|a| matches!(a, Ask::Reserve(..)));
    assert_eq!(rooms.count(), 0, "the room is the closed dock's");
}

#[test]
fn k45_the_search_is_in_the_dock_and_typing_goes_there() {
    let mut f = fx(&["ant"]);
    f.press("dock-find");
    assert!(f.expanded() && f.is_there("dock-search-query"));
    f.h.type_text("do");
    f.hear();
    f.h.key("enter");
    f.hear();
    assert!(!f.expanded());
    assert_eq!(f.started(), ["dog"]);
    f.press("dock-find");
    f.press("dock-find");
    assert!(!f.expanded(), "the same icon closes it");
    // From all apps, typing finds, with the first letter too.
    f.press("dock-expand");
    f.h.type_text("e");
    f.hear();
    assert!(f.is_there("dock-search:Eel"));
    f.h.type_text("el");
    f.hear();
    f.h.key("enter");
    f.hear();
    assert_eq!(f.started(), ["eel"]);
    // The arrows and Enter among all apps.
    f.press("dock-expand");
    for key in ["down", "right", "down", "enter"] {
        f.h.key(key);
        f.hear();
    }
    assert_eq!(f.started(), ["jay"], "from the first, one on, a row down");
}

#[test]
fn k46_apps_are_dragged_within_it_out_of_it_and_into_it() {
    let mut f = fx(&["ant", "bee", "cat"]);
    let (ant, cat) = (f.middle("dock:Ant"), f.middle("dock:Cat"));
    f.drag(ant, Point::new(cat.x + 4.0, cat.y), true);
    assert_eq!(
        (f.kept(), f.row()),
        (
            vec!["bee".into(), "cat".into(), "ant".into()],
            vec!["Bee".into(), "Cat".into(), "Ant".into()]
        )
    );
    assert!(f.started().is_empty(), "a drag is no press");
    // Out of it, and Escape puts it back.
    let bee = f.middle("dock:Bee");
    f.drag(bee, Point::new(300.0, 300.0), false);
    assert!(f.is_there("dock-says"));
    f.h.key("escape");
    f.h.pointer_up(300.0, 300.0);
    f.hear();
    assert_eq!(f.kept(), ["bee", "cat", "ant"]);
    f.drag(bee, Point::new(300.0, 300.0), true);
    assert_eq!(
        (f.kept(), f.row().len()),
        (vec!["cat".into(), "ant".into()], 2)
    );
    // One that is open stays in it, and is kept when it is dragged in.
    f.open("dog");
    let (dog, cat) = (f.middle("dock:Dog"), f.middle("dock:Cat"));
    f.drag(dog, Point::new(300.0, 300.0), true);
    assert_eq!((f.kept().len(), f.row().len()), (2, 3), "it was not kept");
    f.drag(dog, Point::new(cat.x - 4.0, cat.y), true);
    assert_eq!(f.kept(), ["dog", "cat", "ant"]);
    // From the board, which stays open.
    f.press("dock-expand");
    let (gnu, ant) = (f.at("dock-apps:Gnu").center(), f.middle("dock:Ant"));
    f.drag(gnu, Point::new(ant.x - 30.0, ant.y), true);
    assert!(f.expanded());
    assert_eq!(f.kept(), ["dog", "cat", "gnu", "ant"]);
}

#[test]
fn k47_its_menu_has_what_applies() {
    let mut f = fx(&["ant"]);
    let menu = |f: &mut Fx, name: &str| {
        let at = f.middle(name);
        f.right_click(at);
        f.h.run_until_idle(400);
        let scene = f.h.scene().unwrap();
        f.h.app.dump_scene(scene)
    };
    let shown = menu(&mut f, "dock:Ant");
    assert!(shown.contains("Open") && shown.contains("Remove from dock"));
    assert!(!shown.contains("Quit"), "it is not open");
    f.h.key("escape");
    f.open("bee");
    let shown = menu(&mut f, "dock:Bee");
    for words in ["bee 1", "New window", "Keep in dock", "Quit"] {
        assert!(shown.contains(words), "{words}");
    }
    assert!(!shown.contains("Remove from dock"));
    for _ in 0..3 {
        f.h.key("down");
    }
    f.h.key("enter");
    f.hear();
    assert_eq!(f.kept(), ["ant", "bee"]);
    // "Quit" is for every window under the icon, whatever each calls itself.
    let (one, two) = (f.open("cat"), f.open("Cat"));
    f.press("dock-expand");
    f.asked.clear();
    menu(&mut f, "dock:Cat");
    f.hear();
    assert_eq!(f.asked, [], "the menu is only opened");
    let quit = f.at("menuitem:Quit").center();
    f.h.click(quit.x, quit.y);
    f.asked.clear();
    f.hear();
    let close = |id| Ask::Window(id, WindowAsk::Close);
    assert_eq!(f.asked, [close(one), close(two)]);
    assert!(!f.expanded(), "what they may ask is not behind it");
}

#[test]
fn k48_over_a_fullscreen_window_it_is_out_until_it_is_called() {
    let mut f = fx(&["ant"]);
    let w = f.open("bee");
    f.command(Command::ToggleFullscreen(w));
    assert!(!f.is_there("dock"), "nothing is drawn over it");
    let reveal = |f: &mut Fx, revealed| {
        let screen = Screen {
            revealed,
            ..told(&f.desk).screen
        };
        f.core.tell(vec![Change::Screen(screen)]);
        f.hear();
    };
    reveal(&mut f, Some(Edge::Top));
    assert!(!f.is_there("dock"), "that is the menubar's edge");
    reveal(&mut f, Some(Edge::Bottom));
    assert!(f.is_there("dock"));
    f.press("dock-expand");
    reveal(&mut f, None);
    assert!(f.expanded() && f.is_there("dock"), "it is in use");
    f.h.key("escape");
    f.hear();
    assert!(!f.is_there("dock"));
    // A menu of its own keeps it, and one of the menubar's does not.
    reveal(&mut f, Some(Edge::Bottom));
    let at = f.middle("dock:Ant");
    f.right_click(at);
    f.hear();
    reveal(&mut f, None);
    assert!(f.is_there("dock"));
    f.h.key("escape");
    f.hear();
    assert!(!f.is_there("dock"));
    reveal(&mut f, Some(Edge::Top));
    let title = f.at("menubar:Window").center();
    f.h.click(title.x, title.y);
    f.hear();
    assert!(f.says("Leave fullscreen"));
    assert!(!f.is_there("dock"));
}

#[test]
fn k51_new_sizes_are_there_at_once() {
    let mut f = fx(&["ant", "bee"]);
    f.asked.clear();
    let theme = Theme::parse("[components.dock]\nicon_size = 60\nmargin = 10\n").unwrap();
    f.h.app.set_theme(theme);
    f.hear();
    assert_eq!(f.at("dock:Bee").x - f.at("dock:Ant").x, 67.0);
    assert_eq!(f.asked, [Ask::Reserve(Edge::Bottom, 84)]);
}

/// The board is drawn for a moment after it closed, and the row with it.
#[test]
fn k52_a_press_while_the_board_closes_counts_once() {
    let mut f = fx(&["ant"]);
    f.press("dock-expand");
    f.h.key("escape");
    for _ in 0..4 {
        f.h.step();
    }
    let at = f.middle("dock:Ant");
    f.h.pointer_move(at.x, at.y);
    f.h.pointer_down(at.x, at.y);
    for _ in 0..30 {
        f.h.step();
    }
    f.h.pointer_up(at.x, at.y);
    f.hear();
    assert_eq!(f.started(), ["ant"]);
}

#[test]
fn k49_an_app_on_its_way_is_there_until_it_has_a_window_or_takes_too_long() {
    let mut f = fx(&[]);
    f.press("dock-expand");
    f.press("dock-apps:Ant");
    assert_eq!(f.row(), ["Ant"], "it says that it starts");
    f.open("ant");
    assert_eq!(f.row(), ["Ant"]);
    f.press("dock-expand");
    f.press("dock-apps:Bee");
    assert_eq!(f.row(), ["Ant", "Bee"]);
    let later = std::time::Instant::now() + Duration::from_secs(11);
    f.h.app.run_timers(later);
    f.hear();
    assert_eq!(f.row(), ["Ant"], "it has none");
}

/// While the board closes the dock goes from the one place it is drawn in to
/// the other, and is in one of them in every frame, whatever else happens.
#[test]
fn k53_the_dock_is_there_in_every_frame_of_the_boards_closing() {
    let seen = |f: &mut Fx, what: &str| {
        for frame in 0..40 {
            f.h.step();
            assert!(f.is_there("dock-plate"), "{what}, frame {frame}");
        }
        assert!(!f.expanded() && !f.is_there("board"), "{what}");
    };
    let mut f = fx(&["ant", "bee"]);
    f.h.app
        .set_motion(MotionConfig::parse("speed = 0").unwrap());
    f.press("dock-expand");
    f.h.key("escape");
    seen(&mut f, "without motion");
    // Something else is over the desktop from some frame on: the name of an
    // app under the pointer.
    for at in 0..20 {
        let mut f = fx(&["ant", "bee"]);
        f.press("dock-expand");
        f.h.pointer_move(20.0, 20.0);
        f.h.key("escape");
        for _ in 0..at {
            f.h.step();
            assert!(f.is_there("dock-plate"), "before {at}");
        }
        let ant = f.middle("dock:Ant");
        f.h.pointer_move(ant.x, ant.y);
        seen(&mut f, &format!("a name at {at}"));
    }
}

/// Assistive technology presses without a pointer.
#[test]
fn k54_a_press_on_the_closing_board_is_not_remembered() {
    let mut f = fx(&["ant", "bee"]);
    f.press("dock-expand");
    f.h.key("escape");
    f.h.step();
    let ant = f.middle("dock:Ant");
    f.h.pointer_move(ant.x, ant.y);
    f.h.pointer_down(ant.x, ant.y);
    for _ in 0..40 {
        f.h.step();
    }
    f.h.pointer_up(ant.x, ant.y);
    f.hear();
    assert_eq!(f.started(), ["ant"]);
    let w = f.open("ant");
    f.open("bee");
    let found = f.h.app.find("dock:Ant").unwrap();
    let press = livspeil_ui_core::SemanticRequest::Activate;
    f.h.app.perform_semantic_action(found, press).unwrap();
    f.hear();
    assert_eq!(f.desk.focus(), Some(w));
}

/// An icon is read at the screen's scale, a pixel of it a pixel of the screen,
/// and read again when the scale changes; its logo lies in the middle, as many
/// pixels on each side.
#[test]
fn k54_icons_are_read_at_the_screen_s_scale() {
    let mut f = fx(&["ant"]);
    let data = tempfile::tempdir().unwrap();
    let apps = data.path().join("applications");
    let logos = data.path().join("icons/hicolor/scalable/apps");
    std::fs::create_dir_all(&apps).unwrap();
    std::fs::create_dir_all(&logos).unwrap();
    let entry = "[Desktop Entry]\nType=Application\nName=Ant\nExec=true\nIcon=ant\n";
    std::fs::write(apps.join("ant.desktop"), entry).unwrap();
    let square = r#"<svg xmlns="http://www.w3.org/2000/svg" width="8" height="8"><path fill="red" d="M0 0h8v8H0z"/></svg>"#;
    std::fs::write(logos.join("ant.svg"), square).unwrap();
    let installed = livspeil_apps::Installed::new(vec![apps], None);
    f.shell.set_apps(&mut f.h.app, Catalog::read(installed));
    for (scale, px) in [(1.0, 44), (4.0 / 3.0, 59), (1.5, 66), (2.0, 88)] {
        f.h.app.set_scale_factor(scale);
        let icon = read_picture(&mut f, "dock:Ant", px);
        let icon = icon.unwrap_or_else(|| panic!("at {scale}: not read at {px} px"));
        let red = |x: u32, y: u32| icon.rgba()[((y * px + x) * 4) as usize] > 128;
        let across: Vec<u32> = (0..px).filter(|&x| red(x, px / 2)).collect();
        let down: Vec<u32> = (0..px).filter(|&y| red(px / 2, y)).collect();
        let margins = |v: &[u32]| (v[0], px - 1 - v[v.len() - 1]);
        let (left, right) = margins(&across);
        let (top, bottom) = margins(&down);
        assert_eq!(
            (left, top),
            (right, bottom),
            "at {scale}: as many on each side"
        );
    }
}

/// The picture drawn in the dock's button `name` once it is `px` wide: the
/// icons are read on another thread, beside the frames.
fn read_picture(f: &mut Fx, name: &str, px: u32) -> Option<livspeil_ui_core::ImageData> {
    (0..400).find_map(|_| {
        std::thread::sleep(Duration::from_millis(5));
        f.h.app
            .run_timers(std::time::Instant::now() + Duration::from_secs(1));
        f.hear();
        let at = f.at(name);
        let scene = f.h.scene()?;
        scene.commands.iter().find_map(|c| match c {
            livspeil_ui_core::PaintCmd::Image(i) if at.contains(i.rect.center()) => {
                Some(i.data.clone()).filter(|d| d.width() == px)
            }
            _ => None,
        })
    })
}
