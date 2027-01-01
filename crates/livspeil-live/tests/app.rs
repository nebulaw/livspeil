// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Live Mode driven through its window, headless: pointer, keys, menus,
//! motion and clients that fail (plan section J). Case ids are those of
//! `docs/test-plan.md`.

use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use livspeil_desk::{
    Command, Desktop, Launch, Layout, Rect, Request, Size, SurfaceId, WindowState,
};
use livspeil_live::{
    Blank, Client, ClientEvent, Live, MOD, Mounted, Outbox, RULES_TAG, mount, rules_changed,
};
use livspeil_shell::Clock;
use livspeil_ui_core::{App, Element, ElementId, InputEvent, KeyEvent, Keystroke, TestHost, div};
use livspeil_ui_core::{PointerGrab, WindowRequest};
use livspeil_ui_layout::{Point, Size as ViewSize, Vec2};
use livspeil_ui_paint::{FontSystem as PaintFonts, PaintBridge};
use livspeil_ui_text::FontSystem;
use livspeil_ui_theme::{ConfigEvent, MotionConfig, Theme};
use livspeil_ui_widgets::Env;

const W: f32 = 1200.0;
const H: f32 = 800.0;
/// Windows start below the menubar at the top (no host inset in tests).
const TOP: f32 = 28.0;

/// The dock's room.
const BOTTOM: f32 = 64.0;

/// The whole desktop area: what a filled window covers.
fn full() -> Rect {
    Rect::new(0.0, TOP, W, H - TOP - BOTTOM)
}

/// The left of two tiles in a `w` by `h` window.
fn left_tile(w: f32, h: f32) -> Rect {
    Rect::new(8.0, TOP + 8.0, w / 2.0 - 12.0, h - TOP - BOTTOM - 16.0)
}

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
    fx_in(W, H, 0.0, "Window 1", setup)
}

/// The desktop in a window of `w` by `h` keeping `inset` free at the top,
/// with one blank window titled `title`, after `setup` had its say.
fn fx_in(w: f32, h: f32, inset: f32, title: &str, setup: impl FnOnce(&mut Live)) -> Fx {
    let bridge = PaintBridge::new(PaintFonts::test());
    let mut app = App::new();
    app.set_text_measurer(bridge.text.measurer());
    let env = Env::new(&mut app, FontSystem::test());
    let mut live = Live::new(Rect::new(0.0, inset, w, h - inset));
    setup(&mut live);
    live.launch(Launch::User, Box::new(Blank::new(title)))
        .unwrap();
    let m = mount(&mut app, &env, live, inset);
    let mut h = TestHost::new(app, ViewSize::new(w, h));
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

    /// The desktop modifier with `keys`, sent as a held key's repeat.
    fn repeat(&mut self, keys: &str) {
        let k = Keystroke::parse(&format!("{MOD}-{keys}")).unwrap();
        self.h.app.dispatch(InputEvent::Key(KeyEvent {
            key: k.key,
            modifiers: k.modifiers,
            pressed: true,
            repeat: true,
            scancode: None,
        }));
        self.settle();
    }

    /// A few frames, less than a notice stays.
    fn frames(&mut self, n: usize) {
        for _ in 0..n {
            self.h.step();
        }
    }

    /// Run `f` on the desktop, as the person.
    fn command(&mut self, command: Command) {
        let live = self.m.live;
        live.update(&mut self.h.app, |l, cx| {
            cx.notify();
            l.command(command).unwrap();
        });
        self.settle();
    }

    /// How many times `words` are written in the window.
    fn count(&self, words: &str) -> usize {
        self.text().matches(words).count()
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
    let arrange = f.part("Window 1", &["buttons", "Arrange"]);
    f.press(arrange);
    assert_eq!(f.rect("Window 1"), full());
    let arrange = f.part("Window 1", &["buttons", "Arrange"]);
    f.press(arrange);
    assert_eq!(f.rect("Window 1"), before);
}

#[test]
fn j05_close_asks_the_client_and_the_window_goes() {
    let mut f = fx();
    let closer = f.part("Window 1", &["buttons", "Close"]);
    f.press(closer);
    assert!(f.windows().is_empty());
    assert!(
        f.h.app.find("leaving:Window 1").is_none(),
        "its copy faded and went"
    );
}

#[test]
fn j06_resting_on_arrange_opens_its_menu_after_the_delay() {
    assert_eq!(
        livspeil_desk::Rules::default().arrange_menu_delay,
        Duration::from_millis(700)
    );
    let mut f = fx();
    let arrange = f.part("Window 1", &["buttons", "Arrange"]);
    let c = f.seen(arrange).center();
    f.h.pointer_move(c.x, c.y);
    f.h.advance(Duration::from_millis(600));
    assert!(
        f.h.app.find("menuitem:Left half").is_none(),
        "not before 0.7 s"
    );
    // A drift of a pixel or two is still resting.
    f.h.pointer_move(c.x + 1.0, c.y + 1.0);
    f.h.advance(Duration::from_millis(150));
    assert!(f.h.app.find("menuitem:Left half").is_some(), "{}", f.text());
    assert!(f.text().contains("Right half"));
    // It opens under the button, trailing edges aligned.
    let menu = f.seen(f.el("menu-level-0"));
    let button = f.seen(arrange);
    assert!(
        menu.y >= button.y + button.height - 0.5,
        "{menu:?} {button:?}"
    );
    assert!(
        (menu.x + menu.width - (button.x + button.width)).abs() < 1.0,
        "{menu:?} {button:?}"
    );
}

/// Rest on the arrange button of `title` long enough for its menu.
fn open_arrange_menu(f: &mut Fx, title: &str) {
    let arrange = f.part(title, &["buttons", "Arrange"]);
    let c = f.seen(arrange).center();
    f.h.pointer_move(c.x, c.y);
    f.h.advance(Duration::from_millis(800));
}

#[test]
fn j07_choosing_from_the_arrange_menu_arranges() {
    let mut f = fx();
    open_arrange_menu(&mut f, "Window 1");
    let item = f.el("menuitem:Left half");
    f.press(item);
    assert_eq!(f.rect("Window 1"), left_tile(W, H));
}

#[test]
fn j08_the_menu_offers_tiling_and_other_workspaces_when_they_apply() {
    let mut f = fx();
    f.key("l");
    f.key("n");
    f.key("1");
    open_arrange_menu(&mut f, "Window 1");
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
    assert_eq!(f.rect("Window 1"), left_tile(W, H));
    f.key("f");
    assert_eq!(f.rect("Window 1"), full());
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
    assert_eq!(f.rect("Window 1"), left_tile(W, H));
    f.key("shift-left");
    assert_eq!(f.rect("Window 2"), left_tile(W, H));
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
    assert!(b > 0.0 && b < 1.0, "it fades in: {b}");
    assert!(a > 0.0, "over the one it replaces: {a}");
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
            style: livspeil_desk::WindowStyle::Framed,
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
    let closer = f.part("Broken", &["buttons", "Close"]);
    f.press(closer);
    assert_eq!(f.windows(), ["Window 1"]);

    let mut f = fx_with(|live| {
        live.launch(Launch::User, Box::new(Broken { in_content: false }))
            .unwrap();
    });
    f.key("tab");
    let closer = f.part("Broken", &["buttons", "Close"]);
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
    assert_eq!(f.rect("Window 2"), full());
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
    assert_eq!(f.rect("Window 1"), left_tile(W, H));
    f.h.app.set_viewport(ViewSize::new(800.0, 600.0));
    f.settle();
    assert_eq!(
        f.desktop().area(),
        Rect::new(0.0, TOP, 800.0, 600.0 - TOP - BOTTOM)
    );
    let left = f.rect("Window 1");
    assert_eq!(left, left_tile(800.0, 600.0));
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
    // the focus. Close: the desktop, the window that leaves, the one that
    // takes the focus, and the desktop once more when it is gone. The dock
    // is drawn when its app has another number of windows, and not when
    // another window of the same app has the focus.
    assert_eq!(few, (2, 3, 4, 5));
}

#[test]
fn j24_workspaces_stay_mounted_and_a_switch_only_moves_them() {
    let mut f = Fx::with_windows(4);
    let window = f.el("window:Window 2");
    let r = f.rect("Window 2");
    // Away: the windows stay, hidden, without pointer or semantics. Only
    // the desktop, the window losing the focus, the menubar with its menus
    // and the dock, whose app is not in use there, are drawn.
    assert_eq!(f.renders("n"), 5);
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
    assert_eq!(f.renders("1"), 5);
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
fn thrown(motion: &str, pause: Option<Duration>) -> (f32, Vec<f32>) {
    let mut f = fx();
    f.h.app.set_motion(MotionConfig::parse(motion).unwrap());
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
    let (fast, _) = thrown("", None);
    let (rested, _) = thrown("", Some(Duration::from_millis(300)));
    // Thrown to the right, it goes on that way a little before it turns.
    assert!(fast > rested + 1.0, "thrown {fast}, rested {rested}");
}

#[test]
fn j30_nothing_overshoots_but_a_persons_spring_let_go_by_the_pointer() {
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
    // Nor does a tile let go after a drag, as Livspeil comes (A58, the owner).
    let pause = Some(Duration::from_millis(300));
    let target = 604.0;
    let (_, xs) = thrown("", pause);
    assert!(xs.iter().all(|&x| x >= target - 0.5), "{xs:?}");
    // A spring of the person's own bounces there.
    let spring = "{ response = 0.3, damping = 0.5 }";
    let springy = format!(
        "profile = \"springy\"\n[profiles.springy]\n\
         micro = {spring}\nstandard = {spring}\nlarge = {spring}\n"
    );
    let (_, xs) = thrown(&springy, pause);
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
    // Slowly, so that the frames tell them apart.
    let mut f = fx();
    f.h.app
        .set_motion(MotionConfig::parse("speed = 0.1").unwrap());
    let mut frames = |key: &str| {
        f.h.key(&format!("{MOD}-{key}"));
        (0..1000)
            .take_while(|_| {
                f.h.step();
                f.h.app.needs_frame()
            })
            .count()
    };
    let (open, close) = (frames("enter"), frames("q"));
    #[allow(clippy::cast_precision_loss)]
    let ratio = close as f32 / open as f32;
    assert!((ratio - 0.85).abs() < 0.05, "close {close}, open {open}");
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
fn j101_a_minimized_window_is_gone_until_it_is_wanted_again() {
    let mut f = fx();
    f.key("enter");
    let two = f.desktop().focus().expect("the new window");
    let is_drawn = |f: &Fx| f.h.app.find("window:Window 2").is_some();
    let r = f.rect("Window 2");
    f.h.key(&format!("{MOD}-m"));
    f.h.step();
    f.h.step();
    let seen = f.seen(f.el("leaving:Window 2"));
    assert!(seen.y > r.y + 0.5 && seen.y < r.y + 48.5, "down: {seen:?}");
    assert!(f.opacity("leaving:Window 2") < 1.0);
    f.settle();
    assert!(!is_drawn(&f) && f.h.app.find("leaving:Window 2").is_none());
    assert_eq!(f.windows(), ["Window 1"], "it has the keyboard now");
    let live = f.m.live;
    live.update(&mut f.h.app, |l, cx| {
        l.command(livspeil_desk::Command::Focus(two)).unwrap();
        cx.notify();
    });
    f.h.step();
    assert!(is_drawn(&f));
    f.settle();
    assert_eq!(f.desktop().focus(), Some(two));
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

/// A long title, close to the 256 bytes a title may have.
fn long_title() -> String {
    "A window whose title goes on and on ".repeat(7)
}

fn inside(inner: livspeil_ui_layout::Rect, outer: livspeil_ui_layout::Rect) -> bool {
    inner.x >= outer.x - 0.5
        && inner.y >= outer.y - 0.5
        && inner.x + inner.width <= outer.x + outer.width + 0.5
        && inner.y + inner.height <= outer.y + outer.height + 0.5
}

#[test]
fn j37_a_long_title_is_cut_and_the_buttons_stay_inside() {
    let title = long_title().trim_end().to_owned();
    assert!(title.len() > 240 && title.len() <= 256);
    let mut f = fx_in(W, H, 0.0, &title, |_| {});
    let window = f.seen(f.el(&format!("window:{title}")));
    let bar = f.seen(f.part(&title, &["title-bar"]));
    let shown_title = f.seen(f.part(&title, &["title-bar", "title"]));
    for name in ["Arrange", "Close"] {
        let b = f.seen(f.part(&title, &["buttons", name]));
        assert!(inside(b, window), "{name} {b:?} outside {window:?}");
        assert!((b.width - 24.0).abs() < 0.5 && (b.height - 24.0).abs() < 0.5);
        assert!(
            shown_title.x + shown_title.width <= b.x,
            "the title runs under {name}"
        );
    }
    assert!(inside(shown_title, bar), "{shown_title:?} in {bar:?}");
    // Hovering the cut title shows all of it.
    let c = shown_title.center();
    f.h.pointer_move(c.x, c.y);
    f.h.advance(Duration::from_millis(700));
    let tip = f.el("tooltip");
    assert_eq!(
        f.h.app.semantic_node(tip).unwrap().label(),
        Some(title.as_str())
    );
    // A title that fits has none.
    let mut f = fx();
    let c = f.seen(f.part("Window 1", &["title-bar", "title"])).center();
    f.h.pointer_move(c.x, c.y);
    f.h.advance(Duration::from_millis(700));
    assert!(f.h.app.find("tooltip").is_none());
    // At the smallest window, both buttons are still inside.
    let mut f = fx_in(W, H, 0.0, &title, |_| {});
    let id = f.id(&title);
    f.command(Command::Place {
        surface: id,
        rect: Rect::new(100.0, 100.0, 200.0, 120.0),
    });
    let window = f.seen(f.el(&format!("window:{title}")));
    assert_eq!(window.width, 200.0);
    for name in ["Arrange", "Close"] {
        let b = f.seen(f.part(&title, &["buttons", name]));
        assert!(inside(b, window), "{name} {b:?} outside {window:?}");
    }
}

#[test]
fn j38_an_untitled_window_is_named_by_its_app() {
    let f = fx_in(W, H, 0.0, "", |_| {});
    let window = f.el("window:");
    let node = f.h.app.semantic_node(window).unwrap();
    assert_eq!(node.label(), Some("livspeil.blank"));
}

#[test]
fn j39_the_buttons_take_the_pointer_where_resize_handles_meet_them() {
    let check = |f: &Fx, title: &str| {
        let app = &f.h.app;
        for name in ["Arrange", "Close"] {
            let id = f.part(title, &["buttons", name]);
            let b = f.seen(id);
            let (l, r) = (b.x + 0.5, b.x + b.width - 0.5);
            let (t, btm) = (b.y + 0.5, b.y + b.height - 0.5);
            for (x, y) in [
                (l, t),
                (r, t),
                (l, btm),
                (r, btm),
                (b.center().x, b.center().y),
            ] {
                assert_eq!(
                    app.hit_test(Point::new(x, y)),
                    Some(id),
                    "{name} at {x},{y} of {b:?}"
                );
            }
        }
        // Every handle still has its own place at the window's edge.
        let w = f.seen(f.el(&format!("window:{title}")));
        let (l, r) = (w.x + 1.0, w.x + w.width - 1.0);
        let (t, b) = (w.y + 1.0, w.y + w.height - 1.0);
        let (cx, cy) = (w.center().x, w.center().y);
        for (key, x, y) in [
            ("top-left", l, t),
            ("top-right", r, t),
            ("bottom-left", l, b),
            ("bottom-right", r, b),
            ("left", l, cy),
            ("right", r, cy + 20.0),
            ("top", cx - 40.0, t),
            ("bottom", cx, b),
        ] {
            let id = f.part(title, &[key]);
            assert_eq!(app.hit_test(Point::new(x, y)), Some(id), "{key} at {x},{y}");
        }
    };
    let mut f = fx();
    check(&f, "Window 1");
    let id = f.id("Window 1");
    f.command(Command::Place {
        surface: id,
        rect: Rect::new(300.0, 300.0, 200.0, 120.0),
    });
    check(&f, "Window 1");
    // A press at Close's top right corner closes, it does not resize.
    let b = f.seen(f.part("Window 1", &["buttons", "Close"]));
    f.h.click(b.x + b.width - 1.0, b.y + 1.0);
    f.settle();
    assert!(f.windows().is_empty());
}

#[test]
fn j40_the_arrange_menu_waits_for_the_pointer_to_rest() {
    // Passing over the button never opens it.
    let mut f = fx();
    let arrange = f.part("Window 1", &["buttons", "Arrange"]);
    let b = f.seen(arrange);
    for i in 0..10 {
        let x = b.x + 2.0 + (i % 5) as f32 * 5.0;
        f.h.pointer_move(x, b.center().y);
        f.h.advance(Duration::from_millis(150));
    }
    assert!(f.h.app.find("menu-popup").is_none(), "1.5 s of moving");
    // A press holds it off until the pointer leaves.
    let c = b.center();
    f.h.pointer_move(c.x, c.y);
    f.h.pointer_down(c.x, c.y);
    f.h.advance(Duration::from_millis(1000));
    assert!(f.h.app.find("menu-popup").is_none(), "pressed");
    f.h.pointer_move(c.x, c.y + 80.0);
    f.h.pointer_up(c.x, c.y + 80.0);
    f.settle();
    let r = f.rect("Window 1");
    assert_ne!(r, full(), "no click");
    f.h.pointer_move(c.x, c.y);
    f.h.advance(Duration::from_millis(800));
    assert!(f.h.app.find("menu-popup").is_some(), "back and resting");
    // Its keys are written the platform's way.
    let labels = f.h.app.key_labels();
    let fill = livspeil_ui_widgets::shortcut_for_as(f.h.app.keymap(), "desk.fill", labels);
    assert!(f.text().contains(&fill.unwrap()));
    // The delay comes from the rules.
    let mut f = fx();
    let live = f.m.live;
    rules_changed(
        &mut f.h.app,
        live,
        &ConfigEvent::Raw {
            tag: RULES_TAG,
            contents: Some("arrange_menu_delay = 0.2\n".into()),
        },
    );
    f.settle();
    let c = f.seen(f.part("Window 1", &["buttons", "Arrange"])).center();
    f.h.pointer_move(c.x, c.y);
    f.h.advance(Duration::from_millis(300));
    assert!(f.h.app.find("menu-popup").is_some());
}

#[test]
fn j41_held_keys_repeat_only_moves_and_steps() {
    let mut f = Fx::with_windows(3);
    f.key("f");
    f.repeat("f");
    f.repeat("f");
    let focused = f.desktop().focus().unwrap();
    assert!(
        f.desktop().surface(focused).unwrap().is_filled(),
        "filled once"
    );
    f.key("f");
    f.key("q");
    f.repeat("q");
    f.repeat("q");
    assert_eq!(f.windows().len(), 2, "one window closed");
    f.key("v");
    f.repeat("v");
    f.key("enter");
    f.repeat("enter");
    assert_eq!(f.windows().len(), 3, "one window opened");
    // Moves, focus moves, resizes and workspace steps repeat.
    let before = f.rect("Window 4");
    f.key("shift-right");
    f.repeat("shift-right");
    assert_eq!(f.rect("Window 4").x, before.x + 128.0);
    f.key("ctrl-shift-down");
    f.repeat("ctrl-shift-down");
    assert_eq!(f.rect("Window 4").height, before.height + 128.0);
    f.key("n");
    f.key("n");
    f.key("1");
    f.key("]");
    f.repeat("]");
    assert_eq!(f.desktop().shown_workspace(), 2);
}

#[test]
fn j42_a_full_tiling_workspace_says_so_once() {
    let words = "Maximum number of windows in tiling mode reached";
    let mut f = fx_in(640.0, 420.0, 0.0, "Window 1", |_| {});
    f.key("l");
    let mut opened = 1;
    while f.count(words) == 0 {
        f.h.key(&format!("{MOD}-enter"));
        f.frames(3);
        opened += 1;
        assert!(opened < 40, "never full");
    }
    let tiles = f.windows().len();
    assert!(f.h.app.find("toast").is_some());
    let once = f.count(words);
    // The last window opened settles; the notice is still there.
    f.frames(90);
    assert_eq!(f.count(words), once);
    // Again and again: still one notice, and nothing bumps.
    let focused = f.desktop().focus().unwrap();
    let at = f.desktop().surface(focused).unwrap().rect();
    for _ in 0..3 {
        f.h.key(&format!("{MOD}-enter"));
        f.frames(3);
    }
    assert_eq!(f.count(words), once);
    assert_eq!(f.windows().len(), tiles);
    let title = f.desktop().surface(focused).unwrap().title().to_owned();
    assert_eq!(f.seen(f.el(&format!("window:{title}"))), as_view(at));
    // It goes by itself.
    f.settle();
    assert_eq!(f.count(words), 0);

    // A program asking for a window there is told the same.
    struct Many;
    impl Client for Many {
        fn start(&mut self, out: &mut Outbox) {
            for _ in 0..3 {
                out.send(Request::OpenWindow {
                    title: "Many".into(),
                    app_id: "test.many".into(),
                    size: Size::new(300.0, 200.0),
                    style: livspeil_desk::WindowStyle::Framed,
                });
            }
        }
        fn event(&mut self, _: ClientEvent, _: &mut Outbox) {}
        fn content(&mut self, _: SurfaceId, _: &Theme) -> Element {
            div()
        }
    }
    let live = f.m.live;
    live.update(&mut f.h.app, |l, cx| {
        cx.notify();
        l.launch(Launch::User, Box::new(Many)).unwrap();
    });
    f.frames(3);
    assert!(f.count(words) > 0, "{}", f.text());
}

#[test]
fn j43_a_rules_error_is_a_notice_until_fixed() {
    let mut f = fx();
    let live = f.m.live;
    let bad = ConfigEvent::Raw {
        tag: RULES_TAG,
        contents: Some("arrange_menu_delay = 0.5\n[[rule]]\nmatch = {}\n".into()),
    };
    rules_changed(&mut f.h.app, live, &bad);
    f.settle();
    let text = f.text();
    assert!(text.contains("Window rules not applied"), "{text}");
    assert!(text.contains("rules.toml:3:"), "line and column: {text}");
    // It stays.
    f.h.advance(Duration::from_secs(10));
    assert!(f.text().contains("rules.toml:3:"));
    // Another mistake replaces it; a fix clears it.
    let other = ConfigEvent::Raw {
        tag: RULES_TAG,
        contents: Some("arrange_menu_delay = 99\n".into()),
    };
    rules_changed(&mut f.h.app, live, &other);
    f.settle();
    assert!(f.text().contains("rules.toml:1:"));
    assert!(!f.text().contains("rules.toml:3:"));
    assert_eq!(f.count("Window rules not applied"), 1);
    let good = ConfigEvent::Raw {
        tag: RULES_TAG,
        contents: Some("arrange_menu_delay = 0.5\n".into()),
    };
    rules_changed(&mut f.h.app, live, &good);
    f.settle();
    assert!(!f.text().contains("Window rules not applied"));
    // Read before the first window, it is shown as soon as the desktop is.
    let dir = std::env::temp_dir().join(format!("livspeil-live-j43-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("rules.toml");
    std::fs::write(&path, "[[rule]]\nmatch = {}\n").unwrap();
    let f = fx_with(|live| livspeil_live::load_rules(live, &path));
    let _ = std::fs::remove_dir_all(&dir);
    assert!(f.text().contains("rules.toml:2:"), "{}", f.text());
}

/// The smallest and largest x `title` is seen at while everything settles.
fn travel(f: &mut Fx, title: &str) -> (f32, f32) {
    let (mut lo, mut hi) = (f32::MAX, f32::MIN);
    for _ in 0..400 {
        if !f.h.app.needs_frame() {
            break;
        }
        f.h.step();
        let x = f.seen(f.el(&format!("window:{title}"))).x;
        lo = lo.min(x);
        hi = hi.max(x);
    }
    (lo, hi)
}

#[test]
fn j44_a_refused_key_bumps_the_workspace_and_springs_back() {
    let mut f = fx();
    f.key("f");
    // A filled window cannot move: it bumps left and comes back.
    f.h.key(&format!("{MOD}-shift-left"));
    let (lo, hi) = travel(&mut f, "Window 1");
    assert!(lo < -20.0 && lo > -24.5, "about 24 px: {lo}");
    assert!(hi < 0.5, "no overshoot: {hi}");
    assert_eq!(f.seen(f.el("window:Window 1")), as_view(f.rect("Window 1")));
    // Without a direction, sideways.
    f.h.key(&format!("{MOD}-7"));
    let (lo, hi) = travel(&mut f, "Window 1");
    assert!(hi > 20.0 && hi < 24.5 && lo > -0.5, "{lo} {hi}");
    // Not on a repeat.
    f.repeat("shift-left");
    let (lo, _) = travel(&mut f, "Window 1");
    assert!(lo > -0.5, "{lo}");
    // A tile with nothing that way: refused in effect. The whole workspace
    // bumps: the other tile goes with the focused one.
    let mut f = fx();
    f.key("enter");
    f.key("l");
    f.h.key(&format!("{MOD}-shift-right"));
    let other = f.el("window:Window 1");
    let rest = f.seen(other).x;
    let mut furthest = rest;
    for _ in 0..400 {
        if !f.h.app.needs_frame() {
            break;
        }
        f.h.step();
        furthest = furthest.max(f.seen(other).x);
    }
    assert!(
        furthest > rest + 4.0,
        "the unfocused tile moves too: {furthest}"
    );
    assert_eq!(f.seen(other).x, rest);
    f.h.key(&format!("{MOD}-shift-right"));
    let (_, hi) = travel(&mut f, "Window 2");
    assert!(hi > 604.0 + 4.0, "{hi}");
    // Nothing under Reduce Motion.
    f.h.app.set_motion(MotionConfig {
        reduce_motion: true,
        ..MotionConfig::default()
    });
    f.settle();
    f.h.key(&format!("{MOD}-shift-right"));
    let (_, hi) = travel(&mut f, "Window 2");
    assert!(hi < 604.5, "{hi}");
}

#[test]
fn j45_the_workspace_dots_stay_put_and_give_way_to_a_count() {
    let mut f = fx();
    f.key("n");
    f.key("n");
    let dots = f.seen(f.el("dots"));
    assert!((dots.center().x - W / 2.0).abs() < 0.5, "centred: {dots:?}");
    f.key("l");
    assert!(f.text().contains("Tiled"));
    assert_eq!(f.seen(f.el("dots")), dots, "the label does not move them");
    let label = f.seen(f.el("layout"));
    assert!(label.x > dots.x + dots.width, "beside them: {label:?}");
    for _ in 3..32 {
        f.key("n");
    }
    assert_eq!(f.desktop().workspaces().len(), 32);
    let dot = f.seen(f.el("dot:1"));
    assert_eq!((dot.width, dot.height), (6.0, 6.0), "dots never shrink");
    assert!(f.h.app.find("count").is_none());
    // Narrow, or between the traffic lights and the edge: "32 / 32".
    f.h.app.set_viewport(ViewSize::new(480.0, 600.0));
    f.settle();
    assert!(f.h.app.find("dots").is_none());
    assert!(f.text().contains("32 / 32"), "{}", f.text());
    let mut f = fx_in(480.0, 600.0, 28.0, "Window 1", |_| {});
    f.key("n");
    f.key("n");
    let dots = f.seen(f.el("dots"));
    assert!(dots.x >= 80.0, "clear of the traffic lights: {dots:?}");
    let name = f.seen(f.el("menubar:Livspeil").child("lit"));
    assert!(name.x >= 80.0, "so is the app: {name:?}");
    for _ in 3..32 {
        f.key("n");
    }
    assert!(f.h.app.find("dots").is_none(), "{}", f.text());
    let count = f.seen(f.el("count"));
    assert!(count.x >= 80.0, "{count:?}");
}

/// A program with two windows.
struct Asker;

impl Client for Asker {
    fn start(&mut self, out: &mut Outbox) {
        for title in ["Asker", "Asker 2"] {
            out.send(Request::OpenWindow {
                title: title.into(),
                app_id: "test.asker".into(),
                size: Size::new(400.0, 300.0),
                style: livspeil_desk::WindowStyle::Framed,
            });
        }
    }

    fn event(&mut self, _: ClientEvent, _: &mut Outbox) {}

    fn content(&mut self, _: SurfaceId, _: &Theme) -> Element {
        div()
    }
}

#[test]
fn j46_a_window_asking_for_attention_is_marked_until_focused() {
    let mut f = fx();
    let live = f.m.live;
    live.update(&mut f.h.app, |l, cx| {
        cx.notify();
        l.launch(Launch::User, Box::new(Asker)).unwrap();
    });
    f.frames(2);
    // The second window of a program does not take the focus: it asks.
    assert_eq!(f.focused().as_deref(), Some("Asker"));
    let marker = f.part("Asker 2", &["title-bar", "attention"]);
    let o = f.h.app.opacity_of(marker).unwrap();
    assert!(o < 1.0, "fading in: {o}");
    f.settle();
    assert_eq!(f.h.app.opacity_of(marker), Some(1.0));
    let m = f.seen(marker);
    let title = f.seen(f.part("Asker 2", &["title-bar", "title"]));
    assert_eq!((m.width, m.height), (14.0, 14.0));
    assert!(m.x + m.width <= title.x, "before the title");
    let other = f.part("Asker", &["title-bar", "attention"]);
    assert!(f.h.app.bounds(other).is_none(), "the focused one has none");
    // Focused, it goes at once.
    let id = f.id("Asker 2");
    let live = f.m.live;
    live.update(&mut f.h.app, |l, cx| {
        cx.notify();
        l.command(Command::Focus(id)).unwrap();
    });
    f.h.step();
    assert!(f.h.app.bounds(marker).is_none());

    // A hidden workspace's dot is marked for a window waiting there.
    let mut f = fx_with(|live| {
        let rules =
            livspeil_desk::Rules::parse("[[rule]]\nmatch = { title = \"Mail\" }\nworkspace = 2\n")
                .unwrap();
        live.set_rules(rules);
    });
    let live = f.m.live;
    live.update(&mut f.h.app, |l, cx| {
        cx.notify();
        l.launch(Launch::User, Box::new(Blank::new("Mail")))
            .unwrap();
    });
    f.settle();
    assert!(f.h.app.find("dot:2:attention").is_some(), "{}", f.text());
    f.key("2");
    assert!(f.h.app.find("dot:2:attention").is_none());
}

#[test]
fn j47_a_dragged_tile_shows_where_it_would_go() {
    let mut f = fx();
    f.key("enter");
    f.key("l");
    let from = f.title_bar("Window 1");
    let two = f.rect("Window 2");
    let to = Point::new(two.x + two.width / 2.0, two.y + two.height / 2.0);
    let target = f.part("Window 2", &["drop"]);
    assert_eq!(f.h.app.opacity_of(target), Some(0.0));
    f.h.pointer_move(from.x, from.y);
    f.h.pointer_down(from.x, from.y);
    f.h.pointer_move(from.x + 20.0, from.y);
    f.settle();
    assert_eq!(f.h.app.opacity_of(target), Some(0.0), "not over it yet");
    assert!((f.opacity("window:Window 1") - 0.9).abs() < 0.01);
    let mut drawn = 0;
    for i in 1..=12 {
        let t = i as f32 / 12.0;
        f.h.pointer_move(from.x + (to.x - from.x) * t, from.y + (to.y - from.y) * t);
        drawn += f.h.step().map_or(0, |fr| fr.stats.views_rendered);
    }
    f.settle();
    assert_eq!(drawn, 0, "no view drawn while it moves");
    assert_eq!(f.h.app.opacity_of(target), Some(1.0));
    // Back over nothing, it fades; dropped there, it trades places.
    f.h.pointer_move(to.x, to.y);
    f.h.pointer_up(to.x, to.y);
    f.h.step();
    let o = f.h.app.opacity_of(target).unwrap();
    assert!(o < 1.0, "fading out: {o}");
    f.settle();
    assert_eq!(f.h.app.opacity_of(f.part("Window 2", &["drop"])), Some(0.0));
    assert_eq!(f.rect("Window 1"), two);
    assert_eq!(f.opacity("window:Window 1"), 1.0);
}

#[test]
fn j48_keys_resize_the_focused_window() {
    let mut f = fx();
    let r = f.rect("Window 1");
    f.key("ctrl-shift-right");
    assert_eq!(
        f.rect("Window 1"),
        Rect::new(r.x, r.y, r.width + 64.0, r.height)
    );
    f.key("ctrl-shift-left");
    assert_eq!(f.rect("Window 1"), r);
    f.key("ctrl-shift-down");
    assert_eq!(
        f.rect("Window 1"),
        Rect::new(r.x, r.y, r.width, r.height + 64.0)
    );
    f.key("ctrl-shift-up");
    assert_eq!(f.rect("Window 1"), r);
    // A tile moves its split; its neighbour follows.
    f.key("enter");
    f.key("l");
    f.key("tab");
    assert_eq!(f.focused().as_deref(), Some("Window 1"));
    f.key("ctrl-shift-right");
    assert_eq!(f.rect("Window 1").width, 588.0 + 64.0);
    assert_eq!(f.rect("Window 2").x, 604.0 + 64.0);
    f.key("ctrl-shift-left");
    assert_eq!(f.rect("Window 1").width, 588.0);
}

#[test]
fn j49_the_frame_buttons_give_when_pressed() {
    let mut f = fx();
    let close = f.part("Window 1", &["buttons", "Close"]);
    let c = f.seen(close).center();
    f.h.pointer_move(c.x, c.y);
    f.h.pointer_down(c.x, c.y);
    f.h.advance(Duration::from_millis(300));
    let s = f.h.app.scale_of(close).unwrap();
    assert!((s - 0.95).abs() < 0.01, "{s}");
    f.h.pointer_move(c.x, c.y + 100.0);
    f.h.pointer_up(c.x, c.y + 100.0);
    f.settle();
    assert_eq!(f.h.app.scale_of(close), Some(1.0));
    assert_eq!(f.windows(), ["Window 1"], "released elsewhere: no click");
}

#[test]
fn j51_a_window_let_go_stays_exactly_where_it_was_let_go() {
    // Dragged by its title bar.
    let mut f = fx();
    let from = f.title_bar("Window 1");
    let r0 = f.rect("Window 1");
    let el = f.el("window:Window 1");
    f.h.pointer_down(from.x, from.y);
    f.h.step();
    for i in 1..=6 {
        let k = i as f32;
        f.h.pointer_move(from.x + 20.0 * k, from.y + 10.0 * k);
        f.h.step();
    }
    f.h.pointer_up(from.x + 120.0, from.y + 60.0);
    let want = Rect::new(r0.x + 120.0, r0.y + 60.0, r0.width, r0.height);
    for frame in 0..20 {
        f.h.step();
        assert_eq!(f.seen(el), as_view(want), "frame {frame} after letting go");
    }
    assert_eq!(f.rect("Window 1"), want);

    // Resized by its right edge.
    let edge = f.seen(f.part("Window 1", &["right"])).center();
    f.h.pointer_down(edge.x, edge.y);
    f.h.step();
    for i in 1..=5 {
        f.h.pointer_move(edge.x - 20.0 * i as f32, edge.y);
        f.h.step();
    }
    f.h.pointer_up(edge.x - 100.0, edge.y);
    let want = Rect::new(want.x, want.y, want.width - 100.0, want.height);
    for frame in 0..20 {
        f.h.step();
        assert_eq!(f.seen(el), as_view(want), "frame {frame} after the resize");
    }
}

#[test]
fn j52_removing_the_shown_workspace_slides_back_to_its_neighbour() {
    let mut f = fx();
    let home = f.rect("Window 1");
    f.key("n");
    f.key("enter");
    assert_eq!(f.desktop().shown_workspace(), 1);
    let seen_before = f.seen(f.el("window:Window 2"));
    // Remove the shown workspace: the first comes back from the left, and
    // Window 2 goes with it from where it was seen.
    f.h.key(&format!("{MOD}-shift-n"));
    f.h.step();
    assert_eq!(f.desktop().workspaces().len(), 1);
    let w1 = f.seen(f.el("window:Window 1"));
    assert!(w1.x < home.x - W / 2.0, "comes in from the left: {w1:?}");
    let w2 = f.seen(f.el("window:Window 2"));
    assert!(
        (w2.x - seen_before.x).abs() < W / 10.0,
        "Window 2 stays about where it was seen: {w2:?} vs {seen_before:?}"
    );
    let mut lo = f32::MAX;
    for _ in 0..400 {
        if !f.h.app.needs_frame() {
            break;
        }
        f.h.step();
        lo = lo.min(f.seen(f.el("window:Window 1")).x);
    }
    assert!(lo > -W, "never further than a width: {lo}");
    assert_eq!(f.seen(f.el("window:Window 1")), as_view(home));
    assert_eq!(f.seen(f.el("window:Window 2")), as_view(f.rect("Window 2")));
}

#[test]
fn j53_fullscreen_covers_the_strip_without_a_frame_and_restores() {
    let mut f = fx();
    f.key("enter");
    f.key("tab");
    assert_eq!(f.focused().as_deref(), Some("Window 1"));
    let was = f.rect("Window 1");
    // mod+Shift+F: the whole window, strip included, in front.
    f.h.key(&format!("{MOD}-shift-f"));
    // It grows without overshoot: never past the window's edges.
    for _ in 0..400 {
        if !f.h.app.needs_frame() {
            break;
        }
        f.h.step();
        if let Some(el) = f.h.app.find("fullscreen:Window 1") {
            let b = f.seen(el);
            assert!(
                b.x >= -0.5 && b.y >= -0.5 && b.right() <= W + 0.5 && b.bottom() <= H + 0.5,
                "overshoot: {b:?}"
            );
        }
    }
    f.settle();
    assert_eq!(f.rect("Window 1"), Rect::new(0.0, 0.0, W, H));
    assert_eq!(f.windows().last().map(String::as_str), Some("Window 1"));
    let el = f.el("fullscreen:Window 1");
    assert!(close(
        Rect::new(
            f.seen(el).x,
            f.seen(el).y,
            f.seen(el).width,
            f.seen(el).height
        ),
        Rect::new(0.0, 0.0, W, H)
    ));
    // No frame: no title bar, no buttons.
    assert!(f.h.app.find("window:Window 1").is_none());
    assert!(f.h.app.bounds(el.child("title-bar")).is_none());
    assert!(f.h.app.bounds(el.child("content")).is_some());
    // Filling is refused while fullscreen; nothing moves.
    f.key("f");
    assert_eq!(f.rect("Window 1"), Rect::new(0.0, 0.0, W, H));
    // mod+Shift+F again: back where it was, framed.
    f.h.key(&format!("{MOD}-shift-f"));
    f.settle();
    assert_eq!(f.rect("Window 1"), was);
    f.part("Window 1", &["title-bar"]);
}

/// Where a desktop point is drawn while the desktop is drawn at `frame`
/// (its rectangle on screen; the canvas scales it uniformly).
fn staged(frame: livspeil_ui_layout::Rect, p: Point) -> Point {
    let scale = frame.width / W;
    Point::new(frame.x + p.x * scale, frame.y + p.y * scale)
}

fn near(a: f32, b: f32) -> bool {
    (a - b).abs() < 0.5
}

#[test]
fn j54_debug_mode_puts_the_desktop_on_a_canvas_beside_its_panels_and_gives_it_back() {
    let mut f = fx();
    let told = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let hook = told.clone();
    f.m.modes.on_debug(move |open| hook.borrow_mut().push(open));
    let whole = f.seen(f.el("desktop"));
    let window = f.rect("Window 1");
    assert!(
        f.h.app.find("debug-side").is_none(),
        "Live mode has no panels"
    );
    f.key("shift-d");
    let frame = f.seen(f.el("desktop"));
    let side = f.seen(f.el("debug-side"));
    let top = f.seen(f.el("debug-viewport-bar"));
    let bottom = f.seen(f.el("debug-bottom"));
    let canvas = f.seen(f.el("debug-canvas"));
    let status = f.seen(f.el("debug-status"));
    // Fit: the whole frame on the canvas, under the viewport bar and over
    // the status strip, the screen's shape kept, centred in the canvas with
    // the same margin on both sides of its tighter axis.
    assert!(
        near(canvas.y, top.y + top.height) && near(canvas.y + canvas.height, status.y),
        "the canvas between the bar and the status strip: {canvas:?}"
    );
    assert!(
        status.y + status.height < bottom.y && canvas.x + canvas.width < side.x,
        "the stage card stands apart from the panels"
    );
    assert!(
        frame.y >= top.y + top.height,
        "under the viewport bar: {frame:?}"
    );
    assert!(frame.x + frame.width <= side.x, "left of the side panel");
    assert!(frame.y + frame.height <= bottom.y, "above the bottom panel");
    assert!(
        near(frame.width / frame.height * H, W),
        "the screen's shape"
    );
    let (left, right) = (
        frame.x - canvas.x,
        canvas.x + canvas.width - (frame.x + frame.width),
    );
    let (above, below) = (
        frame.y - canvas.y,
        canvas.y + canvas.height - (frame.y + frame.height),
    );
    assert!(
        near(left, right) && near(above, below),
        "centred: {left} {right} {above} {below}"
    );
    assert!(
        left.min(above) >= 23.5,
        "a margin on the tighter axis: {left} {above}"
    );
    assert!(
        f.h.app.find("debug-zoom").is_some(),
        "the header shows the zoom"
    );
    assert_eq!(
        f.rect("Window 1"),
        window,
        "the window keeps its place and size"
    );
    // The side panel shows the desktop's inspection: the window is in it.
    let tree = f.h.app.dump_tree();
    let at = tree.find("debug-side").expect("the side panel");
    assert!(
        tree[at..].contains("\"Window 1\""),
        "the window's row is in the side panel"
    );
    // Leaving: the desktop grows back and the panels go once it has.
    f.key("shift-d");
    assert_eq!(f.seen(f.el("desktop")), whole);
    assert!(f.h.app.find("debug-side").is_none(), "the panels left");
    assert!(f.h.app.find("debug-top").is_none());
    assert!(
        !f.h.app.needs_frame(),
        "nothing runs once Live mode is back"
    );
    assert_eq!(
        *told.borrow(),
        [true, false],
        "reports were told it opened and closed"
    );
}

#[test]
fn j55_in_debug_mode_a_drag_on_the_shrunk_window_moves_it_by_what_the_pointer_did() {
    let mut f = fx();
    let before = f.rect("Window 1");
    f.key("shift-d");
    let frame = f.seen(f.el("desktop"));
    let scale = frame.width / W;
    // Press the title bar where it is drawn now, and move 100 by 50 on
    // screen: in the desktop's own space that is 1/scale as far.
    let from = staged(frame, f.title_bar("Window 1"));
    f.drag(from, Point::new(from.x + 100.0, from.y + 50.0));
    let after = f.rect("Window 1");
    let (dx, dy) = (after.x - before.x, after.y - before.y);
    assert!(
        (dx - 100.0 / scale).abs() < 1.5 && (dy - 50.0 / scale).abs() < 1.5,
        "moved by {dx},{dy}, expected {},{}",
        100.0 / scale,
        50.0 / scale
    );
    assert_eq!((after.width, after.height), (before.width, before.height));
}

/// A scroll at `at` with the desktop modifier held or not.
fn scroll(f: &mut Fx, at: Point, by: Vec2, held: bool) {
    let mut ev = livspeil_ui_core::pointer(
        livspeil_ui_core::PointerKind::Scroll(livspeil_ui_core::ScrollDelta::Pixels(
            by,
            livspeil_ui_core::ScrollGesture::Unknown,
        )),
        at.x,
        at.y,
        f.h.now(),
    );
    ev.modifiers.alt = held;
    f.h.app.dispatch(InputEvent::Pointer(ev));
    f.settle();
}

/// A29: the canvas. Mod+scroll zooms about the pointer, inside the frame
/// too; plain scroll inside the frame is the desktop's; scroll and drag
/// outside the frame pan; mod+0 and Fit fit again; a splitter drag refits
/// a fitted frame; leaving and opening again starts fitted.
#[test]
fn j61_the_debug_canvas_zooms_pans_and_fits() {
    let mut f = fx();
    f.key("shift-d");
    let fitted = f.seen(f.el("desktop"));
    // Mod+scroll over the window zooms in about the pointer.
    let at = Point::new(
        fitted.x + fitted.width * 0.25,
        fitted.y + fitted.height * 0.25,
    );
    let desk = |r: livspeil_ui_layout::Rect, p: Point| {
        Point::new((p.x - r.x) / (r.width / W), (p.y - r.y) / (r.width / W))
    };
    let under = desk(fitted, at);
    scroll(&mut f, at, Vec2::new(0.0, 40.0), true);
    let zoomed = f.seen(f.el("desktop"));
    assert!(zoomed.width > fitted.width * 1.3, "{zoomed:?}");
    let still = desk(zoomed, at);
    assert!(
        near(still.x, under.x) && near(still.y, under.y),
        "the point under the pointer stays: {under:?} {still:?}"
    );
    // Plain scroll over the frame does not move it.
    scroll(&mut f, at, Vec2::new(0.0, 40.0), false);
    assert_eq!(f.seen(f.el("desktop")), zoomed);
    // Mod+0 fits again; zoom out a step with mod+minus.
    f.key("0");
    assert_eq!(f.seen(f.el("desktop")), fitted);
    f.key("-");
    let smaller = f.seen(f.el("desktop"));
    assert!(near(smaller.width, fitted.width / 1.25), "{smaller:?}");
    // Outside the frame, a scroll pans and so does a drag.
    let empty = Point::new(smaller.x - 10.0, smaller.y + smaller.height / 2.0);
    scroll(&mut f, empty, Vec2::new(30.0, 0.0), false);
    let panned = f.seen(f.el("desktop"));
    assert!(near(panned.x, smaller.x + 30.0), "{panned:?}");
    let empty = Point::new(panned.x - 10.0, panned.y + panned.height / 2.0);
    f.drag(empty, Point::new(empty.x - 40.0, empty.y + 20.0));
    let dragged = f.seen(f.el("desktop"));
    assert!(
        near(dragged.x, panned.x - 40.0) && near(dragged.y, panned.y + 20.0),
        "{dragged:?}"
    );
    assert!(f.focused().is_some(), "the desktop keeps the keyboard");
    // The Fit button fits again.
    let fit = f.el("debug-fit");
    f.press(fit);
    assert_eq!(f.seen(f.el("desktop")), fitted);
    // A splitter drag widens the side panel: the fitted frame follows.
    let splitter = f.seen(f.el("splitter:right")).center();
    f.drag(splitter, Point::new(splitter.x - 120.0, splitter.y));
    let side = f.seen(f.el("debug-side"));
    let refit = f.seen(f.el("desktop"));
    assert!(side.width > 440.0, "{side:?}");
    assert!(
        refit.x + refit.width <= side.x && refit.width < fitted.width,
        "{refit:?}"
    );
    // Leaving and coming back starts fitted, with the panel as left.
    f.key("=");
    f.key("shift-d");
    f.key("shift-d");
    assert_eq!(f.seen(f.el("desktop")), refit);
}

/// A29 slice 2: the bottom panel's frame timeline. Recorded only while the
/// mode is open (here by the mode's own tick: no host claimed it), shown
/// under the canvas, held still by Freeze, forgotten on close.
#[test]
fn j62_the_debug_timeline_records_frames_only_while_open() {
    let mut f = fx();
    let timeline = f.m.modes.timeline();
    f.frames(30);
    assert!(timeline.is_empty(), "closed: nothing recorded");
    f.key("shift-d");
    f.frames(30);
    let recorded = timeline.len();
    assert!(recorded >= 30, "{recorded}");
    let bottom = f.seen(f.el("debug-bottom"));
    let canvas = f.seen(f.el("desktop"));
    let side = f.seen(f.el("debug-side"));
    assert!(
        near(bottom.y + bottom.height, H - 8.0),
        "at the bottom, the margin under it: {bottom:?}"
    );
    assert!(
        bottom.x + bottom.width <= side.x + 0.5,
        "under the canvas only"
    );
    assert!(
        canvas.y + canvas.height <= bottom.y,
        "the frame fits above it"
    );
    let summary = f.h.app.dump_tree();
    assert!(
        summary.contains("frames   interval p50"),
        "the summary is shown"
    );
    // Freeze holds the record still.
    let freeze = f.el("debug-freeze");
    f.press(freeze);
    let held = timeline.len();
    f.frames(30);
    assert_eq!(timeline.len(), held, "frozen");
    f.key("shift-d");
    assert!(timeline.is_empty(), "closing forgets");
    f.frames(30);
    assert!(timeline.is_empty(), "and records nothing");
}

/// A29 slice 3: the emulated screen. Choosing a resolution lays the
/// desktop out for it (Desk's output) and the frame takes its shape; a
/// scale changes the logical size; closing gives the real screen back.
#[test]
fn j63_the_debug_mode_emulates_another_screen_and_gives_the_real_one_back() {
    let mut f = fx();
    let real = f.desktop().output();
    f.key("shift-d");
    let pick = |f: &mut Fx, select: &str, option: &str| {
        let select = f.el(select);
        f.press(select);
        let option = f.el(&format!("option:{option}"));
        f.press(option);
    };
    pick(&mut f, "debug-resolution", "1080 x 1920");
    let output = f.desktop().output();
    assert_eq!((output.width, output.height), (1080.0, 1920.0), "portrait");
    let frame = f.seen(f.el("desktop"));
    assert!(
        (frame.width / frame.height - 1080.0 / 1920.0).abs() < 0.01,
        "the frame takes its shape: {frame:?}"
    );
    let area_bottom = f.seen(f.el("debug-bottom")).y;
    assert!(frame.y + frame.height <= area_bottom, "and fits the canvas");
    pick(&mut f, "debug-scale", "2x");
    let output = f.desktop().output();
    assert_eq!((output.width, output.height), (540.0, 960.0), "at 2x");
    assert!(
        f.text().contains("540 x 960 at 2x (emulated)"),
        "the header says so"
    );
    f.key("shift-d");
    assert_eq!(f.desktop().output(), real, "the real screen again");
    f.key("shift-d");
    assert_eq!(
        f.desktop().output(),
        real,
        "and the next opening starts from it"
    );
}

/// A29 slice 7: the viewport options. Pick selects the window pressed
/// instead of reaching it (its close button does not close it, its title
/// bar does not move it); Lock input holds the pointer on the frame and
/// every key but the Debug mode's own; Lock view stops zoom by gesture;
/// closing turns every option off.
#[test]
fn j64_viewport_options_pick_and_lock_and_end_with_the_mode() {
    let mut f = fx();
    let before = f.rect("Window 1");
    f.key("shift-d");
    let option = |f: &mut Fx, name: &str| {
        let toggle = f.el(&format!("icon-button:{name}"));
        f.press(toggle);
    };
    assert!(
        f.h.app.find("icon:basic/bx-cursor-click").is_some(),
        "off: the outline"
    );
    option(&mut f, "Pick");
    assert!(
        f.h.app.find("icon:filled/bx-cursor-click").is_some(),
        "on: filled"
    );
    let frame = f.seen(f.el("desktop"));
    let close = f.seen(f.part("Window 1", &["buttons", "Close"])).center();
    f.h.click(close.x, close.y);
    f.settle();
    assert_eq!(f.windows(), ["Window 1"], "picked, not closed");
    assert!(
        f.h.app.find("debug-selection").is_some(),
        "selected and outlined"
    );
    let from = staged(frame, f.title_bar("Window 1"));
    f.drag(from, Point::new(from.x + 80.0, from.y + 40.0));
    assert_eq!(f.rect("Window 1"), before, "not moved");
    option(&mut f, "Pick");
    // Lock input: the title bar does not move it and mod+F does not fill.
    option(&mut f, "Lock input");
    f.drag(from, Point::new(from.x + 80.0, from.y + 40.0));
    f.key("f");
    assert_eq!(f.rect("Window 1"), before, "neither moved nor filled");
    option(&mut f, "Lock input");
    // Lock view: mod+scroll leaves the zoom.
    option(&mut f, "Lock view");
    let at = Point::new(frame.x + 40.0, frame.y + 40.0);
    scroll(&mut f, at, Vec2::new(0.0, 40.0), true);
    assert_eq!(f.seen(f.el("desktop")), frame, "the view held");
    // Closing turns every option off; the next opening has none.
    f.key("shift-d");
    f.key("shift-d");
    let frame = f.seen(f.el("desktop"));
    scroll(&mut f, at, Vec2::new(0.0, 40.0), true);
    assert_ne!(f.seen(f.el("desktop")), frame, "the view moves again");
    let from = staged(f.seen(f.el("desktop")), f.title_bar("Window 1"));
    f.drag(from, Point::new(from.x + 80.0, from.y + 40.0));
    assert_ne!(f.rect("Window 1"), before, "and the window moves again");
}

/// A29 slice 7b: Live's locks in the viewport bar. Lock layout: the title
/// bar does not move the window and mod+F does not fill it (the desktop
/// refuses). Lock desktop keys: mod+F goes past Live (nothing fills) while
/// the Debug mode's own keys (zoom, leave) still work. Leaving the mode
/// unlocks both.
#[test]
fn j65_the_layout_and_key_locks_hold_until_the_mode_ends() {
    let mut f = fx();
    let before = f.rect("Window 1");
    f.key("shift-d");
    let option = |f: &mut Fx, name: &str| {
        let toggle = f.el(&format!("icon-button:{name}"));
        f.press(toggle);
    };
    option(&mut f, "Lock layout");
    assert!(
        f.h.app.find("icon:filled/bx-layout").is_some(),
        "on: filled"
    );
    let frame = f.seen(f.el("desktop"));
    let from = staged(frame, f.title_bar("Window 1"));
    f.drag(from, Point::new(from.x + 80.0, from.y + 40.0));
    f.key("f");
    assert_eq!(f.rect("Window 1"), before, "neither moved nor filled");
    option(&mut f, "Lock layout");
    option(&mut f, "Lock desktop keys");
    f.key("f");
    assert_eq!(f.rect("Window 1"), before, "mod+F went past Live");
    f.key("=");
    assert_ne!(f.seen(f.el("desktop")), frame, "the Debug zoom still works");
    f.key("shift-d");
    f.h.advance(std::time::Duration::from_millis(1500));
    assert!(f.h.app.find("debug-side").is_none(), "and so does leaving");
    f.key("f");
    assert_ne!(f.rect("Window 1"), before, "unlocked: mod+F fills");
}

/// A29 slice 7c: window drawing. Outlines draw each window's parts as
/// rectangles and no frame; content only drops the frame; hidden draws
/// nothing; labels name every window. The desktop's windows stay where
/// they are. Closing the mode draws them in full again; the next opening
/// draws them as last chosen.
#[test]
fn j66_window_drawing_changes_only_how_the_stage_is_drawn() {
    let mut f = fx();
    let before = f.rect("Window 1");
    f.key("shift-d");
    let choose = |f: &mut Fx, name: &str| {
        let toggle = f.el(&format!("icon-button:{name}"));
        f.press(toggle);
    };
    let has = |f: &Fx, name: &str| f.h.app.find(name).is_some();
    assert!(has(&f, "title") && !has(&f, "outline-window"), "in full");
    choose(&mut f, "Window outlines");
    assert!(has(&f, "outline-window") && has(&f, "outline-title-bar"));
    assert!(has(&f, "window-label"), "outlines are labelled");
    assert!(!has(&f, "title"), "no frame");
    choose(&mut f, "Window content only");
    assert!(has(&f, "content-only") && !has(&f, "title") && !has(&f, "outline-window"));
    choose(&mut f, "Window labels");
    assert!(has(&f, "window-label"));
    choose(&mut f, "Windows hidden");
    for name in ["content-only", "title", "window-label", "outline-window"] {
        assert!(!has(&f, name), "hidden: {name}");
    }
    assert_eq!(f.rect("Window 1"), before, "the desktop is unchanged");
    choose(&mut f, "Window outlines");
    f.key("shift-d");
    f.h.advance(std::time::Duration::from_millis(1500));
    assert!(
        has(&f, "title") && !has(&f, "outline-window"),
        "closed: in full"
    );
    assert!(!has(&f, "window-label"));
    f.key("shift-d");
    assert!(has(&f, "outline-window"), "reopened: as last chosen");
}

/// A28: the Debug mode's tabs. Only the visible tab is asked; a host's
/// source gets its own tab; a row about a subject is selected by a click,
/// and the selection goes when its subject does.
#[test]
fn j56_debug_tabs_ask_only_the_visible_report_and_rows_select_their_subject() {
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;

    use livspeil_inspect::{Inspect, Inspector, Subject};

    struct Probe {
        asked: Cell<usize>,
        windows: RefCell<Vec<u64>>,
    }
    impl Inspect for Probe {
        fn inspect(&self, out: &mut Inspector<'_>) {
            self.asked.set(self.asked.get() + 1);
            for w in self.windows.borrow().iter() {
                out.row_about(&format!("probe window {w}"), "open", Subject::Window(*w));
            }
        }
    }
    let probe = Rc::new(Probe {
        asked: Cell::new(0),
        windows: RefCell::new(vec![7, 8]),
    });
    let mut f = fx();
    f.m.modes.add("Probe", probe.clone());
    f.frames(60);
    assert_eq!(
        probe.asked.get(),
        0,
        "nothing asks while the mode is closed"
    );

    f.key("shift-d");
    f.frames(60);
    assert_eq!(
        probe.asked.get(),
        0,
        "the Desktop tab is visible: the probe is not asked"
    );
    let tab = f.el("tab:Probe");
    f.press(tab);
    assert!(probe.asked.get() > 0, "choosing the tab asks it at once");
    let tree = f.h.app.dump_tree();
    let report = tree.find("debug-report").expect("the report");
    assert!(
        tree[report..].contains("probe window 8"),
        "the probe's rows are shown"
    );

    // Select window 8 by its row; it is highlighted.
    let row = f.el("about:Window(8)");
    f.press(row);
    assert!(
        f.h.app.find("debug-row-selected").is_some(),
        "the row is selected"
    );
    // Window 8 closes: at the next refresh the selection goes with it.
    probe.windows.borrow_mut().retain(|w| *w != 8);
    f.frames(30);
    assert!(
        f.h.app.find("debug-row-selected").is_none(),
        "the selection went with its window"
    );

    f.key("shift-d");
    f.frames(60);
    let asked = probe.asked.get();
    f.frames(60);
    assert_eq!(probe.asked.get(), asked, "closed again, nothing asks");
}

/// A28e: selecting a window's row in the Debug mode outlines the window
/// where it is drawn on the shrunk desktop; dropping the selection removes
/// the outline.
#[test]
fn j57_a_selected_window_is_outlined_on_the_shrunk_desktop() {
    let mut f = fx();
    f.key("shift-d");
    assert!(f.h.app.find("debug-selection").is_none());
    let bits = f.id("Window 1").bits();
    let row = f.el(&format!("about:Surface({bits})"));
    f.press(row);
    let outline = f.seen(f.el("debug-selection"));
    let window = f.seen(f.el("window:Window 1"));
    let near = |a: f32, b: f32| (a - b).abs() < 1.0;
    assert!(
        near(outline.x, window.x)
            && near(outline.y, window.y)
            && near(outline.width, window.width)
            && near(outline.height, window.height),
        "the outline is on the window as drawn: {outline:?} vs {window:?}"
    );
    let row = f.el("debug-row-selected");
    f.press(row);
    assert!(
        f.h.app.find("debug-selection").is_none(),
        "unselected, no outline"
    );
}

/// A28i: Freeze stops the refresh of the visible report, Resume starts it
/// again, and closing the mode ends a freeze.
#[test]
fn j58_freeze_holds_the_report_until_resumed_or_the_mode_closes() {
    use std::cell::Cell;
    use std::rc::Rc;

    use livspeil_inspect::{Inspect, Inspector};

    struct Probe(Cell<usize>);
    impl Inspect for Probe {
        fn inspect(&self, out: &mut Inspector<'_>) {
            self.0.set(self.0.get() + 1);
            out.row("asked", self.0.get());
        }
    }
    let probe = Rc::new(Probe(Cell::new(0)));
    let mut f = fx();
    f.m.modes.add("Probe", probe.clone());
    f.key("shift-d");
    let tab = f.el("tab:Probe");
    f.press(tab);
    let freeze = f.el("debug-freeze");
    f.press(freeze);
    let frozen = probe.0.get();
    f.frames(60);
    assert_eq!(probe.0.get(), frozen, "frozen: the report is not asked");
    let resume = f.el("debug-freeze");
    f.press(resume);
    f.frames(30);
    assert!(probe.0.get() > frozen, "resumed: asked again");

    let freeze = f.el("debug-freeze");
    f.press(freeze);
    f.key("shift-d");
    f.key("shift-d");
    let reopened = probe.0.get();
    f.frames(30);
    assert!(
        probe.0.get() > reopened,
        "closing the mode ended the freeze"
    );
}

/// A28f: the Input tab shows where keys go and the recent input, a typed
/// character never by which one.
#[test]
fn j59_the_input_tab_shows_recent_input_and_keeps_typing_private() {
    use livspeil_ui_core::Key;
    let mut f = fx();
    f.key("shift-d");
    let tab = f.el("tab:Input");
    f.press(tab);
    f.h.app.dispatch(InputEvent::Key(KeyEvent {
        key: Key::Char('q'),
        modifiers: Default::default(),
        pressed: true,
        repeat: false,
        scancode: None,
    }));
    f.frames(30);
    let tree = f.h.app.dump_tree();
    let report = &tree[tree.find("debug-report").expect("the report")..];
    assert!(report.contains("keys go to"), "where keys go is shown");
    assert!(
        report.contains("Left down at"),
        "the click on the tab is listed"
    );
    assert!(report.contains("key a character down"), "the key is listed");
    assert!(!report.contains("key q"), "but not which character");
}

/// A28j: the switches a host offers are toggles; Slow motion (Live's own)
/// slows motion to a fifth and gives the speed back when the mode closes;
/// the seat's switches are not offered by this host.
#[test]
fn j60_slow_motion_is_a_switch_that_ends_with_the_mode() {
    let mut f = fx();
    let speed = f.h.app.motion().speed;
    f.key("shift-d");
    assert!(f.h.app.find("switch:Slow motion").is_some());
    assert!(f.h.app.find("switch:No scanout").is_none(), "a seat switch");
    let toggle = f.el("toggle");
    f.press(toggle);
    assert!(
        (f.h.app.motion().speed - speed * 0.2).abs() < 1e-6,
        "a fifth"
    );
    f.key("shift-d");
    assert!((f.h.app.motion().speed - speed).abs() < 1e-6, "given back");
    f.key("shift-d");
    assert!(
        (f.h.app.motion().speed - speed).abs() < 1e-6,
        "off when reopened"
    );
}

/// The Debug mode's layout (A33): the Shell's mode bar across the top with
/// the mode switch (Live leaves the mode, Dream is not offered yet), the
/// stage and the panels as cards whose gaps resize the right and bottom
/// panels (the top bar is fixed), and a status strip that follows the
/// pointer on the frame in the desktop's own coordinates.
#[test]
fn j67_the_mode_bar_switches_modes_and_the_status_strip_follows_the_pointer() {
    let mut f = fx();
    f.key("shift-d");
    for name in [
        "shell-bar",
        "segment:Live",
        "segment:Debug",
        "segment:Dream",
    ] {
        assert!(f.h.app.find(name).is_some(), "{name}");
    }
    assert!(f.h.app.find("splitter:right").is_some());
    assert!(f.h.app.find("splitter:bottom").is_some());
    assert!(f.h.app.find("splitter:top").is_none(), "the top is fixed");
    // Dream is shown, not offered: a click leaves the mode as it is.
    let dream = f.el("segment:Dream");
    f.press(dream);
    assert!(
        f.h.app.find("debug-side").is_some(),
        "still in the Debug mode"
    );
    // The pointer over the window's middle: the strip says where that is
    // on the desktop and which window it is.
    let window = f.rect("Window 1");
    // The frame is the whole desktop, scaled onto the canvas.
    let frame = f.seen(f.el("desktop"));
    let scale = frame.width / W;
    let (wx, wy) = (
        window.x + window.width / 2.0,
        window.y + window.height / 2.0,
    );
    f.h.pointer_move(frame.x + wx * scale, frame.y + wy * scale);
    f.settle();
    let tree = f.h.app.dump_tree();
    let (x, y) = (wx as i32, wy as i32);
    let said = tree
        .lines()
        .find(|l| l.contains("status-pointer"))
        .unwrap_or_default()
        .to_owned();
    let near = |s: &str, v: i32| {
        s.split(|ch: char| !ch.is_ascii_digit())
            .filter_map(|n| n.parse::<i32>().ok())
            .any(|n| (n - v).abs() <= 2)
    };
    assert!(near(&said, x) && near(&said, y), "{said} near {x}, {y}");
    assert!(
        tree.contains("status-window"),
        "the window under it is named"
    );
    // Off the canvas: the strip says so.
    let side = f.seen(f.el("debug-side")).center();
    f.h.pointer_move(side.x, side.y);
    f.settle();
    assert!(f.h.app.find("status-window").is_none());
    // Live leaves the mode.
    let live = f.el("segment:Live");
    f.press(live);
    f.h.advance(std::time::Duration::from_millis(1500));
    assert!(f.h.app.find("debug-side").is_none(), "back in Live mode");
    assert_eq!(f.rect("Window 1"), window, "the desktop is unchanged");
}

/// The timeline's plot fills its panel (A33; the owner saw it take half
/// the width and run into the summary): a full record spans the plot's
/// width, the plot sits under the summary and inside the panel, and a
/// slow frame's bar stands taller than a steady one's.
#[test]
fn j68_the_timeline_fills_its_panel() {
    use livspeil_live::mode::{Drawn, FrameMark};
    use std::time::Duration;
    let mut f = fx();
    f.key("shift-d");
    let timeline = f.m.modes.timeline();
    timeline.set_budget(Duration::from_micros(6_061));
    for i in 0..700u32 {
        let slow = i % 50 == 0;
        timeline.push(FrameMark {
            interval: Duration::from_micros(if slow { 30_000 } else { 6_100 }),
            work: Some(Duration::from_micros(1_000)),
            compose: Some(Duration::from_micros(300)),
            drawn: Some(Drawn::Composed),
            damaged: Some(0.01),
            missed: 0,
        });
    }
    f.h.advance(Duration::from_millis(400));
    let panel = f.seen(f.el("debug-bottom"));
    let summary = f.seen(f.el("debug-timeline-summary"));
    let plot_id = f.el("debug-timeline-plot");
    let plot = f.seen(plot_id);
    assert!(
        plot.y >= summary.y + summary.height,
        "under the summary: {plot:?} {summary:?}"
    );
    assert!(
        plot.y + plot.height <= panel.y + panel.height + 0.5,
        "inside the panel"
    );
    assert!(
        plot.width > panel.width - 40.0,
        "about the panel's width: {plot:?} {panel:?}"
    );
    let bars: Vec<_> =
        f.h.app
            .children_of(plot_id)
            .into_iter()
            .filter_map(|id| f.h.app.visual_bounds(id))
            .filter(|r| r.height > 0.0 && r.width < 10.0)
            .collect();
    let left = bars.iter().map(|r| r.x).fold(f32::MAX, f32::min);
    let right = bars.iter().map(|r| r.x + r.width).fold(0.0, f32::max);
    assert!(
        left - plot.x < 2.0,
        "the oldest frame at the left edge: {left} {plot:?}"
    );
    assert!(
        (plot.x + plot.width - right).abs() < 2.0,
        "the newest at the right edge"
    );
    let tallest = bars.iter().map(|r| r.height).fold(0.0, f32::max);
    let shortest = bars.iter().map(|r| r.height).fold(f32::MAX, f32::min);
    assert!(
        tallest > 1.5 * shortest,
        "slow frames stand out (a steady one is half the plot): {tallest} {shortest}"
    );
    assert!(tallest <= plot.height + 0.5, "no bar leaves the plot");
}

/// Opening and leaving the Debug mode is one motion (A33, the owner: the
/// panels close toward their sides while the stage grows, all in step):
/// mid-way the mode bar, the side and bottom panels and the desktop's
/// frame have all moved part of the way, the frame inside the canvas; a
/// key mid-way turns it around from where it is; at the end Live mode's
/// desktop fills the screen with no panels.
#[test]
fn j69_the_mode_change_is_one_motion() {
    let mut f = fx();
    let open_key = format!("{MOD}-shift-d");
    // Settled open, for reference.
    f.key("shift-d");
    let side_in = f.seen(f.el("debug-side"));
    let bottom_in = f.seen(f.el("debug-bottom"));
    let frame_in = f.seen(f.el("desktop"));
    // Leave, and look mid-way.
    f.h.key(&open_key);
    for _ in 0..6 {
        f.h.step();
    }
    let bar = f.seen(f.el("shell-bar"));
    let side = f.seen(f.el("debug-side"));
    let bottom = f.seen(f.el("debug-bottom"));
    let frame = f.seen(f.el("desktop"));
    let canvas = f.seen(f.el("debug-canvas"));
    assert!(bar.y < 0.0 && bar.y > -44.0, "the bar part way up: {bar:?}");
    assert!(
        side.x > side_in.x && side.x < W,
        "the side part way out: {side:?}"
    );
    assert!(
        bottom.y > bottom_in.y && bottom.y < H,
        "the bottom part way down: {bottom:?}"
    );
    assert!(
        frame.width > frame_in.width && frame.width < W,
        "the frame part way to the screen: {frame:?}"
    );
    let inside = |r: livspeil_ui_layout::Rect| {
        r.x >= canvas.x - 0.5
            && r.y >= canvas.y - 0.5
            && r.x + r.width <= canvas.x + canvas.width + 0.5
            && r.y + r.height <= canvas.y + canvas.height + 0.5
    };
    assert!(
        inside(frame),
        "the frame inside the canvas: {frame:?} {canvas:?}"
    );
    // Turned around mid-way: it goes back from where it is, no jump.
    f.h.key(&open_key);
    f.h.step();
    let back = f.seen(f.el("debug-side"));
    assert!(
        (back.x - side.x).abs() < 0.25 * side_in.width,
        "from where it was: {} -> {}",
        side.x,
        back.x
    );
    f.h.advance(std::time::Duration::from_millis(1500));
    assert_eq!(f.seen(f.el("debug-side")), side_in, "back in place");
    // Leave to the end: Live mode, the frame the screen.
    f.h.key(&open_key);
    f.h.advance(std::time::Duration::from_millis(1500));
    assert!(f.h.app.find("debug-side").is_none(), "no panels");
    let whole = f.seen(f.el("desktop"));
    assert_eq!(
        (whole.x, whole.y, whole.width, whole.height),
        (0.0, 0.0, W, H)
    );
}

/// The owner, on the seat: after dragging a panel's gap, Super+Shift+D no
/// longer left the Debug mode, until something else was clicked. A press
/// on anything that does not take focus (a gap, a strip, empty chrome)
/// must not cut Live's keys off.
#[test]
fn j70_live_keys_still_work_after_dragging_a_gap() {
    let mut f = fx();
    f.key("shift-d");
    let s = f.seen(f.el("splitter:right")).center();
    f.h.drag(
        livspeil_ui_layout::Point::new(s.x, s.y),
        livspeil_ui_layout::Point::new(s.x - 40.0, s.y),
        4,
    );
    f.settle();
    f.key("shift-d");
    f.h.advance(std::time::Duration::from_millis(1500));
    assert!(
        f.h.app.find("debug-side").is_none(),
        "the mode key still heard"
    );
    // And a press on the status strip (nothing focusable) too.
    f.key("shift-d");
    let strip = f.seen(f.el("debug-status")).center();
    f.h.click(strip.x, strip.y);
    f.settle();
    f.key("shift-d");
    f.h.advance(std::time::Duration::from_millis(1500));
    assert!(
        f.h.app.find("debug-side").is_none(),
        "after a press on the strip"
    );
}

/// A window on its way out is only seen: the pointer meets what is under it
/// (A58, S5).
#[test]
fn j71_a_press_during_a_close_fade_reaches_the_window_under_it() {
    let mut f = Fx::with_windows(3);
    let [one, two, three] = ["Window 1", "Window 2", "Window 3"].map(|t| f.id(t));
    // From back to front: Window 1 fills the workspace, Window 2 is out of
    // the way, Window 3 is where the press goes.
    f.command(Command::Fill(one));
    f.command(Command::Move {
        surface: two,
        to: livspeil_desk::Point::new(0.0, 60.0),
    });
    f.command(Command::Move {
        surface: three,
        to: livspeil_desk::Point::new(700.0, 400.0),
    });
    f.command(Command::Focus(two));
    f.command(Command::Focus(three));
    let at = f.title_bar("Window 3");
    f.h.key(&format!("{MOD}-q"));
    f.h.step();
    f.h.step();
    assert!(f.opacity("leaving:Window 3") > 0.05, "still seen");
    assert_eq!(
        f.focused().as_deref(),
        Some("Window 2"),
        "the next in front"
    );
    f.h.click(at.x, at.y);
    assert_eq!(
        f.focused().as_deref(),
        Some("Window 1"),
        "the press went on"
    );
}

/// A window sent to another workspace leaves as itself, not as a copy, and
/// turns round when it is sent back at once (A58, S5).
#[test]
fn j72_a_window_sent_away_leaves_as_itself_and_can_turn_round() {
    let mut f = fx();
    f.key("n");
    f.key("1");
    let home = f.rect("Window 1");
    let view = f.el("window:Window 1");
    let one = f.id("Window 1");
    let send = |f: &mut Fx, index| {
        let live = f.m.live;
        live.update(&mut f.h.app, |l, cx| {
            cx.notify();
            l.command(Command::ToWorkspace {
                surface: one,
                index,
            })
            .unwrap();
        });
        f.h.step();
    };
    send(&mut f, 1);
    f.h.step();
    let leaving = f.el("leaving:Window 1");
    assert_eq!(leaving, view, "the window itself");
    let (at, opacity) = (f.seen(leaving), f.opacity("leaving:Window 1"));
    assert!(at.x > home.x && opacity < 1.0);
    send(&mut f, 0);
    // It keeps its speed for a moment, and turns: nothing jumps.
    let turning = f.seen(f.el("window:Window 1")).x;
    assert!((turning - at.x).abs() < 20.0, "{turning} from {}", at.x);
    f.settle();
    assert_eq!(f.seen(f.el("window:Window 1")), as_view(home));
    assert_eq!(f.opacity("window:Window 1"), 1.0);
}

/// A motion takes the time `motion.toml` gives its kind (A58, S5).
#[test]
fn j73_windows_move_for_as_long_as_the_settings_say() {
    let frames = |motion: &str| {
        let mut f = fx();
        f.h.app.set_motion(MotionConfig::parse(motion).unwrap());
        f.h.key(&format!("{MOD}-f"));
        let mut n = 0;
        while f.seen(f.el("window:Window 1")).width < W - 0.5 {
            f.h.step();
            n += 1;
        }
        n
    };
    // 0.44 s at 60 frames a second (the last ones move less than a pixel),
    // and half as fast.
    let usual = frames("");
    assert!((20..=28).contains(&usual), "{usual}");
    let slow = frames("[changes.resize]\nspeed = 0.5\n");
    assert!(slow > usual * 3 / 2, "{slow} of {usual}");
}

/// However a drag ends, no window stays where it had it (A58, S5): the resized
/// window's app goes, and a dragged tile is filled by key.
#[test]
fn j74_a_drag_that_loses_its_window_lets_every_window_go() {
    let mut f = fx();
    f.key("enter");
    f.key("l");
    let one = f.id("Window 1");
    let c = f.seen(f.part("Window 1", &["right"])).center();
    f.h.pointer_down(c.x, c.y);
    f.h.pointer_move(c.x + 60.0, c.y);
    f.h.step();
    f.command(Command::ForceClose(one));
    assert_eq!(f.seen(f.el("window:Window 2")), as_view(f.rect("Window 2")));
    f.h.pointer_up(c.x + 60.0, c.y);
    f.settle();

    let mut f = fx();
    f.key("enter");
    f.key("l");
    let one = f.id("Window 1");
    let at = f.title_bar("Window 1");
    f.h.pointer_down(at.x, at.y);
    f.h.pointer_move(at.x + 80.0, at.y + 40.0);
    f.h.step();
    f.command(Command::Fill(one));
    assert_eq!(f.seen(f.el("window:Window 1")), as_view(f.rect("Window 1")));
    assert_eq!(f.opacity("window:Window 1"), 1.0);
    f.h.pointer_up(at.x + 80.0, at.y + 40.0);
    f.settle();
    assert_eq!(f.seen(f.el("window:Window 1")), as_view(f.rect("Window 1")));

    // A tile dragged over another goes: the other is marked no more.
    let mut f = fx();
    f.key("enter");
    f.key("l");
    let one = f.id("Window 1");
    let (at, to) = (f.title_bar("Window 1"), f.title_bar("Window 2"));
    f.h.pointer_down(at.x, at.y);
    f.h.pointer_move(to.x, to.y + 60.0);
    f.settle();
    let mark = f.part("Window 2", &["drop"]);
    assert_eq!(f.h.app.opacity_of(mark), Some(1.0));
    f.command(Command::ForceClose(one));
    f.settle();
    assert_eq!(f.h.app.opacity_of(mark), Some(0.0));
}

/// A window that closes while it leaves goes on fading where it is seen
/// (A58, S5).
#[test]
fn j75_a_window_closed_while_it_is_sent_away_fades_where_it_is_seen() {
    let mut f = fx();
    f.key("n");
    f.key("1");
    let one = f.id("Window 1");
    let live = f.m.live;
    for command in [
        Command::ToWorkspace {
            surface: one,
            index: 1,
        },
        Command::ForceClose(one),
    ] {
        live.update(&mut f.h.app, |l, cx| {
            cx.notify();
            l.command(command).unwrap();
        });
        f.h.step();
    }
    let group = f.el("workspace:1");
    let leaving = f.el("leaving:Window 1");
    assert!(f.h.app.bounds_within(leaving, group).is_some());
    f.settle();
    assert!(f.h.app.find("leaving:Window 1").is_none());
}

/// A switch reversed half way does what `interrupt` says: as Livspeil comes
/// the running slide lands and the way back starts over; with `continue` it
/// turns round where it is seen (A58, S6).
#[test]
fn j76_a_switch_reversed_mid_slide_follows_interrupt() {
    for (motion, turns) in [
        ("", false),
        ("[changes.workspace]\ninterrupt = \"continue\"\n", true),
    ] {
        let mut f = fx();
        f.h.app.set_motion(MotionConfig::parse(motion).unwrap());
        f.key("n");
        f.key("1");
        f.h.key(&format!("{MOD}-2"));
        for _ in 0..5 {
            f.h.step();
        }
        let before = f.seen(f.el("workspace:1")).x;
        assert!(before < -W * 0.1 && before > -W * 0.9, "{before}");
        f.h.key(&format!("{MOD}-1"));
        f.h.step();
        let after = f.seen(f.el("workspace:1")).x;
        if turns {
            assert!((after - before).abs() < W * 0.15, "{after} from {before}");
        } else {
            assert!(after < -W * 0.9, "it starts over: {after}");
        }
        f.settle();
        assert_eq!(f.seen(f.el("workspace:1")).x, 0.0);
        assert_eq!(f.opacity("workspace:2"), 0.0);
    }
}

/// The shown workspace is removed: its window stands still on the screen, to
/// the pixel, while its neighbour slides in under it, also at a fractional
/// scale; and the pointer that takes it on the way has it from there.
#[test]
fn j78_the_window_of_a_removed_workspace_stands_still() {
    for (scale, motion) in [
        (1.0, ""),
        (1.5, ""),
        (1.0, "interrupt = \"continue\""),
        (1.5, "interrupt = \"continue\""),
    ] {
        let what = format!("scale {scale}, {motion:?}");
        let mut f = fx();
        f.h.app.set_motion(MotionConfig::parse(motion).unwrap());
        f.h.app.set_scale_factor(scale);
        f.key("n");
        f.key("enter");
        let before = f.seen(f.el("window:Window 2"));
        f.h.key(&format!("{MOD}-shift-n"));
        let mut slid = 0.0_f32;
        for _ in 0..400 {
            f.h.step();
            let seen = f.seen(f.el("window:Window 2"));
            let off = (seen.x - before.x).abs().max((seen.y - before.y).abs());
            assert!(off < 0.01, "{what}: {seen:?}, was {before:?}");
            slid = slid.min(f.seen(f.el("workspace:1")).x);
            if !f.h.app.needs_frame() {
                break;
            }
        }
        assert!(slid < -W / 2.0, "{what}: the other one came in: {slid}");
        assert_eq!(f.seen(f.el("workspace:1")).x, 0.0, "{what}");

        // Again, and the pointer takes it half way.
        f.key("n");
        f.key("enter");
        let before = f.seen(f.el("window:Window 3"));
        f.h.key(&format!("{MOD}-shift-n"));
        for _ in 0..3 {
            f.h.step();
        }
        assert!(f.seen(f.el("workspace:1")).x < -1.0, "{what}: on its way");
        let (x, y) = (before.x + 60.0, before.y + 18.0);
        f.h.pointer_move(x, y);
        f.h.pointer_down(x, y);
        for k in 1..=30_u8 {
            let by = f32::from(k) * 3.0;
            f.h.pointer_move(x + by, y + by);
            f.h.step();
            let seen = f.seen(f.el("window:Window 3"));
            let off = (seen.x - before.x - by)
                .abs()
                .max((seen.y - before.y - by).abs());
            assert!(
                off <= 1.0 / scale + 0.01,
                "{what}, move {k}: {off} off the pointer"
            );
        }
        f.h.pointer_up(x + 90.0, y + 90.0);
        f.settle();
        let seen = f.seen(f.el("window:Window 3"));
        assert_eq!(seen, as_view(f.rect("Window 3")), "{what}");
        assert!(
            (seen.x - before.x - 90.0).abs() <= 1.0,
            "{what}: where it was let go"
        );
    }
}

/// A window's edge is taken while its workspace slides in: only the side that
/// is dragged moves, of a floating window as of a tile between two others.
#[test]
fn j79_an_edge_dragged_during_a_slide_moves_that_side_only() {
    // Floating.
    let mut f = fx();
    f.key("n");
    f.key("enter");
    let before = f.rect("Window 2");
    f.key("1");
    f.h.key(&format!("{MOD}-2"));
    // Until its right edge is on the screen.
    let slid = |f: &Fx| f.seen(f.el("workspace:2")).x;
    f.h.step();
    while slid(&f) > 200.0 {
        f.h.step();
    }
    assert!(slid(&f) > 20.0, "it slides: {}", slid(&f));
    let c = f.seen(f.part("Window 2", &["right"])).center();
    f.drag(c, Point::new(c.x + 100.0, c.y));
    f.settle();
    let after = f.rect("Window 2");
    assert_eq!((after.x, after.y), (before.x, before.y), "it stays put");
    assert!(
        (after.width - before.width - 100.0).abs() < 0.5,
        "{after:?}"
    );
    assert_eq!(f.seen(f.el("window:Window 2")), as_view(after));

    // A tile with one on its left and one on its right: the split between it
    // and the left one stays, and it stays beside the right one meanwhile.
    let mut f = fx();
    f.key("n");
    f.key("l");
    for _ in 0..8 {
        f.key("enter");
    }
    let names: Vec<String> = (2..=9).map(|n| format!("Window {n}")).collect();
    let rects = |f: &Fx| -> Vec<Rect> { names.iter().map(|w| f.rect(w)).collect() };
    let before = rects(&f);
    let end = |r: Rect| r.x + r.width;
    let beside = |t: Rect| {
        let right = |r: &Rect| r.x > end(t) && r.x < end(t) + 20.0 && r.y == t.y;
        before.iter().position(right)
    };
    let inner = (0..before.len()).find(|&t| before[t].x > 20.0 && beside(before[t]).is_some());
    let tile = inner.expect("a tile between two others");
    let right = beside(before[tile]).unwrap();
    f.key("1");
    f.h.key(&format!("{MOD}-2"));
    f.h.step();
    let edge = |f: &Fx| f.seen(f.part(&names[tile], &["right"])).center();
    while edge(&f).x > W - 100.0 {
        f.h.step();
    }
    assert!(slid(&f) > 5.0, "it slides: {}", slid(&f));
    let at = edge(&f);
    f.h.pointer_down(at.x, at.y);
    f.h.pointer_move(at.x + 20.0, at.y);
    f.h.step();
    let seen = |f: &Fx, w: usize| f.seen(f.el(&format!("window:{}", names[w])));
    let gap = seen(&f, right).x - seen(&f, tile).x - seen(&f, tile).width;
    let layout = before[right].x - end(before[tile]);
    assert!(
        (gap - layout).abs() < 1.0,
        "side by side: {gap} of {layout}"
    );
    f.h.pointer_up(at.x + 20.0, at.y);
    f.settle();
    let after = rects(&f);
    let (was, now) = (before[tile], after[tile]);
    assert!(
        (now.x - was.x).abs() < 0.5 && now.y == was.y,
        "{now:?}, was {was:?}"
    );
    assert!(
        (now.width - was.width - 20.0).abs() < 1.0,
        "{now:?}, was {was:?}"
    );
    assert!((end(after[right]) - end(before[right])).abs() < 0.5);
    for (now, was) in after.iter().zip(&before).filter(|(_, was)| was.x < 20.0) {
        assert!((now.width - was.width).abs() < 0.5, "{now:?}, was {was:?}");
    }
}

/// Workspace 2, with a window that is wide enough to press, slides in and is
/// `at` pixels from its place or less.
fn sliding_in(f: &mut Fx, at: f32) {
    f.h.key(&format!("{MOD}-2"));
    f.h.step();
    while f.seen(f.el("workspace:2")).x > at {
        f.h.step();
    }
    assert!(f.seen(f.el("workspace:2")).x > 5.0, "it slides");
}

/// A hand presses and moves a frame later and slowly, and what it pressed
/// moves on meanwhile: a window is caught by the press, not once the pointer
/// has gone far enough for a drag (the owner, Eden 0.1.15 candidate 1).
#[test]
fn j80_a_moving_window_is_caught_by_the_press() {
    for tiled in [false, true] {
        let mut f = fx();
        f.key("n");
        if tiled {
            f.key("l");
            f.key("enter");
        }
        f.key("enter");
        f.key("1");
        sliding_in(&mut f, 400.0);
        let before = f.seen(f.el("window:Window 2"));
        let (x, y) = (before.x + 60.0, before.y + 18.0);
        f.h.pointer_move(x, y);
        f.h.pointer_down(x, y);
        for k in 0..60_u8 {
            // Still for some frames, then a pixel a frame.
            let by = f32::from(k.saturating_sub(10));
            f.h.pointer_move(x + by, y);
            f.h.step();
            let off = f.seen(f.el("window:Window 2")).x - before.x - by;
            assert!(off.abs() < 1.1, "tiled {tiled}, frame {k}: {off} off");
        }
        f.h.pointer_up(x + 49.0, y);
        f.settle();
        let place = f.rect("Window 2");
        let seen = f.seen(f.el("window:Window 2"));
        assert!((seen.x - place.x).abs() < 1.0, "{seen:?}, placed {place:?}");
        if !tiled {
            assert!(
                (place.x - before.x - 49.0).abs() < 1.1,
                "where it was let go"
            );
        }
    }
}

/// The same for an edge: the slide waits while it is held, so the edge stays
/// under the pointer and the tiles beside each other, and goes on after.
#[test]
fn j81_an_edge_of_a_moving_window_is_caught_by_the_press() {
    let mut f = fx();
    f.key("n");
    f.key("l");
    f.key("enter");
    f.key("enter");
    let places = |f: &Fx| ["Window 2", "Window 3"].map(|w| f.rect(w));
    let before = places(&f);
    f.key("1");
    sliding_in(&mut f, 300.0);
    let edge = |f: &Fx| f.seen(f.part("Window 2", &["right"])).center();
    let at = edge(&f);
    f.h.pointer_move(at.x, at.y);
    f.h.pointer_down(at.x, at.y);
    for k in 0..60_u8 {
        let by = f32::from(k.saturating_sub(10));
        f.h.pointer_move(at.x + by, at.y);
        f.h.step();
        let off = edge(&f).x - at.x - by;
        // It is resized once the pointer has gone 3 px, as any window.
        assert!(off.abs() < 3.1, "frame {k}: {off} off the pointer");
        let [left, right] = ["Window 2", "Window 3"].map(|w| f.seen(f.el(&format!("window:{w}"))));
        assert!(
            (right.x - left.x - left.width - 8.0).abs() < 1.1,
            "beside each other"
        );
    }
    f.h.pointer_up(at.x + 49.0, at.y);
    f.settle();
    assert_eq!(f.seen(f.el("workspace:2")).x, 0.0, "the slide went on");
    let after = places(&f);
    assert_eq!(after[0].x, before[0].x);
    assert!(
        (after[0].width - before[0].width - 49.0).abs() < 1.1,
        "{after:?}"
    );
    assert_eq!(f.seen(f.el("window:Window 2")), as_view(after[0]));
}

/// Pressed and let go where it is, a moving window goes on to its place, and
/// trades places with nothing.
#[test]
fn j82_a_moving_window_that_is_only_pressed_goes_on() {
    let mut f = fx();
    f.key("n");
    f.key("l");
    f.key("enter");
    f.key("enter");
    let places = |f: &Fx| ["Window 2", "Window 3"].map(|w| f.rect(w));
    let before = places(&f);
    f.key("1");
    for part in ["title", "right"] {
        sliding_in(&mut f, 300.0);
        let w = f.seen(f.el("window:Window 2"));
        let at = if part == "title" {
            Point::new(w.x + 60.0, w.y + 18.0)
        } else {
            f.seen(f.part("Window 2", &["right"])).center()
        };
        f.h.pointer_move(at.x, at.y);
        f.h.pointer_down(at.x, at.y);
        for _ in 0..5 {
            f.h.step();
        }
        f.h.pointer_up(at.x, at.y);
        f.settle();
        assert_eq!(places(&f), before, "{part}");
        assert_eq!(
            f.seen(f.el("window:Window 2")),
            as_view(before[0]),
            "{part}"
        );
        f.key("1");
    }
}

/// A tile caught while its workspace slides and dropped on itself trades
/// places with nothing, though the pointer is where the desktop has another.
#[test]
fn j83_a_tile_dropped_during_a_slide_goes_home() {
    let mut f = fx();
    f.key("n");
    f.key("l");
    f.key("enter");
    f.key("enter");
    let places = |f: &Fx| ["Window 2", "Window 3"].map(|w| f.rect(w));
    let before = places(&f);
    f.key("1");
    sliding_in(&mut f, 400.0);
    let w = f.seen(f.el("window:Window 2"));
    let (x, y) = (w.x + 300.0, w.y + 18.0);
    assert!(x > before[1].x, "where the other tile will be");
    f.h.pointer_move(x, y);
    f.h.pointer_down(x, y);
    f.h.pointer_move(x + 6.0, y);
    f.h.step();
    f.h.pointer_up(x + 6.0, y);
    f.settle();
    assert_eq!(places(&f), before);
}

/// An edge is taken of a tile that is still on its way to its place: only the
/// split under the pointer moves (A113).
#[test]
fn j84_an_edge_of_a_tile_on_its_way_moves_one_split() {
    let mut f = fx();
    f.key("l");
    for _ in 0..7 {
        f.key("enter");
    }
    let names: Vec<String> = (1..=8).map(|n| format!("Window {n}")).collect();
    let rects = |f: &Fx| -> Vec<Rect> { names.iter().map(|w| f.rect(w)).collect() };
    let end = |r: Rect| r.x + r.width;
    let all = rects(&f);
    let tile = (0..all.len())
        .find(|&t| all[t].x > 20.0 && end(all[t]) < W - 20.0)
        .expect("a tile between two others");
    // It is dragged away and let go: it goes home.
    let from = f.title_bar(&names[tile]);
    f.h.pointer_move(from.x, from.y);
    f.h.pointer_down(from.x, from.y);
    f.h.pointer_move(from.x + 8.0, from.y + 60.0);
    f.h.step();
    f.h.pointer_up(from.x + 8.0, from.y + 60.0);
    f.h.step();
    let seen = f.seen(f.el(&format!("window:{}", names[tile])));
    let before = rects(&f);
    assert!(
        (seen.y - before[tile].y).abs() > 2.0,
        "on its way: {seen:?}, to {:?}",
        before[tile]
    );
    let at = f.seen(f.part(&names[tile], &["right"])).center();
    f.h.pointer_move(at.x, at.y);
    f.h.pointer_down(at.x, at.y);
    f.h.step();
    f.h.pointer_move(at.x + 20.0, at.y);
    f.h.step();
    f.h.pointer_up(at.x + 20.0, at.y);
    f.settle();
    let after = rects(&f);
    let (was, now) = (before[tile], after[tile]);
    assert!((now.x - was.x).abs() < 0.5, "{now:?}, was {was:?}");
    assert!((now.y - was.y).abs() < 0.5, "{now:?}, was {was:?}");
    assert!(
        (now.height - was.height).abs() < 0.5,
        "{now:?}, was {was:?}"
    );
    assert!(end(now) > end(was) + 5.0, "{now:?}, was {was:?}");
}

/// A window of which little is on the screen yet is pressed: it does not jump
/// to where more of it would show.
#[test]
fn j85_a_window_pressed_at_the_side_of_the_screen_stays() {
    let mut f = fx();
    f.key("n");
    f.key("enter");
    f.key("1");
    // Slowly, to meet it at the side of the screen.
    let slow = MotionConfig::parse("[changes.workspace]\nspeed = 0.1\n").unwrap();
    f.h.app.set_motion(slow);
    let on_screen = |f: &Fx| W - f.seen(f.el("window:Window 2")).x;
    f.h.key(&format!("{MOD}-2"));
    f.h.step();
    while on_screen(&f) < 10.0 {
        f.h.step();
    }
    assert!(on_screen(&f) < 60.0, "{}", on_screen(&f));
    let before = f.seen(f.el("window:Window 2"));
    let (x, y) = (before.x + 5.0, before.y + 18.0);
    f.h.pointer_move(x, y);
    f.h.pointer_down(x, y);
    f.h.step();
    let seen = f.seen(f.el("window:Window 2"));
    assert!((seen.x - before.x).abs() < 1.1, "{seen:?}, was {before:?}");
    f.h.pointer_up(x, y);
    f.settle();
}

/// The middle of the menubar's element `name`.
fn on_bar(f: &Fx, name: &str) -> Point {
    f.seen(f.el(name)).center()
}

fn press(f: &mut Fx, at: Point) {
    f.h.click(at.x, at.y);
    f.settle();
}

/// Choose `item` of the menu `title` of the menubar.
fn choose(f: &mut Fx, title: &str, item: &str) {
    let at = on_bar(f, &format!("menubar:{title}"));
    press(f, at);
    let at = f.seen(f.el(&format!("menuitem:{item}"))).center();
    press(f, at);
}

#[test]
fn j86_the_menubar_names_the_app_and_does_what_its_menus_say() {
    let mut f = fx();
    f.key("enter");
    assert!(f.h.app.find("menubar:Blank").is_some(), "{}", f.text());
    let has_it = f.h.app.focused();
    choose(&mut f, "Window", "Fill");
    assert_eq!(f.rect("Window 2"), full());
    choose(&mut f, "Window", "Restore");
    assert_ne!(f.rect("Window 2"), full());
    choose(&mut f, "Window", "Left half");
    assert!(f.rect("Window 2").width < W / 2.0);
    choose(&mut f, "Window", "Close window");
    assert_eq!(f.desktop().stack().count(), 1, "{}", f.text());
    // The menu goes with the keyboard, and back.
    f.key("enter");
    let last = f.desktop().focus();
    let at = on_bar(&f, "menubar:Window");
    press(&mut f, at);
    assert_ne!(f.h.app.focused(), has_it, "the menu has the keyboard");
    f.h.key("escape");
    f.settle();
    assert_eq!(f.desktop().focus(), last);
    assert_eq!(f.h.app.focused(), has_it, "not the bar");
    f.key("f");
    assert!(f.desktop().surface(last.unwrap()).unwrap().is_filled());
}

#[test]
fn j87_the_apps_menu_quits_it_and_none_is_the_sessions() {
    let mut f = fx();
    f.key("enter");
    f.key("enter");
    choose(&mut f, "Blank", "Window 1");
    let title = |f: &Fx| {
        let id = f.desktop().focus();
        id.and_then(|id| f.desktop().surface(id).map(|s| s.title().to_owned()))
    };
    assert_eq!(title(&f).as_deref(), Some("Window 1"));
    choose(&mut f, "Blank", "Quit Blank");
    assert_eq!(f.desktop().stack().count(), 0, "all three");
    assert!(f.h.app.find("menubar:Window").is_none());
    let live = f.m.live;
    assert!(!live.read(&f.h.app).quit_requested());
    assert_eq!(f.h.app.take_window_requests(), []);
    choose(&mut f, "Livspeil", "Log out");
    assert!(live.read(&f.h.app).quit_requested());
    // In a window, that closes.
    let asked = f.h.app.take_window_requests();
    assert_eq!(asked, [WindowRequest::Close]);
}

#[test]
fn j88_a_dot_shows_its_workspace() {
    let mut f = fx();
    f.key("n");
    f.key("n");
    assert_eq!(f.desktop().shown_workspace(), 2);
    let at = on_bar(&f, "dot:1");
    press(&mut f, at);
    assert_eq!(f.desktop().shown_workspace(), 0);
}

/// Over a fullscreen window there is no bar, and its place is the window's,
/// until the pointer reaches the edge. It stays while a menu is open.
#[test]
fn j89_the_menubar_comes_out_over_a_fullscreen_window() {
    let mut f = fx();
    let there = |f: &Fx| f.h.app.find("menubar").is_some();
    let id = f.desktop().focus().unwrap();
    let live = f.m.live;
    let fullscreen = |f: &mut Fx| {
        live.update(&mut f.h.app, |l, cx| {
            cx.notify();
            l.command(Command::ToggleFullscreen(id)).unwrap();
        });
        f.settle();
    };
    f.h.pointer_move(600.0, 300.0);
    assert!(there(&f));
    fullscreen(&mut f);
    assert!(!there(&f));
    // Near the edge is the app's: a tab or a tool bar is there.
    f.h.pointer_move(600.0, 5.0);
    f.settle();
    assert!(!there(&f));
    let window = f.el("fullscreen:Window 1");
    let hit = f.h.app.hit_test(Point::new(600.0, 5.0)).expect("a hit");
    assert!(f.h.app.bounds_within(hit, window).is_some());
    // A game that holds the pointer scrolls at the edges. One that takes it
    // while the bar is out sends that away, though the pointer never moves.
    for grab in [PointerGrab::Confined, PointerGrab::Locked] {
        f.h.app.grab_pointer(grab);
        f.h.pointer_move(600.0, 0.0);
        f.settle();
        assert!(!there(&f), "{grab:?}");
        f.h.app.grab_pointer(PointerGrab::Free);
        f.settle();
        assert_eq!(f.seen(f.el("menubar")).y, 0.0);
        f.h.app.grab_pointer(grab);
        f.settle();
        assert!(!there(&f), "{grab:?}");
        f.h.app.grab_pointer(PointerGrab::Free);
        f.settle();
    }
    // Out of the host's window over its top edge.
    f.h.app.dispatch(InputEvent::PointerLeft);
    f.settle();
    assert!(!there(&f));
    f.h.pointer_move(601.0, 0.0);
    f.settle();
    f.h.pointer_move(60.0, 20.0);
    f.settle();
    assert!(there(&f), "it stays while the pointer is on it");
    let at = on_bar(&f, "menubar:Window");
    press(&mut f, at);
    f.h.pointer_move(600.0, 400.0);
    f.settle();
    assert!(there(&f), "and while a menu is open");
    f.h.key("escape");
    f.settle();
    assert!(!there(&f));
    // A menu closed with the pointer on the bar leaves it there; and one
    // closed with it elsewhere does not keep the edge from calling it.
    f.h.pointer_move(601.0, 0.0);
    f.settle();
    press(&mut f, at);
    f.h.key("escape");
    f.settle();
    assert!(there(&f), "the pointer is on it");
    press(&mut f, at);
    f.h.pointer_move(600.0, 400.0);
    f.h.key("escape");
    f.h.pointer_move(600.0, 0.0);
    f.settle();
    assert!(there(&f), "straight back to the edge");
    f.h.pointer_move(600.0, 400.0);
    f.settle();
    assert!(!there(&f));
    // Out of fullscreen it is back, wherever the pointer is.
    fullscreen(&mut f);
    assert!(there(&f));
}

/// It goes and comes from where it is seen, and fades under Reduce Motion.
#[test]
fn j90_the_menubar_slides_and_can_be_turned_round() {
    for reduce_motion in [false, true] {
        let mut f = fx();
        f.h.app.set_motion(MotionConfig {
            reduce_motion,
            ..MotionConfig::default()
        });
        let id = f.desktop().focus().unwrap();
        f.m.live.update(&mut f.h.app, |l, cx| {
            cx.notify();
            l.command(Command::ToggleFullscreen(id)).unwrap();
        });
        // How far out it is, from 0 to 1.
        let out = |f: &Fx| {
            let Some(bar) = f.h.app.find("menubar") else {
                return 1.0;
            };
            if reduce_motion {
                assert_eq!(f.seen(bar).y, 0.0, "it stays in its place");
                1.0 - f.h.app.opacity_of(bar).unwrap()
            } else {
                -f.seen(bar).y / TOP
            }
        };
        let (mut was, mut step) = (0.0, 0.0);
        while was < 0.4 {
            f.h.step().expect("it moves");
            step = out(&f) - was;
            assert!((-0.001..0.5).contains(&step), "{was}");
            was = out(&f);
        }
        f.h.pointer_move(600.0, 0.0);
        f.h.step();
        let turned = (out(&f) - was).abs();
        assert!(
            turned <= step + 0.02,
            "from where it is: {turned} after {step}"
        );
        f.settle();
        assert_eq!(out(&f), 0.0);
    }
}

/// Hears of each press on the desktop, as the client of a Wayland app does,
/// whose menus close with one that is not on them.
struct Presses(Rc<Cell<u32>>);

impl Client for Presses {
    fn start(&mut self, _: &mut Outbox) {}

    fn event(&mut self, _: ClientEvent, _: &mut Outbox) {}

    fn pointer_pressed(&mut self) {
        self.0.set(self.0.get() + 1);
    }

    fn content(&mut self, _: SurfaceId, _: &Theme) -> Element {
        div()
    }
}

#[test]
fn j92_a_press_anywhere_on_the_menubar_closes_the_apps_menus() {
    let presses = Rc::new(Cell::new(0));
    let theirs = presses.clone();
    let mut f = fx_with(|live| {
        live.launch(Launch::User, Box::new(Presses(theirs)))
            .unwrap();
    });
    f.key("n");
    f.key("1");
    let title = on_bar(&f, "menubar:Window");
    let empty = Point::new(W * 0.75, 10.0);
    for (at, count) in [(title, 1), (empty, 2), (on_bar(&f, "dot:2"), 3)] {
        press(&mut f, at);
        assert_eq!(presses.get(), count, "{at:?}");
        f.h.key("escape");
        f.settle();
    }
}

/// The desktop sleeps between two minutes: it looks at the clock and draws
/// only a new one.
#[test]
fn j93_only_a_new_minute_draws() {
    let mut f = fx();
    let shell = f.m.shell;
    let clock = |minute| Clock::stopped((2026, 12, 26, 14, minute)).unwrap();
    shell.set_clock(&mut f.h.app, clock(5));
    f.settle();
    assert!(f.text().contains("14:05"), "{}", f.text());
    shell.set_clock(&mut f.h.app, clock(5));
    for _ in 0..3 {
        let next = f.h.app.next_timer().expect("it looks again");
        assert!(next <= Instant::now() + Duration::from_secs(40));
        f.h.app.run_timers(next);
        assert!(!f.h.app.needs_frame(), "nothing is new");
    }
    shell.set_clock(&mut f.h.app, clock(6));
    assert!(f.h.app.needs_frame());
    f.settle();
    assert!(f.text().contains("14:06"), "{}", f.text());
}

/// As on a Mac: the corner of the screen is Livspeil's menu, under its mark, a
/// title is pressed and dragged to what it should do, and nothing lights up
/// on the way past.
#[test]
fn j94_the_menubar_is_used_at_the_edge_and_by_dragging() {
    let mut f = fx();
    let bar = f.el("menubar");
    let lit = |f: &Fx| {
        let title = f.el("menubar:Window").child("lit");
        f.h.app.background(title).unwrap().alpha > 0.0
    };
    let title = on_bar(&f, "menubar:Window");
    f.h.pointer_move(title.x, title.y);
    f.settle();
    assert!(!lit(&f));
    press(&mut f, Point::new(0.0, 0.0));
    assert!(f.h.app.find("menuitem:Log out").is_some(), "{}", f.text());
    f.h.key("escape");
    f.settle();
    // Along the top edge to the Window menu, down to Fill, and let go.
    f.h.pointer_down(title.x, 0.0);
    f.settle();
    assert!(lit(&f));
    let fill = f.seen(f.el("menuitem:Fill")).center();
    f.h.pointer_move(fill.x, fill.y);
    f.settle();
    assert_ne!(f.rect("Window 1"), full());
    f.h.pointer_up(fill.x, fill.y);
    f.settle();
    assert_eq!(f.rect("Window 1"), full());
    assert!(!lit(&f));
    assert_eq!(f.seen(bar).y, 0.0);
}

/// Desktop keys act from a menu as from anywhere: it closes, and the keyboard
/// is the desktop's again.
#[test]
fn j95_desktop_keys_act_from_an_open_menu() {
    let mut f = fx();
    f.key("n");
    f.key("1");
    let title = on_bar(&f, "menubar:Window");
    let menu = |f: &Fx| f.h.app.find("menu-level-0").is_some();
    let from_menu = |f: &mut Fx, keys: &str| {
        press(f, title);
        assert!(menu(f), "before {keys}");
        f.key(keys);
        assert!(!menu(f), "after {keys}");
    };
    from_menu(&mut f, "f");
    assert_eq!(f.rect("Window 1"), full());
    from_menu(&mut f, "enter");
    assert_eq!(f.desktop().stack().count(), 2);
    from_menu(&mut f, "2");
    assert_eq!(f.desktop().shown_workspace(), 1);
    assert_eq!(f.h.app.focused(), Some(f.el("desktop")));
    f.key("1");
    from_menu(&mut f, "space");
    assert!(f.m.shell.shows_launcher(&f.h.app));
    // A key of the Debug mode's, which is not shown, is nobody's.
    f.key("0");
    assert!(f.m.shell.shows_launcher(&f.h.app));
    f.h.key("escape");
    f.settle();
    assert_eq!(f.h.app.focused(), Some(f.el("desktop")), "not the menu's");
    // Pressed and dragged to an item, which the key gets ahead of.
    f.h.pointer_down(title.x, title.y);
    f.settle();
    let item = f.seen(f.el("menuitem:Close window")).center();
    f.h.pointer_move(item.x, item.y);
    f.key("2");
    f.h.pointer_up(item.x, item.y);
    f.settle();
    assert_eq!(f.desktop().shown_workspace(), 1);
    f.key("1");
    assert_eq!(f.desktop().stack().count(), 2, "nothing was chosen");
    from_menu(&mut f, "shift-d");
    assert!(f.h.app.find("debug-side").is_some());
}

/// The Debug mode's controls are no place where desktop keys stop, and Lock
/// input holds everywhere.
#[test]
fn j96_desktop_keys_act_from_the_debug_controls() {
    let mut f = fx();
    f.key("n");
    f.key("1");
    f.key("shift-d");
    f.h.advance(Duration::from_millis(1500));
    let select = f.el("debug-scale");
    f.press(select);
    assert!(f.h.app.find("scale:2x").is_some() || f.text().contains("2x"));
    f.key("2");
    assert_eq!(f.desktop().shown_workspace(), 1);
    assert_eq!(f.h.app.focused(), Some(f.el("desktop")));
    let toggle = f.el("icon-button:Lock input");
    f.press(toggle);
    f.press(select);
    f.key("1");
    assert_eq!(f.desktop().shown_workspace(), 1, "locked");
}

/// A window with a field that records a shortcut: it claims every key while
/// it has the keyboard, and hears each one pressed.
struct Shortcuts(Rc<std::cell::RefCell<Vec<String>>>);

impl Client for Shortcuts {
    fn start(&mut self, out: &mut Outbox) {
        out.send(Request::OpenWindow {
            title: "Shortcuts".to_owned(),
            app_id: "livspeil.test.shortcuts".to_owned(),
            size: Size::new(400.0, 300.0),
            style: livspeil_desk::WindowStyle::Framed,
        });
    }

    fn event(&mut self, _: ClientEvent, _: &mut Outbox) {}

    fn content(&mut self, _: SurfaceId, _: &Theme) -> Element {
        let heard = self.0.clone();
        div().w_full().h_full().child(
            div()
                .name("shortcut-field")
                .size(160.0, 30.0)
                .focusable()
                .claims_keys(true)
                .on_key(livspeil_ui_core::Phase::Bubble, move |ev, cx| {
                    if ev.pressed {
                        heard.borrow_mut().push(ev.keystroke().to_string());
                        cx.stop_propagation();
                    }
                }),
        )
    }
}

/// The desktop's keys reach a field that records a shortcut, and act again
/// once it lets the keyboard go.
#[test]
fn s50_a_shortcut_field_takes_the_desktops_keys() {
    let heard = Rc::new(std::cell::RefCell::new(Vec::new()));
    let theirs = heard.clone();
    let mut f = fx_with(|live| {
        live.launch(Launch::User, Box::new(Shortcuts(theirs)))
            .unwrap();
    });
    f.key("n");
    f.key("1");
    let field = f.el("shortcut-field");
    f.h.app.focus(field);
    f.key("2");
    f.key("space");
    assert_eq!(
        *heard.borrow(),
        [format!("{MOD}-2"), format!("{MOD}-space")]
    );
    assert_eq!(
        f.desktop().shown_workspace(),
        0,
        "the field's, not the desktop's"
    );
    assert!(!f.m.shell.shows_launcher(&f.h.app));
    f.h.app.focus(f.el("desktop"));
    f.key("2");
    assert_eq!(f.desktop().shown_workspace(), 1);
    assert_eq!(heard.borrow().len(), 2);
}
