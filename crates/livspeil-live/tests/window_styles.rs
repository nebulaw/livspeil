// SPDX-FileCopyrightText: 2027 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Who draws a window's bar (D126, `specs/desk.md` 9), driven headless: a
//! window whose app's toolbar is the bar (Unified) beside one Live frames.
//! Case ids are those of `docs/test-plan.md`, section J.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use livspeil_desk::{
    Desktop, Launch, Rect, Request, Size, SurfaceId, WindowButtons, WindowState, WindowStyle,
};
use livspeil_live::{
    Blank, ButtonsPlace, Client, ClientEvent, Live, MOD, Mounted, Outbox, RULES_TAG, TITLE_BAR,
    mount, rules_changed,
};
use livspeil_ui_core::{App, Element, ElementId, TestHost, div};
use livspeil_ui_layout::{Point, Size as ViewSize};
use livspeil_ui_paint::{FontSystem as PaintFonts, PaintBridge};
use livspeil_ui_text::FontSystem;
use livspeil_ui_theme::{ConfigEvent, Theme};
use livspeil_ui_widgets::Env;

const W: f32 = 1200.0;
const H: f32 = 800.0;
/// The height of the tool's toolbar.
const BAND: f32 = 36.0;
/// Where the tool's button is in its toolbar.
const BUTTON_X: f32 = 80.0;

/// What the tool's app was told and what was done in it.
#[derive(Debug, Default)]
struct Seen {
    surface: Option<SurfaceId>,
    size: Option<Size>,
    buttons: Option<ButtonsPlace>,
    clicks: usize,
}

/// An app whose toolbar is its window's bar: a band that is a window
/// handle with a button in it, and a body below.
struct Tool {
    seen: Rc<RefCell<Seen>>,
}

impl Client for Tool {
    fn start(&mut self, out: &mut Outbox) {
        out.send(Request::OpenWindow {
            title: "Tool".to_owned(),
            app_id: "org.example.tool".to_owned(),
            size: Size::new(500.0, 340.0),
            style: WindowStyle::Unified,
        });
    }

    fn event(&mut self, event: ClientEvent, out: &mut Outbox) {
        match event {
            ClientEvent::Opened(surface) => self.seen.borrow_mut().surface = Some(surface),
            ClientEvent::CloseRequested(surface) => out.send(Request::Destroy(surface)),
            ClientEvent::Configure(_, c) => {
                let mut seen = self.seen.borrow_mut();
                (seen.size, seen.buttons) = (Some(c.size), c.buttons);
            }
            _ => {}
        }
    }

    fn content(&mut self, _surface: SurfaceId, _theme: &Theme) -> Element {
        let seen = Rc::clone(&self.seen);
        let button = div()
            .name("tool-button")
            .size(60.0, 24.0)
            .on_click(move |_, _| seen.borrow_mut().clicks += 1);
        div()
            .name("tool")
            .flex_col()
            .w_full()
            .h_full()
            .child(
                div()
                    .name("tool-band")
                    .w_full()
                    .h(BAND)
                    .flex_row()
                    .items_center()
                    .window_handle()
                    .child(div().w(BUTTON_X))
                    .child(button),
            )
            .child(div().name("tool-body").w_full().grow())
    }
}

struct Fx {
    h: TestHost,
    m: Mounted,
    seen: Rc<RefCell<Seen>>,
    _bridge: PaintBridge,
}

/// The desktop with a framed window and, in front, the tool.
fn fx() -> Fx {
    let bridge = PaintBridge::new(PaintFonts::test());
    let mut app = App::new();
    app.set_text_measurer(bridge.text.measurer());
    let env = Env::new(&mut app, FontSystem::test());
    let mut live = Live::new(Rect::new(0.0, 0.0, W, H));
    live.launch(Launch::User, Box::new(Blank::new("Window 1")))
        .unwrap();
    let seen = Rc::new(RefCell::new(Seen::default()));
    let tool = Tool {
        seen: Rc::clone(&seen),
    };
    live.launch(Launch::User, Box::new(tool)).unwrap();
    let m = mount(&mut app, &env, live, 0.0);
    let mut h = TestHost::new(app, ViewSize::new(W, H));
    h.run_until_idle(1000);
    Fx {
        h,
        m,
        seen,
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

    fn seen(&self, id: ElementId) -> livspeil_ui_layout::Rect {
        self.h.app.visual_bounds(id).expect("laid out")
    }

    fn part(&self, title: &str, path: &[&str]) -> ElementId {
        path.iter()
            .fold(self.el(&format!("window:{title}")), |id, key| id.child(key))
    }

    /// A point on the empty space of the tool's toolbar.
    fn band(&self) -> Point {
        let r = self.rect("Tool");
        Point::new(r.x + BUTTON_X / 2.0, r.y + BAND / 2.0)
    }

    fn settle(&mut self) {
        self.h.run_until_idle(2000);
    }

    fn key(&mut self, keys: &str) {
        self.h.key(&format!("{MOD}-{keys}"));
        self.settle();
    }

    fn drag(&mut self, from: Point, to: Point) {
        self.h.drag(from, to, 8);
        self.settle();
    }

    fn click(&mut self, at: Point) {
        self.h.click(at.x, at.y);
        self.settle();
    }

    fn buttons_at(&mut self, end: &str) {
        let rules = ConfigEvent::Raw {
            tag: RULES_TAG,
            contents: Some(format!("[window]\nbuttons = \"{end}\"\n")),
        };
        rules_changed(&mut self.h.app, self.m.live, &rules);
        self.settle();
    }
}

fn as_view(r: Rect) -> livspeil_ui_layout::Rect {
    livspeil_ui_layout::Rect::new(r.x, r.y, r.width, r.height)
}

fn near(a: f32, b: f32) -> bool {
    (a - b).abs() < 0.5
}

#[test]
fn j103_a_unified_window_s_content_is_the_whole_window_and_its_title_its_name() {
    let f = fx();
    let rect = f.rect("Tool");
    let seen = f.seen(f.el("tool"));
    assert_eq!(seen, as_view(rect), "the content is not the window");
    assert_eq!(
        f.seen.borrow().size,
        Some(Size::new(rect.width, rect.height))
    );
    // No title bar is drawn, and the title is still the window's name.
    let window = f.el("window:Tool");
    assert!(f.h.app.visual_bounds(window.child("title-bar")).is_none());
    let label =
        f.h.app
            .semantic_node(window)
            .and_then(|n| n.semantics?.get_label());
    assert_eq!(label, Some("Tool"));
}

#[test]
fn j104_its_buttons_sit_at_the_trailing_end_over_the_content_and_take_the_press() {
    let mut f = fx();
    let rect = f.rect("Tool");
    let told = f.seen.borrow().buttons.expect("told where the buttons are");
    assert_eq!(told.end, WindowButtons::Trailing);
    let place = told.rect(rect.width);
    let close = f.seen(f.part("Tool", &["buttons", "Close"]));
    let arrange = f.seen(f.part("Tool", &["buttons", "Arrange"]));
    for button in [close, arrange] {
        assert!(button.x >= rect.x + place.x && button.right() <= rect.x + place.right());
        assert!(button.y >= rect.y && button.bottom() <= rect.y + place.height);
    }
    assert!(close.x > arrange.x, "close is at the corner");
    // Over the toolbar, the button takes the press: the window closes.
    f.click(close.center());
    assert!(f.desktop().stack().all(|s| s.title() != "Tool"));
}

#[test]
fn j105_with_the_setting_the_buttons_sit_at_the_leading_end_in_every_style() {
    let mut f = fx();
    f.buttons_at("leading");
    let rect = f.rect("Tool");
    assert_eq!(
        f.seen.borrow().buttons.map(|b| b.end),
        Some(WindowButtons::Leading)
    );
    let close = f.seen(f.part("Tool", &["buttons", "Close"]));
    let arrange = f.seen(f.part("Tool", &["buttons", "Arrange"]));
    assert!(close.x < arrange.x && close.x - rect.x < 12.0, "{close:?}");
    // A framed window too, its title after them.
    let framed = f.rect("Window 1");
    let close = f.seen(f.part("Window 1", &["buttons", "Close"]));
    let title = f.seen(f.part("Window 1", &["title-bar", "title"]));
    assert!(close.x - framed.x < 12.0, "{close:?}");
    assert!(title.x > f.seen(f.part("Window 1", &["buttons"])).right() - 0.5);
    // And back.
    f.buttons_at("trailing");
    let close = f.seen(f.part("Tool", &["buttons", "Close"]));
    assert!(
        near(close.right(), f.rect("Tool").right() - 6.0),
        "{close:?}"
    );
}

#[test]
fn j106_a_drag_on_the_toolbar_s_empty_space_moves_the_window_a_control_does_not() {
    let mut f = fx();
    let before = f.rect("Tool");
    let from = f.band();
    f.drag(from, Point::new(from.x + 70.0, from.y + 40.0));
    let after = f.rect("Tool");
    assert!(
        near(after.x, before.x + 70.0) && near(after.y, before.y + 40.0),
        "{before:?} to {after:?}"
    );
    assert_eq!(f.seen(f.el("window:Tool")), as_view(after));
    // On the button in the toolbar: no move, and a click is a click.
    let button = f.seen(f.el("tool-button")).center();
    f.h.advance(Duration::from_secs(1));
    f.drag(button, Point::new(button.x + 70.0, button.y + 40.0));
    assert_eq!(f.rect("Tool"), after);
    f.click(button);
    assert_eq!(f.seen.borrow().clicks, 1);
    // Nor the content below the toolbar.
    let body = f.seen(f.el("tool-body")).center();
    f.drag(body, Point::new(body.x + 70.0, body.y + 40.0));
    assert_eq!(f.rect("Tool"), after);
}

#[test]
fn j107_a_tile_dragged_by_its_toolbar_trades_places() {
    let mut f = fx();
    f.key("l");
    let (tool, other) = (f.rect("Tool"), f.rect("Window 1"));
    assert_eq!(
        f.desktop().surface(f.id("Tool")).unwrap().state(),
        WindowState::Tiled
    );
    let to = Point::new(other.x + other.width / 2.0, other.y + other.height / 2.0);
    let from = f.band();
    f.drag(from, to);
    assert_eq!((f.rect("Tool"), f.rect("Window 1")), (other, tool));
}

#[test]
fn j108_a_double_click_on_the_toolbar_fills_and_restores() {
    let mut f = fx();
    let before = f.rect("Tool");
    let at = f.band();
    f.h.click(at.x, at.y);
    f.h.advance(Duration::from_millis(100));
    f.click(at);
    assert!(f.desktop().surface(f.id("Tool")).unwrap().is_filled());
    f.h.advance(Duration::from_secs(1));
    let at = f.band();
    f.h.click(at.x, at.y);
    f.h.advance(Duration::from_millis(100));
    f.click(at);
    assert_eq!(f.rect("Tool"), before);
}

#[test]
fn j109_a_framed_window_keeps_its_title_bar_and_is_told_of_no_buttons() {
    let f = fx();
    let rect = f.rect("Window 1");
    let bar = f.seen(f.part("Window 1", &["title-bar"]));
    assert!(
        near(bar.height, TITLE_BAR) && near(bar.y, rect.y),
        "{bar:?}"
    );
    let content = f.seen(f.part("Window 1", &["content"]));
    assert!(near(content.y, rect.y + TITLE_BAR), "{content:?}");
    let close = f.seen(f.part("Window 1", &["buttons", "Close"]));
    assert!(near(close.right(), rect.right() - 6.0), "{close:?}");
}
