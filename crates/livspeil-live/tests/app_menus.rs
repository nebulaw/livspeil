// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The menus of apps in the menubar, driven through Live's window, headless,
//! with the sample's menus in the place of an app's (F14.1). Case ids are
//! those of `docs/test-plan.md`.

use livspeil_app_menus::{Command, ItemId, Row, Rows, Server, WindowMenus, pair};
use livspeil_desk::{Command as Desk, Launch, MenuPlace, Rect, Request, Size, SurfaceId};
use livspeil_live::sample_menus::Sample;
use livspeil_live::{Blank, Client, ClientEvent, Live, Mounted, Outbox, mount};
use livspeil_ui_core::{App, Element, TestHost, div};
use livspeil_ui_layout::{Point, Rect as Bounds, Size as ViewSize};
use livspeil_ui_paint::{FontSystem as PaintFonts, PaintBridge};
use livspeil_ui_text::FontSystem;
use livspeil_ui_theme::Theme;
use livspeil_ui_widgets::Env;

const H: f32 = 420.0;

/// An app that says that its menus are at its title.
struct Other(&'static str);

impl Client for Other {
    fn start(&mut self, out: &mut Outbox) {
        out.send(Request::OpenWindow {
            title: self.0.to_owned(),
            app_id: format!("test.{}", self.0.to_lowercase()),
            size: Size::new(300.0, 200.0),
            style: livspeil_desk::WindowStyle::Framed,
        });
    }

    fn event(&mut self, event: ClientEvent, out: &mut Outbox) {
        match event {
            ClientEvent::Opened(surface) => out.send(Request::SetMenu {
                surface,
                menu: Some(MenuPlace::Address {
                    service: ":1.7".to_owned(),
                    path: format!("/{}", self.0),
                }),
            }),
            ClientEvent::CloseRequested(surface) => out.send(Request::Destroy(surface)),
            _ => {}
        }
    }

    fn content(&mut self, _: SurfaceId, _: &Theme) -> Element {
        div()
    }
}

struct Fx {
    h: TestHost,
    m: Mounted,
    server: Server,
    sample: Sample,
    _bridge: PaintBridge,
}

/// The desktop with the sample window "Notes" and its menus.
fn fx(width: f32) -> Fx {
    let bridge = PaintBridge::new(PaintFonts::test());
    let mut app = App::new();
    app.set_text_measurer(bridge.text.measurer());
    let env = Env::new(&mut app, FontSystem::test());
    let mut live = Live::new(Rect::new(0.0, 0.0, width, H));
    live.launch(Launch::User, Box::new(Blank::new("Notes")))
        .unwrap();
    let m = mount(&mut app, &env, live, 0.0);
    let (menus, server) = pair(|| {});
    m.shell.set_app_menus(&mut app, menus);
    let mut f = Fx {
        h: TestHost::new(app, ViewSize::new(width, H)),
        m,
        server,
        sample: Sample::default(),
        _bridge: bridge,
    };
    f.settle();
    f
}

impl Fx {
    /// Draw until nothing moves, without the service.
    fn draw(&mut self) {
        self.h.run_until_idle(1000);
    }

    /// The service answers, and what it says is drawn.
    fn settle(&mut self) {
        self.draw();
        self.sample.answer_all(&self.server);
        self.m.shell.hear_app_menus(&mut self.h.app);
        self.draw();
    }

    /// The titles on the bar, from left to right.
    fn titles(&self) -> Vec<&'static str> {
        let known = "Livspeil Blank Letters Mail File Edit View Format Tools Help Post … Window";
        let at = |title: &&str| {
            let id = self.h.app.find(&format!("menubar:{title}"))?;
            Some(self.h.app.visual_bounds(id)?.x)
        };
        let mut titles: Vec<&str> = known.split(' ').filter(|t| at(t).is_some()).collect();
        titles.sort_by(|a, b| at(a).partial_cmp(&at(b)).unwrap());
        titles
    }

    fn seen(&self, name: &str) -> Bounds {
        let id = self.h.app.find(name);
        let id = id.unwrap_or_else(|| panic!("no {name}"));
        self.h.app.visual_bounds(id).unwrap()
    }

    fn has(&self, name: &str) -> bool {
        self.h.app.find(name).is_some()
    }

    fn press(&mut self, name: &str) {
        let Point { x, y } = self.seen(name).center();
        self.h.click(x, y);
    }

    fn launch(&mut self, app: impl Client + 'static) {
        self.m.live.update(&mut self.h.app, |l, cx| {
            l.launch(Launch::User, Box::new(app)).unwrap();
            cx.notify();
        });
    }

    fn command(&mut self, command: Desk) {
        self.m.live.update(&mut self.h.app, |l, cx| {
            l.command(command).unwrap();
            cx.notify();
        });
    }

    fn focused(&self) -> SurfaceId {
        let live = self.m.live.read(&self.h.app);
        live.desktop().focus().expect("a window has the keyboard")
    }
}

#[test]
fn j97_the_menubar_has_the_menus_of_the_app() {
    let mut f = fx(1280.0);
    // Livspeil's, under the manta, first.
    let all = "Livspeil Blank File Edit View Format Tools Help Window";
    assert_eq!(f.titles().join(" "), all);
    // One is filled only as it is opened.
    f.press("menubar:File");
    f.draw();
    let at = f.seen("menuitem:Open Recent").center();
    f.h.pointer_move(at.x, at.y);
    f.h.advance(std::time::Duration::from_millis(400));
    f.draw();
    assert!(!f.has("menu-level-1"), "an empty box");
    f.settle();
    assert!(f.has("menuitem:Letter.txt"));
    f.h.key("escape");
    f.h.key("escape");
    f.draw();
    // What is chosen is done, and seen the next time.
    f.press("menubar:View");
    f.draw();
    f.press("menuitem:Wrap Lines");
    f.settle();
    assert!(!f.has("menu-level-0"));
    f.press("menubar:View");
    f.draw();
    let id = f.h.app.find("menuitem:Wrap Lines").unwrap();
    let said = format!("{:?}", f.h.app.semantic_node(id));
    assert!(said.contains("checked: Some(On)"), "{said}");
}

/// The menus are the ones of the window with the keyboard, at once when it was
/// shown before, and an open one closes with its window.
#[test]
fn j98_the_menus_go_with_the_keyboard() {
    let mut f = fx(1280.0);
    let notes = f.focused();
    let all = f.titles();
    f.launch(Other("Letters"));
    f.draw();
    assert_eq!(
        f.titles(),
        ["Livspeil", "Letters", "Window"],
        "not the other's"
    );
    let its = |command| match command {
        Some(Command::Show(Some((window, MenuPlace::Address { path, .. })))) => (window, path),
        command => panic!("{command:?}"),
    };
    let (letters, path) = its(f.server.asked());
    assert_eq!((letters, path.as_str()), (f.focused().bits(), "/Letters"));

    f.command(Desk::Focus(notes));
    f.draw();
    assert_eq!(f.titles(), all, "without being told again");
    f.press("menubar:Edit");
    f.draw();
    assert!(f.has("menuitem:Copy"));
    f.launch(Other("Mail"));
    f.draw();
    assert!(!f.has("menuitem:Copy"));
    assert_eq!(f.titles(), ["Livspeil", "Mail", "Window"]);
    // Something told late of a window that lost the keyboard is not shown.
    f.server.tell(WindowMenus {
        window: letters,
        menus: vec![Row::Submenu {
            id: ItemId::new(1, 1),
            label: "Post".to_owned(),
            enabled: true,
            rows: Rows::Waiting,
        }],
    });
    f.m.shell.hear_app_menus(&mut f.h.app);
    f.draw();
    assert_eq!(f.titles(), ["Livspeil", "Mail", "Window"]);
}

/// The app hears what is opened, closed and chosen, in that order; and one
/// that does not answer is said not to.
#[test]
fn j99_an_app_hears_of_its_menus() {
    let mut f = fx(1280.0);
    let hears = |f: &Fx| -> Vec<Command> { std::iter::from_fn(|| f.server.asked()).collect() };
    let id = |n| ItemId::new(0, n);
    assert_eq!(hears(&f), []);
    f.press("menubar:Edit");
    f.draw();
    f.press("menuitem:Copy");
    f.draw();
    let heard = hears(&f);
    let said = [
        Command::Open(id(20)),
        Command::Close(id(20)),
        Command::Choose(id(24)),
    ];
    assert_eq!(heard, said);

    let window = f.focused().bits();
    let menu = |rows| WindowMenus {
        window,
        menus: vec![Row::Submenu {
            id: id(10),
            label: "File".to_owned(),
            enabled: true,
            rows,
        }],
    };
    f.server.tell(menu(Rows::Silent));
    f.m.shell.hear_app_menus(&mut f.h.app);
    f.draw();
    f.press("menubar:File");
    f.draw();
    assert!(f.has("menuitem:The app is not answering"));
}

/// What does not fit is in one menu, and nothing reaches the workspaces.
#[test]
fn j100_menus_that_do_not_fit_are_folded() {
    for width in [1280.0, 900.0, 700.0, 560.0, 420.0] {
        let mut f = fx(width);
        for _ in 0..3 {
            f.command(Desk::AddWorkspace);
        }
        f.command(Desk::ShowWorkspace(0));
        f.settle();
        let titles = f.titles();
        assert_eq!(titles.last(), Some(&"Window"));
        let last = f.seen("menubar:Window");
        assert!(last.right() <= f.seen("dots").x, "{width}: {titles:?}");
        // All of them are nine, Livspeil's first.
        assert_eq!(titles.len() < 9, titles.contains(&"…"));
    }
    let mut f = fx(700.0);
    assert!(f.has("menubar:File"));
    f.press("menubar:…");
    f.draw();
    let at = f.seen("menuitem:Tools").center();
    f.h.pointer_move(at.x, at.y);
    f.h.advance(std::time::Duration::from_millis(400));
    f.draw();
    assert!(f.has("menuitem:Count Words"));
}
