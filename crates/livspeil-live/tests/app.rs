// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Live Mode driven through its window, headless: pointer, keys, menus,
//! motion and clients that fail (plan section J). Case ids are those of
//! `docs/desk-test-plan.md`.

use std::time::Duration;

use livspeil_desk::{Desktop, Launch, Layout, Rect, Request, Size, SurfaceId, WindowState};
use livspeil_live::{
    Blank, Client, ClientEvent, Live, MOD, Mounted, Outbox, RULES_TAG, mount, rules_changed,
};
use livspeil_ui_core::{App, Element, ElementId, TestHost, div};
use livspeil_ui_layout::{Point, Size as ViewSize};
use livspeil_ui_paint::{FontSystem as PaintFonts, PaintBridge};
use livspeil_ui_text::FontSystem;
use livspeil_ui_theme::{ConfigEvent, MotionConfig, Theme};
use livspeil_ui_widgets::Env;

const W: f32 = 1200.0;
const H: f32 = 800.0;

struct Fx {
    h: TestHost,
    m: Mounted,
    _bridge: PaintBridge,
}

fn fx() -> Fx {
    fx_with(|_| {})
}

/// The desktop with one blank window, after `setup` had its say.
fn fx_with(setup: impl FnOnce(&mut Live)) -> Fx {
    let bridge = PaintBridge::new(PaintFonts::test());
    let mut app = App::new();
    app.set_text_measurer(bridge.text.measurer());
    let env = Env::new(&mut app, FontSystem::test());
    let mut live = Live::new(Rect::new(0.0, 0.0, W, H));
    setup(&mut live);
    live.launch(Launch::User, Box::new(Blank::new("Window 1")))
        .unwrap();
    let m = mount(&mut app, &env, live, 0.0);
    let mut h = TestHost::new(app, ViewSize::new(W, H));
    h.run_until_idle(1000);
    Fx {
        h,
        m,
        _bridge: bridge,
    }
}

impl Fx {
    fn desktop(&self) -> &Desktop {
        self.m.live.read(&self.h.app).desktop()
    }

    fn id(&self, title: &str) -> SurfaceId {
        self.desktop()
            .stack()
            .find(|s| s.title() == title)
            .map(|s| s.id())
            .unwrap_or_else(|| panic!("no window {title}"))
    }

    fn rect(&self, title: &str) -> Rect {
        self.desktop().surface(self.id(title)).unwrap().rect()
    }

    fn el(&self, name: &str) -> ElementId {
        self.h
            .app
            .find(name)
            .unwrap_or_else(|| panic!("no element {name}\n{}", self.h.app.dump_tree()))
    }

    /// Where the element is on screen now.
    fn seen(&self, id: ElementId) -> livspeil_ui_layout::Rect {
        self.h.app.visual_bounds(id).expect("laid out")
    }

    /// A part of a window's frame: its title bar, or a button or resize
    /// edge by key.
    fn part(&self, title: &str, path: &[&str]) -> ElementId {
        path.iter()
            .fold(self.el(&format!("window:{title}")), |id, key| id.child(key))
    }

    fn title_bar(&self, title: &str) -> Point {
        let r = self.rect(title);
        Point::new(r.x + 60.0, r.y + 18.0)
    }

    fn press(&mut self, id: ElementId) {
        let c = self.seen(id).center();
        self.h.click(c.x, c.y);
        self.settle();
    }

    /// The desktop modifier with `keys`.
    fn key(&mut self, keys: &str) {
        self.h.key(&format!("{MOD}-{keys}"));
        self.settle();
    }

    fn settle(&mut self) {
        self.h.run_until_idle(2000);
    }

    fn drag(&mut self, from: Point, to: Point) {
        self.h.drag(from, to, 8);
        self.settle();
    }

    fn text(&self) -> String {
        self.h.app.dump_scene(self.h.scene().expect("a frame"))
    }

    fn windows(&self) -> Vec<String> {
        self.desktop()
            .stack()
            .map(|s| s.title().to_owned())
            .collect()
    }

    fn focused(&self) -> Option<String> {
        let d = self.desktop();
        d.focus()
            .and_then(|f| d.surface(f))
            .map(|s| s.title().to_owned())
    }
}

fn close(a: Rect, b: Rect) -> bool {
    let near = |x: f32, y: f32| (x - y).abs() < 0.5;
    near(a.x, b.x) && near(a.y, b.y) && near(a.width, b.width) && near(a.height, b.height)
}

fn as_view(r: Rect) -> livspeil_ui_layout::Rect {
    livspeil_ui_layout::Rect::new(r.x, r.y, r.width, r.height)
}

#[test]
fn j01_the_desktop_starts_with_one_window_and_takes_the_keyboard() {
    let f = fx();
    assert_eq!(f.windows(), ["Window 1"]);
    assert_eq!(f.focused().as_deref(), Some("Window 1"));
    assert_eq!(f.h.app.focused(), Some(f.el("desktop")));
    assert!(f.text().contains("Window 1"));
}

#[test]
fn j02_dragging_the_title_bar_moves_the_window() {
    let mut f = fx();
    let before = f.rect("Window 1");
    let from = f.title_bar("Window 1");
    f.drag(from, Point::new(from.x + 100.0, from.y + 50.0));
    let after = f.rect("Window 1");
    assert!(close(
        after,
        Rect::new(
            before.x + 100.0,
            before.y + 50.0,
            before.width,
            before.height
        )
    ));
    assert_eq!(f.seen(f.el("window:Window 1")), as_view(after));
}

#[test]
fn j03_a_window_dragged_off_the_desktop_stays_within_reach() {
    let mut f = fx();
    let from = f.title_bar("Window 1");
    f.drag(from, Point::new(5000.0, 5000.0));
    let r = f.rect("Window 1");
    assert!(r.x <= W - 64.0 && r.y <= H - 36.0, "{r:?}");
}

#[test]
fn j04_arrange_fills_and_restores() {
    let mut f = fx();
    let before = f.rect("Window 1");
    let arrange = f.part("Window 1", &["title-bar", "Arrange"]);
    f.press(arrange);
    assert_eq!(f.rect("Window 1"), Rect::new(0.0, 0.0, W, H));
    let arrange = f.part("Window 1", &["title-bar", "Arrange"]);
    f.press(arrange);
    assert_eq!(f.rect("Window 1"), before);
}

#[test]
fn j05_close_asks_the_client_and_the_window_goes() {
    let mut f = fx();
    let closer = f.part("Window 1", &["title-bar", "Close"]);
    f.press(closer);
    assert!(f.windows().is_empty());
    assert!(
        f.h.app.find("window:Window 1").is_none(),
        "its copy faded and went"
    );
}

#[test]
fn j06_resting_on_arrange_opens_its_menu_after_the_delay() {
    let mut f = fx();
    let arrange = f.part("Window 1", &["title-bar", "Arrange"]);
    let c = f.seen(arrange).center();
    f.h.pointer_move(c.x, c.y);
    f.h.advance(Duration::from_millis(250));
    assert!(
        f.h.app.find("menuitem:Left half").is_none(),
        "not before 0.4 s"
    );
    f.h.pointer_move(c.x + 1.0, c.y);
    f.h.advance(Duration::from_millis(300));
    assert!(f.h.app.find("menuitem:Left half").is_some(), "{}", f.text());
    assert!(f.text().contains("Right half"));
}

#[test]
fn j07_choosing_from_the_arrange_menu_arranges() {
    let mut f = fx();
    let arrange = f.part("Window 1", &["title-bar", "Arrange"]);
    let c = f.seen(arrange).center();
    f.h.pointer_move(c.x, c.y);
    f.h.advance(Duration::from_millis(600));
    let item = f.el("menuitem:Left half");
    f.press(item);
    assert_eq!(f.rect("Window 1"), Rect::new(8.0, 8.0, 588.0, 784.0));
}

#[test]
fn j08_the_menu_offers_tiling_and_other_workspaces_when_they_apply() {
    let mut f = fx();
    f.key("l");
    f.key("n");
    f.key("1");
    let arrange = f.part("Window 1", &["title-bar", "Arrange"]);
    let c = f.seen(arrange).center();
    f.h.pointer_move(c.x, c.y);
    f.h.advance(Duration::from_millis(600));
    assert!(f.h.app.find("menuitem:Float").is_some(), "{}", f.text());
    assert!(f.h.app.find("menuitem:Move to workspace").is_some());
}

#[test]
fn j09_keys_open_focus_arrange_and_close() {
    let mut f = fx();
    f.key("enter");
    assert_eq!(f.windows(), ["Window 1", "Window 2"]);
    assert_eq!(f.focused().as_deref(), Some("Window 2"));
    f.key("tab");
    assert_eq!(f.focused().as_deref(), Some("Window 1"));
    f.key("ctrl-left");
    assert_eq!(f.rect("Window 1"), Rect::new(8.0, 8.0, 588.0, 784.0));
    f.key("f");
    assert_eq!(f.rect("Window 1"), Rect::new(0.0, 0.0, W, H));
    f.key("f");
    f.key("q");
    assert_eq!(f.windows(), ["Window 2"]);
}

#[test]
fn j10_keys_tile_and_move_between_workspaces() {
    let mut f = fx();
    f.key("enter");
    f.key("l");
    assert_eq!(f.desktop().workspaces()[0].layout(), Layout::Dwindle);
    assert_eq!(f.rect("Window 1"), Rect::new(8.0, 8.0, 588.0, 784.0));
    f.key("shift-left");
    assert_eq!(f.rect("Window 2"), Rect::new(8.0, 8.0, 588.0, 784.0));
    f.key("n");
    assert_eq!(f.desktop().shown_workspace(), 1);
    assert!(f.windows().is_empty());
    f.key("1");
    f.key("shift-2");
    assert_eq!(f.windows().len(), 1);
    assert_eq!(f.desktop().stack_on(1).count(), 1);
    f.key("v");
    assert_eq!(
        f.desktop()
            .surface(f.desktop().focus().unwrap())
            .unwrap()
            .state(),
        WindowState::Floating
    );
}

#[test]
fn j11_dragging_an_edge_resizes_and_stops_at_the_smallest_size() {
    let mut f = fx();
    let before = f.rect("Window 1");
    let edge = f.part("Window 1", &["right"]);
    let c = f.seen(edge).center();
    f.drag(c, Point::new(c.x + 100.0, c.y));
    let r = f.rect("Window 1");
    assert!((r.width - (before.width + 100.0)).abs() < 0.5, "{r:?}");
    assert_eq!(r.x, before.x);
    let edge = f.part("Window 1", &["right"]);
    let c = f.seen(edge).center();
    f.drag(c, Point::new(c.x - 2000.0, c.y));
    assert_eq!(f.rect("Window 1").width, 200.0);
}

#[test]
fn j12_a_tile_dropped_on_another_trades_places() {
    let mut f = fx();
    f.key("enter");
    f.key("l");
    let (one, two) = (f.rect("Window 1"), f.rect("Window 2"));
    let from = f.title_bar("Window 1");
    let to = Point::new(two.x + two.width / 2.0, two.y + two.height / 2.0);
    f.drag(from, to);
    assert_eq!((f.rect("Window 1"), f.rect("Window 2")), (two, one));
}

#[test]
fn j13_while_a_tile_is_resized_its_neighbour_follows() {
    let mut f = fx();
    f.key("enter");
    f.key("l");
    let edge = f.part("Window 1", &["right"]);
    let c = f.seen(edge).center();
    f.h.pointer_down(c.x, c.y);
    for i in 1..=8 {
        f.h.pointer_move(c.x - 25.0 * i as f32, c.y);
        f.h.step();
    }
    f.h.run_until_idle(2000);
    let neighbour = f.seen(f.el("window:Window 2"));
    assert!(
        neighbour.x < 604.0 - 150.0,
        "it followed before release: {neighbour:?}"
    );
    f.h.pointer_up(c.x - 200.0, c.y);
    f.settle();
    let after = f.rect("Window 2");
    assert!(
        (after.x - neighbour.x).abs() < 1.0,
        "release changes nothing: {after:?}"
    );
}

#[test]
fn j14_windows_move_on_a_spring_and_settle_exactly() {
    let mut f = fx();
    f.key("enter");
    f.h.key(&format!("{MOD}-f"));
    f.h.step();
    let mid = f.seen(f.el("window:Window 2"));
    assert!(mid.width < W - 1.0, "moving at first: {mid:?}");
    f.settle();
    assert_eq!(f.seen(f.el("window:Window 2")), as_view(f.rect("Window 2")));
}

#[test]
fn j15_a_new_window_grows_in_and_a_closed_one_fades_out() {
    let mut f = fx();
    f.h.key(&format!("{MOD}-enter"));
    f.h.step();
    let opening = f.seen(f.el("window:Window 2"));
    assert!(opening.width < f.rect("Window 2").width, "{opening:?}");
    f.settle();
    f.h.key(&format!("{MOD}-q"));
    f.h.step();
    f.h.step();
    assert!(
        f.h.app.find("window:Window 2").is_some(),
        "its copy is still there"
    );
    assert_eq!(f.windows(), ["Window 1"]);
    f.settle();
    assert!(f.h.app.find("window:Window 2").is_none());
}

#[test]
fn j16_workspaces_slide_and_the_leaving_one_goes_when_done() {
    let mut f = fx();
    f.key("n");
    f.h.key(&format!("{MOD}-["));
    f.h.step();
    assert!(f.h.app.find("window:Window 1").is_some());
    let mid = f.seen(f.el("window:Window 1"));
    assert!(
        mid.x < f.rect("Window 1").x - 1.0,
        "it slides in from the left: {mid:?}"
    );
    f.settle();
    assert_eq!(f.seen(f.el("window:Window 1")), as_view(f.rect("Window 1")));
}

#[test]
fn j17_with_reduce_motion_everything_is_where_it_goes_at_once() {
    let mut f = fx();
    f.h.app.set_motion(MotionConfig {
        reduce_motion: true,
        ..MotionConfig::default()
    });
    f.settle();
    f.h.key(&format!("{MOD}-f"));
    f.h.step();
    assert_eq!(f.seen(f.el("window:Window 1")), as_view(f.rect("Window 1")));
    f.h.key(&format!("{MOD}-q"));
    f.h.step();
    f.h.step();
    assert!(f.h.app.find("window:Window 1").is_none(), "no fading copy");
}

#[test]
fn j18_pressing_a_window_behind_brings_it_forward() {
    let mut f = fx();
    f.key("enter");
    let one = f.rect("Window 1");
    f.h.click(one.x + 20.0, one.y + 100.0);
    f.settle();
    assert_eq!(f.focused().as_deref(), Some("Window 1"));
    assert_eq!(f.windows(), ["Window 2", "Window 1"]);
}

/// A client whose drawing or event handling panics.
struct Broken {
    in_content: bool,
}

impl Client for Broken {
    fn start(&mut self, out: &mut Outbox) {
        out.send(Request::OpenWindow {
            title: "Broken".into(),
            app_id: "test.broken".into(),
            size: Size::new(500.0, 300.0),
        });
    }

    fn event(&mut self, event: ClientEvent, _out: &mut Outbox) {
        if !self.in_content && matches!(event, ClientEvent::CloseRequested(_)) {
            panic!("this client fails on purpose (test j19)");
        }
    }

    fn content(&mut self, _: SurfaceId, _: &Theme) -> Element {
        if self.in_content {
            panic!("this client fails on purpose (test j19)");
        }
        div()
    }
}

#[test]
fn j19_a_failing_client_is_contained_and_its_window_can_still_close() {
    let mut f = fx_with(|live| {
        live.launch(Launch::User, Box::new(Broken { in_content: true }))
            .unwrap();
    });
    assert!(f.text().contains("This window stopped responding."));
    assert!(f.windows().contains(&"Window 1".to_owned()));
    // Window 1 opened over it: bring it forward first.
    f.key("tab");
    let closer = f.part("Broken", &["title-bar", "Close"]);
    f.press(closer);
    assert_eq!(f.windows(), ["Window 1"]);

    let mut f = fx_with(|live| {
        live.launch(Launch::User, Box::new(Broken { in_content: false }))
            .unwrap();
    });
    f.key("tab");
    let closer = f.part("Broken", &["title-bar", "Close"]);
    f.press(closer);
    // It failed while asked: one press closes it without it.
    assert_eq!(f.windows(), ["Window 1"]);
}

#[test]
fn j20_a_rules_file_change_applies_and_a_bad_one_is_ignored() {
    let mut f = fx();
    let live = f.m.live;
    let good = ConfigEvent::Raw {
        tag: RULES_TAG,
        contents: Some("arrange_menu_delay = 1.5\n[[rule]]\nmatch = { title = \"Window 2\" }\nstate = \"filled\"\n".into()),
    };
    rules_changed(&mut f.h.app, live, &good);
    assert_eq!(
        f.desktop().rules().arrange_menu_delay,
        Duration::from_millis(1500)
    );
    let bad = ConfigEvent::Raw {
        tag: RULES_TAG,
        contents: Some("[[rule]]\nmatch = {}\n".into()),
    };
    rules_changed(&mut f.h.app, live, &bad);
    assert_eq!(
        f.desktop().rules().rules.len(),
        1,
        "the last good rules stay"
    );
    f.key("enter");
    assert_eq!(f.rect("Window 2"), Rect::new(0.0, 0.0, W, H));
    let gone = ConfigEvent::Raw {
        tag: RULES_TAG,
        contents: None,
    };
    rules_changed(&mut f.h.app, live, &gone);
    assert!(f.desktop().rules().rules.is_empty());
}

#[test]
fn j21_a_window_growing_or_shrinking_keeps_its_title_bar_size() {
    let mut f = fx();
    f.key("enter");
    let check = |f: &Fx, what: &str| {
        let window = f.seen(f.el("window:Window 2"));
        let bar = f.seen(f.part("Window 2", &["title-bar"]));
        assert!(
            (bar.height - livspeil_live::TITLE_BAR).abs() < 0.5,
            "{what}: the title bar is {bar:?}"
        );
        assert!(
            (bar.width - window.width).abs() < 1.5,
            "{what}: the title bar spans the window: {bar:?} in {window:?}"
        );
        window
    };
    f.h.key(&format!("{MOD}-f"));
    f.h.step();
    f.h.step();
    let growing = check(&f, "growing");
    assert!(growing.width < W - 1.0, "still moving: {growing:?}");
    f.settle();
    f.h.key(&format!("{MOD}-f"));
    f.h.key(&format!("{MOD}-l"));
    f.h.step();
    f.h.step();
    check(&f, "shrinking into a tile");
    f.settle();
    check(&f, "at rest");
}

#[test]
fn j22_resizing_the_window_lays_the_desktop_out_again_without_input() {
    let mut f = fx();
    f.key("enter");
    f.key("l");
    assert_eq!(f.rect("Window 1"), Rect::new(8.0, 8.0, 588.0, 784.0));
    f.h.app.set_viewport(ViewSize::new(800.0, 600.0));
    f.settle();
    assert_eq!(f.desktop().area(), Rect::new(0.0, 0.0, 800.0, 600.0));
    let left = f.rect("Window 1");
    assert_eq!(left, Rect::new(8.0, 8.0, 388.0, 584.0));
    let shown = f.seen(f.el("window:Window 1"));
    assert!((shown.width - left.width).abs() < 0.5, "{shown:?}");
    assert!((shown.height - left.height).abs() < 0.5, "{shown:?}");
}
