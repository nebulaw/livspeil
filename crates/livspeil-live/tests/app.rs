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

    /// The opacity of the element named `name`, as drawn.
    fn opacity(&self, name: &str) -> f32 {
        self.h.app.opacity_of(self.el(name)).expect("laid out")
    }

    /// Views drawn while `keys` (after the modifier) are pressed and
    /// everything they started settles.
    fn renders(&mut self, keys: &str) -> usize {
        self.h.key(&format!("{MOD}-{keys}"));
        self.renders_until_idle()
    }

    fn renders_until_idle(&mut self) -> usize {
        let mut n = 0;
        for _ in 0..2000 {
            if !self.h.app.needs_frame() {
                break;
            }
            n += self.h.step().map_or(0, |f| f.stats.views_rendered);
        }
        n
    }

    /// The desktop with `n` windows, the last one focused.
    fn with_windows(n: usize) -> Fx {
        let mut f = fx();
        for _ in 1..n {
            f.key("enter");
        }
        f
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
        f.h.app.find("leaving:Window 1").is_none(),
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
        f.h.app.find("leaving:Window 2").is_some(),
        "its copy is still there"
    );
    assert!(f.h.app.find("window:Window 2").is_none());
    assert_eq!(f.windows(), ["Window 1"]);
    f.settle();
    assert!(f.h.app.find("leaving:Window 2").is_none());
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
fn j17_with_reduce_motion_windows_are_placed_at_once_and_fade() {
    let mut f = fx();
    f.h.app.set_motion(MotionConfig {
        reduce_motion: true,
        ..MotionConfig::default()
    });
    f.settle();
    f.h.key(&format!("{MOD}-f"));
    f.h.step();
    assert_eq!(f.seen(f.el("window:Window 1")), as_view(f.rect("Window 1")));
    f.settle();

    // Opening: in place at once, fading in.
    f.h.key(&format!("{MOD}-enter"));
    f.h.step();
    f.h.step();
    let two = f.el("window:Window 2");
    assert_eq!(f.seen(two), as_view(f.rect("Window 2")), "no zoom");
    let o = f.opacity("window:Window 2");
    assert!(o > 0.0 && o < 1.0, "fading in: {o}");
    f.settle();
    assert_eq!(f.opacity("window:Window 2"), 1.0);

    // Closing: the copy stays in place and fades out.
    let at = f.rect("Window 2");
    f.h.key(&format!("{MOD}-q"));
    f.h.step();
    f.h.step();
    let copy = f.el("leaving:Window 2");
    assert_eq!(f.seen(copy), as_view(at), "no zoom");
    let o = f.opacity("leaving:Window 2");
    assert!(o > 0.0 && o < 1.0, "fading out: {o}");
    f.settle();
    assert!(f.h.app.find("leaving:Window 2").is_none());

    // A switch crossfades the two workspaces in place.
    f.h.key(&format!("{MOD}-n"));
    f.h.step();
    f.h.step();
    let (one, two) = (f.el("workspace:1"), f.el("workspace:2"));
    assert_eq!(f.seen(one).x, 0.0, "no slide");
    assert_eq!(f.seen(two).x, 0.0, "no slide");
    let (a, b) = (
        f.h.app.opacity_of(one).unwrap(),
        f.h.app.opacity_of(two).unwrap(),
    );
    assert!(a > 0.0 && a < 1.0 && b > 0.0 && b < 1.0, "{a} {b}");
    f.settle();
    assert_eq!(f.h.app.opacity_of(one), Some(0.0));
    assert_eq!(f.h.app.opacity_of(two), Some(1.0));

    // A window sent away fades where it is.
    f.key("1");
    let at = f.rect("Window 1");
    f.h.key(&format!("{MOD}-shift-2"));
    f.h.step();
    assert_eq!(f.seen(f.el("leaving:Window 1")), as_view(at), "no slide");
    f.settle();
    assert!(f.h.app.find("leaving:Window 1").is_none());

    // With motion off nothing fades either.
    f.h.app.set_motion(MotionConfig {
        speed: 0.0,
        ..MotionConfig::default()
    });
    f.key("2");
    f.h.key(&format!("{MOD}-q"));
    f.h.step();
    assert!(f.h.app.find("leaving:Window 1").is_none(), "no copy");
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

#[test]
fn j23_a_change_draws_only_the_windows_it_changes() {
    // The same changes draw the same views with 3 windows and with 12:
    // the desktop, and only the windows whose look changed.
    let counts = |n: usize| {
        let mut f = Fx::with_windows(n);
        let fill = f.renders("f");
        let focus = f.renders("tab");
        let open = f.renders("enter");
        let close = f.renders("q");
        (fill, focus, open, close)
    };
    let few = counts(3);
    assert_eq!(few, counts(12));
    // Fill: the desktop and the window. Focus: the desktop and the two
    // windows. Open: the desktop, the new window and the one that lost
    // the focus. Close: the desktop, the copy, the window that takes the
    // focus, and the desktop once more when the copy is gone.
    assert_eq!(few, (2, 3, 3, 4));
}

#[test]
fn j24_workspaces_stay_mounted_and_a_switch_only_moves_them() {
    let mut f = Fx::with_windows(4);
    let window = f.el("window:Window 2");
    let r = f.rect("Window 2");
    // Away: the windows stay, hidden, without pointer or semantics. Only
    // the desktop and the window losing the focus are drawn.
    assert_eq!(f.renders("n"), 2);
    let group = f.el("workspace:1");
    assert_eq!(f.el("window:Window 2"), window, "still mounted");
    assert_eq!(f.h.app.opacity_of(group), Some(0.0));
    assert!(f.h.app.semantic_node(group).unwrap().is_hidden());
    let hit = f.h.app.hit_test(Point::new(r.x + 40.0, r.y + 100.0));
    assert!(
        hit.is_none_or(|h| f.h.app.bounds_within(h, window).is_none()),
        "a hidden window takes no pointer"
    );
    // Back: the same, and nothing else is drawn while it slides.
    assert_eq!(f.renders("1"), 2);
    assert_eq!(f.h.app.opacity_of(group), Some(1.0));
    assert!(!f.h.app.semantic_node(group).unwrap().is_hidden());
    assert_eq!(f.seen(window), as_view(r));
}

#[test]
fn j25_an_edge_resize_draws_nothing_until_it_ends() {
    let mut f = fx();
    f.key("enter");
    f.key("l");
    let edge = f.part("Window 1", &["right"]);
    let c = f.seen(edge).center();
    f.h.pointer_down(c.x, c.y);
    f.settle();
    for i in 1..=8 {
        f.h.pointer_move(c.x + 20.0 * i as f32, c.y);
        let drawn = f.h.step().map_or(0, |fr| fr.stats.views_rendered);
        assert_eq!(drawn, 0, "move {i} drew a view");
    }
    // The window and its neighbour moved, and the handles followed.
    let one = f.seen(f.el("window:Window 1"));
    let two = f.seen(f.el("window:Window 2"));
    assert!((one.width - (588.0 + 160.0)).abs() < 1.0, "{one:?}");
    assert!((two.x - (604.0 + 160.0)).abs() < 1.0, "{two:?}");
    let right = f.seen(f.part("Window 1", &["right"]));
    assert!(
        (right.x + right.width - (one.x + one.width)).abs() < 1.0,
        "{right:?}"
    );
    let corner = f.seen(f.part("Window 1", &["bottom-right"]));
    assert!((corner.y + corner.height - (one.y + one.height)).abs() < 1.0);
    assert_eq!(f.rect("Window 1").width, 588.0, "no command yet");
    // One command at the end; the windows draw their new place once.
    f.h.pointer_up(c.x + 160.0, c.y);
    assert_eq!(f.renders_until_idle(), 3);
    assert_eq!(f.rect("Window 1").width, 748.0);
    assert_eq!(f.seen(f.el("window:Window 1")), as_view(f.rect("Window 1")));
}

#[test]
fn j26_a_cancelled_resize_springs_back() {
    let mut f = fx();
    f.key("enter");
    f.key("l");
    let (one, two) = (f.rect("Window 1"), f.rect("Window 2"));
    let edge = f.part("Window 1", &["right"]);
    let c = f.seen(edge).center();
    f.h.pointer_down(c.x, c.y);
    for i in 1..=6 {
        f.h.step();
        f.h.pointer_move(c.x - 20.0 * i as f32, c.y);
    }
    f.h.step();
    f.h.key("escape");
    f.h.step();
    let back = f.seen(f.el("window:Window 1"));
    assert!(
        back.width < one.width - 1.0,
        "it springs, it does not jump: {back:?}"
    );
    f.settle();
    f.h.pointer_up(c.x - 120.0, c.y);
    f.settle();
    assert_eq!((f.rect("Window 1"), f.rect("Window 2")), (one, two));
    assert_eq!(f.seen(f.el("window:Window 1")), as_view(one));
    assert_eq!(f.seen(f.el("window:Window 2")), as_view(two));
}

#[test]
fn j27_a_window_caught_mid_motion_does_not_jump() {
    // By its title bar (a filled window does not move; a half does).
    let mut f = fx();
    f.key("enter");
    f.h.key(&format!("{MOD}-ctrl-right"));
    f.h.step();
    f.h.step();
    let seen = f.seen(f.el("window:Window 2"));
    assert!(
        (seen.x - f.rect("Window 2").x).abs() > 5.0,
        "still moving: {seen:?}"
    );
    let p = Point::new(seen.x + 60.0, seen.y + 18.0);
    f.h.pointer_move(p.x, p.y);
    f.h.pointer_down(p.x, p.y);
    f.h.pointer_move(p.x + 10.0, p.y + 5.0);
    f.h.step();
    let now = f.seen(f.el("window:Window 2"));
    assert!(
        (now.x - (seen.x + 10.0)).abs() < 1.0 && (now.y - (seen.y + 5.0)).abs() < 1.0,
        "{now:?} from {seen:?}"
    );
    assert!((now.width - seen.width).abs() < 1.0, "{now:?}");
    f.h.pointer_up(p.x + 10.0, p.y + 5.0);
    f.settle();

    // By an edge.
    let mut f = fx();
    f.key("enter");
    f.h.key(&format!("{MOD}-ctrl-left"));
    f.h.step();
    f.h.step();
    let seen = f.seen(f.el("window:Window 2"));
    let laid = f.rect("Window 2");
    assert!((seen.x - laid.x).abs() > 5.0, "still moving: {seen:?}");
    let edge = f.seen(f.part("Window 2", &["right"])).center();
    f.h.pointer_move(edge.x, edge.y);
    f.h.pointer_down(edge.x, edge.y);
    f.h.pointer_move(edge.x + 10.0, edge.y);
    f.h.step();
    let now = f.seen(f.el("window:Window 2"));
    assert!((now.x - seen.x).abs() < 1.0, "{now:?} from {seen:?}");
    assert!((now.width - (seen.width + 10.0)).abs() < 1.0, "{now:?}");
    f.h.pointer_up(edge.x + 10.0, edge.y);
    f.settle();
    // Let go, it rests where the resize put it, whole.
    let r = f.rect("Window 2");
    assert!((r.x - seen.x).abs() < 1.0 && (r.width - (seen.width + 10.0)).abs() < 1.0);
    // Drawn where it is laid out, to the device pixel.
    let shown = f.seen(f.el("window:Window 2"));
    let d = |a: f32, b: f32| (a - b).abs() < 1.0;
    assert!(
        d(shown.x, r.x) && d(shown.y, r.y) && d(shown.width, r.width) && d(shown.height, r.height),
        "{shown:?} laid {r:?}"
    );
    assert_eq!(f.opacity("window:Window 2"), 1.0);
}

#[test]
fn j28_a_change_mid_motion_carries_opacity_and_a_window_leaves_from_where_it_is_seen() {
    // Still fading in, it moves without snapping to full opacity.
    let mut f = fx();
    f.h.key(&format!("{MOD}-enter"));
    f.h.step();
    let before = f.opacity("window:Window 2");
    assert!(before < 0.9, "{before}");
    f.h.key(&format!("{MOD}-ctrl-left"));
    f.h.step();
    let after = f.opacity("window:Window 2");
    assert!(after < 1.0 && after >= before, "{before} then {after}");
    f.settle();
    assert_eq!(f.opacity("window:Window 2"), 1.0);

    // Closed while opening, it leaves from its size and opacity.
    let mut f = fx();
    f.h.key(&format!("{MOD}-enter"));
    f.h.step();
    let laid = f.rect("Window 2");
    let seen = f.seen(f.el("window:Window 2"));
    let opacity = f.opacity("window:Window 2");
    assert!(seen.width < laid.width - 5.0, "{seen:?}");
    f.h.key(&format!("{MOD}-q"));
    f.h.step();
    let copy = f.seen(f.el("leaving:Window 2"));
    // It goes on growing a moment with the speed it had, then shrinks.
    assert!(copy.width < laid.width - 20.0, "{copy:?} from {seen:?}");
    let left = f.opacity("leaving:Window 2");
    assert!(left < 0.9, "from {opacity}, not from 1: {left}");

    // Closed while moving, it leaves from where it is seen.
    let mut f = fx();
    f.key("enter");
    f.h.key(&format!("{MOD}-ctrl-left"));
    f.h.step();
    f.h.step();
    let seen = f.seen(f.el("window:Window 2"));
    let laid = as_view(f.rect("Window 2"));
    f.h.key(&format!("{MOD}-q"));
    f.h.step();
    let copy = f.seen(f.el("leaving:Window 2"));
    let from_seen = (copy.center().x - seen.center().x).abs();
    let from_laid = (copy.center().x - laid.center().x).abs();
    assert!(
        from_seen < from_laid,
        "{copy:?} from {seen:?}, laid {laid:?}"
    );
}

/// Where `Window 1` is seen just after a tile drag onto `Window 2`, dropped
/// at once or after resting `pause`.
fn thrown(pause: Option<Duration>) -> (f32, Vec<f32>) {
    let mut f = fx();
    f.key("enter");
    f.key("l");
    let from = f.title_bar("Window 1");
    let two = f.rect("Window 2");
    let to = Point::new(two.x + two.width / 2.0, two.y + two.height / 2.0);
    f.h.pointer_move(from.x, from.y);
    f.h.pointer_down(from.x, from.y);
    for i in 1..=8 {
        let t = i as f32 / 8.0;
        f.h.step();
        f.h.pointer_move(from.x + (to.x - from.x) * t, from.y + (to.y - from.y) * t);
    }
    if let Some(p) = pause {
        f.h.advance(p);
    }
    f.h.pointer_up(to.x, to.y);
    f.h.step();
    let first = f.seen(f.el("window:Window 1")).x;
    let mut xs = vec![first];
    while f.h.app.needs_frame() {
        f.h.step();
        xs.push(f.seen(f.el("window:Window 1")).x);
    }
    assert_eq!(f.rect("Window 1"), two, "swapped");
    (first, xs)
}

#[test]
fn j29_a_tile_let_go_carries_the_pointer_speed() {
    let (fast, _) = thrown(None);
    let (rested, _) = thrown(Some(Duration::from_millis(300)));
    // Thrown to the right, it goes on that way a little before it turns.
    assert!(fast > rested + 1.0, "thrown {fast}, rested {rested}");
}

#[test]
fn j30_only_a_window_let_go_by_the_pointer_overshoots() {
    // Keys: fill and restore stay within their target.
    let mut f = fx();
    f.key("enter");
    f.h.key(&format!("{MOD}-f"));
    let mut widest: f32 = 0.0;
    while f.h.app.needs_frame() {
        f.h.step();
        let s = f.seen(f.el("window:Window 2"));
        widest = widest.max(s.width);
        assert!(s.x > -0.5, "{s:?}");
    }
    assert!(widest <= W + 0.5, "{widest}");
    // A tile to a neighbour's place: it never passes it.
    f.key("f");
    f.key("l");
    f.h.key(&format!("{MOD}-shift-left"));
    let target = f.rect("Window 2").x;
    while f.h.app.needs_frame() {
        f.h.step();
        let x = f.seen(f.el("window:Window 2")).x;
        assert!(x >= target - 0.5, "{x} past {target}");
    }
    // The workspace slide does not pass its place either.
    f.key("n");
    f.h.key(&format!("{MOD}-["));
    while f.h.app.needs_frame() {
        f.h.step();
        let x = f.seen(f.el("workspace:1")).x;
        assert!(x <= 0.5, "{x}");
    }
    // A tile let go after a drag keeps the profile's bounce.
    let (_, xs) = thrown(Some(Duration::from_millis(300)));
    let target = 604.0;
    assert!(
        xs.iter().any(|&x| x < target - 0.5),
        "it passes its place: {xs:?}"
    );
}

#[test]
fn j31_a_resize_begun_while_a_window_opens_leaves_it_whole() {
    let mut f = fx();
    f.h.key(&format!("{MOD}-enter"));
    f.h.step();
    let edge = f.seen(f.part("Window 2", &["right"])).center();
    f.h.pointer_move(edge.x, edge.y);
    f.h.pointer_down(edge.x, edge.y);
    f.h.pointer_move(edge.x + 30.0, edge.y);
    f.h.step();
    f.h.pointer_up(edge.x + 30.0, edge.y);
    f.settle();
    let r = f.rect("Window 2");
    assert_eq!(f.seen(f.el("window:Window 2")), as_view(r));
    assert_eq!(f.opacity("window:Window 2"), 1.0);
}

#[test]
fn j32_windows_of_a_workspace_that_retiled_while_hidden_arrive_in_place() {
    let mut f = fx();
    f.key("l");
    f.key("n");
    f.key("enter");
    // Sending Window 2 retiles workspace 1 while it is hidden.
    f.key("shift-1");
    let group = f.el("workspace:1");
    let laid = f.desktop().stack_on(0).find(|s| s.title() == "Window 1");
    let laid = as_view(laid.unwrap().rect());
    assert_eq!(laid.width, 588.0);
    f.h.key(&format!("{MOD}-1"));
    let mut frames = 0;
    while f.h.app.needs_frame() {
        f.h.step();
        frames += 1;
        let one = f.el("window:Window 1");
        let within = f.h.app.bounds_within(one, group).unwrap();
        let near = (within.x - laid.x).abs() < 0.5 && (within.width - laid.width).abs() < 0.5;
        assert!(near, "frame {frames}: {within:?}, laid {laid:?}");
    }
    assert!(frames > 2, "it slid");
}

#[test]
fn j33_a_window_closes_faster_than_it_opens() {
    let mut f = fx();
    f.h.key(&format!("{MOD}-enter"));
    let mut open = 0;
    while f.h.app.needs_frame() {
        f.h.step();
        open += 1;
    }
    f.h.key(&format!("{MOD}-q"));
    let mut close = 0;
    while f.h.app.needs_frame() {
        f.h.step();
        close += 1;
    }
    assert!(close < open, "close {close} frames, open {open}");
}

#[test]
fn j34_a_window_sent_away_slides_toward_its_workspace_and_fades() {
    let mut f = fx();
    f.key("n");
    f.key("1");
    let r = f.rect("Window 1");
    f.h.key(&format!("{MOD}-shift-2"));
    f.h.step();
    f.h.step();
    let copy = f.seen(f.el("leaving:Window 1"));
    assert!(copy.x > r.x + 1.0, "toward workspace 2: {copy:?}");
    assert!(copy.x < r.x + 48.5, "{copy:?}");
    assert!((copy.width - r.width).abs() < 0.5, "no scale: {copy:?}");
    assert!((copy.y - r.y).abs() < 0.5, "{copy:?}");
    assert!(f.opacity("leaving:Window 1") < 1.0);
    f.settle();
    assert!(f.h.app.find("leaving:Window 1").is_none());
    // Back to workspace 1, from 2: it goes left.
    f.key("2");
    let r = f.rect("Window 1");
    f.h.key(&format!("{MOD}-shift-1"));
    f.h.step();
    f.h.step();
    let copy = f.seen(f.el("leaving:Window 1"));
    assert!(copy.x < r.x - 1.0, "toward workspace 1: {copy:?}");
}

#[test]
fn j35_the_workspace_slide_has_its_own_motion_scope() {
    let mut f = fx();
    let config = MotionConfig::parse("[overrides.workspaces]\nspeed = 0\n").unwrap();
    f.h.app.set_motion(config);
    f.key("n");
    f.h.key(&format!("{MOD}-["));
    f.h.step();
    assert_eq!(f.seen(f.el("workspace:1")).x, 0.0, "the slide is off");
    f.settle();
    f.h.key(&format!("{MOD}-f"));
    f.h.step();
    assert!(
        f.seen(f.el("window:Window 1")).width < W - 1.0,
        "windows still move"
    );
    f.settle();

    let config = MotionConfig::parse("[overrides.windows]\nspeed = 0\n").unwrap();
    f.h.app.set_motion(config);
    f.key("f");
    f.h.key(&format!("{MOD}-]"));
    f.h.step();
    assert!(f.seen(f.el("workspace:2")).x > 1.0, "it slides");
}

#[test]
fn j36_a_second_switch_during_a_slide_starts_again_from_the_start() {
    let mut f = fx();
    f.key("n");
    f.key("n");
    f.key("1");
    f.h.key(&format!("{MOD}-]"));
    f.h.step();
    f.h.step();
    let two = f.seen(f.el("workspace:2")).x;
    assert!(two > 1.0 && two < W - 1.0, "mid-slide: {two}");
    f.h.key(&format!("{MOD}-]"));
    f.h.step();
    assert_eq!(f.h.app.opacity_of(f.el("workspace:1")), Some(0.0));
    let three = f.seen(f.el("workspace:3")).x;
    assert!(
        three > two,
        "workspace 3 starts from the right edge: {three}"
    );
    f.settle();
    assert_eq!(f.seen(f.el("workspace:3")).x, 0.0);
    assert_eq!(f.h.app.opacity_of(f.el("workspace:2")), Some(0.0));
}
