// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: MPL-2.0

//! Panel and DockView: splitter drags, limits, reset, collapse.

mod common;

use common::{center, find, host_sized, wait};
use livspeil_ui_core::{CursorShape, Element, TestHost, View, div, text};
use livspeil_ui_layout::{DockEdge, Point, Size};
use livspeil_ui_theme::MotionConfig;
use livspeil_ui_widgets::{DockView, Panel};

fn fixture() -> (TestHost, View<DockView>) {
    let mut out = None;
    let (h, _) = host_sized(Size::new(800.0, 500.0), |app, _| {
        let dock = app.new_view(
            DockView::new(|_| text("Canvas"))
                .panel(DockEdge::Left, 200.0, 120.0, |app| {
                    Panel::new("Layers").frost().render(app.theme())
                })
                .panel(DockEdge::Right, 240.0, 160.0, |app| {
                    Panel::new("Inspector").render(app.theme())
                })
                .panel(DockEdge::Bottom, 120.0, 60.0, |app| {
                    Panel::new("Timeline").render(app.theme())
                })
                .center_min(200.0, 100.0),
        );
        out = Some(dock);
        Box::new(move |_| div().size(800.0, 500.0).child(Element::view(&dock)))
    });
    (h, out.unwrap())
}

fn width(h: &TestHost, name: &str) -> f32 {
    h.app.bounds(find(h, name)).unwrap().width
}

#[test]
fn layout_matches_the_dock() {
    let (h, _) = fixture();
    assert_eq!(width(&h, "panel:Layers"), 200.0);
    assert_eq!(width(&h, "panel:Inspector"), 240.0);
    let tl = h.app.bounds(find(&h, "panel:Timeline")).unwrap();
    assert_eq!((tl.x, tl.width, tl.height), (200.0, 360.0, 120.0));
    let split = h.app.bounds(find(&h, "splitter:left")).unwrap();
    assert_eq!(split.x, 199.0 - 4.0);
    assert_eq!(split.width, 9.0);
}

#[test]
fn splitter_drags_with_limits() {
    let (mut h, dock) = fixture();
    let s = center(&h, "splitter:left");
    h.pointer_move(s.x, s.y);
    assert_eq!(h.app.take_cursor_request(), Some(CursorShape::ResizeEw));
    h.drag(s, Point::new(s.x + 50.0, s.y), 5);
    h.run_until_idle(100);
    assert_eq!(dock.read(&h.app).size(DockEdge::Left), Some(250.0));
    assert_eq!(width(&h, "panel:Layers"), 250.0);
    // Below the minimum: clamped.
    let s = center(&h, "splitter:left");
    h.drag(s, Point::new(s.x - 400.0, s.y), 5);
    h.run_until_idle(100);
    assert_eq!(dock.read(&h.app).size(DockEdge::Left), Some(120.0));
    // Past what leaves the center its minimum: 800 - 240 - 200.
    let s = center(&h, "splitter:left");
    h.drag(s, Point::new(s.x + 700.0, s.y), 5);
    h.run_until_idle(100);
    assert_eq!(dock.read(&h.app).size(DockEdge::Left), Some(360.0));
    // The right splitter grows to the left; the bottom one upward.
    let s = center(&h, "splitter:bottom");
    let _ = h.app.take_cursor_request();
    h.pointer_move(s.x, s.y);
    assert_eq!(h.app.take_cursor_request(), Some(CursorShape::ResizeNs));
    h.drag(s, Point::new(s.x, s.y - 30.0), 3);
    h.run_until_idle(100);
    assert_eq!(dock.read(&h.app).size(DockEdge::Bottom), Some(150.0));
}

#[test]
fn double_press_resets() {
    let (mut h, dock) = fixture();
    let s = center(&h, "splitter:right");
    h.drag(s, Point::new(s.x - 60.0, s.y), 4);
    h.run_until_idle(100);
    assert_eq!(dock.read(&h.app).size(DockEdge::Right), Some(300.0));
    wait(&mut h, 600);
    let s = center(&h, "splitter:right");
    h.click(s.x, s.y);
    wait(&mut h, 100);
    h.click(s.x, s.y);
    h.run_until_idle(200);
    assert_eq!(dock.read(&h.app).size(DockEdge::Right), Some(240.0));
    assert_eq!(width(&h, "panel:Inspector"), 240.0);
}

#[test]
fn collapse_springs_and_reduce_motion_jumps() {
    let (mut h, dock) = fixture();
    DockView::toggle(dock, &mut h.app, DockEdge::Left);
    h.step();
    h.step();
    let mid = dock.read(&h.app).shown_size(DockEdge::Left);
    assert!(mid > 0.0 && mid < 200.0, "animating: {mid}");
    h.run_until_idle(200);
    assert_eq!(dock.read(&h.app).shown_size(DockEdge::Left), 0.0);
    assert!(h.app.find("panel:Layers").is_none());
    assert!(h.app.find("splitter:left").is_none());
    // The center took the space.
    assert_eq!(h.app.bounds(find(&h, "panel:Timeline")).unwrap().x, 0.0);
    h.app.set_motion(MotionConfig {
        reduce_motion: true,
        ..MotionConfig::default()
    });
    DockView::toggle(dock, &mut h.app, DockEdge::Left);
    h.step();
    assert_eq!(dock.read(&h.app).shown_size(DockEdge::Left), 200.0);
    h.run_until_idle(100);
    assert_eq!(width(&h, "panel:Layers"), 200.0);
}

/// Cards with a gap: panels and the center stand the gap apart, the gap
/// beside a panel is its splitter (hover shows the grip, dragging
/// resizes, the maximum leaves room for the gaps), and a fixed side has
/// none.
#[test]
fn a_gap_between_cards_is_the_splitter_and_fixed_sides_have_none() {
    let mut out = None;
    let (mut h, _) = host_sized(Size::new(800.0, 500.0), |app, _| {
        let dock = app.new_view(
            DockView::new(|_| div().name("stage").w_full().h_full())
                .panel(DockEdge::Top, 40.0, 40.0, |_| {
                    div().name("bar").w_full().h_full()
                })
                .fixed(DockEdge::Top)
                .panel(DockEdge::Right, 240.0, 160.0, |_| {
                    div().name("side").w_full().h_full()
                })
                .center_min(200.0, 100.0)
                .gap(8.0)
                .cards(10.0),
        );
        out = Some(dock);
        Box::new(move |_| div().size(800.0, 500.0).child(Element::view(&dock)))
    });
    let dock = out.unwrap();
    let side = h.app.bounds(find(&h, "side")).unwrap();
    let stage = h.app.bounds(find(&h, "stage")).unwrap();
    let bar = h.app.bounds(find(&h, "bar")).unwrap();
    assert_eq!((side.x, side.width), (560.0, 240.0));
    assert_eq!(
        (stage.x, stage.width),
        (0.0, 552.0),
        "the gap before the side"
    );
    assert_eq!((stage.y, bar.height), (48.0, 40.0), "the gap under the bar");
    assert!(h.app.find("splitter:top").is_none(), "the top is fixed");
    let grip = h.app.bounds(find(&h, "splitter:right")).unwrap();
    assert_eq!(
        (grip.x, grip.width),
        (552.0 - 4.0, 16.0),
        "the gap and its slop"
    );
    // Grabbed in the gap's middle: the side grows to the left.
    let s = center(&h, "splitter:right");
    h.pointer_move(s.x, s.y);
    assert_eq!(h.app.take_cursor_request(), Some(CursorShape::ResizeEw));
    h.drag(s, Point::new(s.x - 40.0, s.y), 4);
    h.run_until_idle(100);
    assert_eq!(dock.read(&h.app).size(DockEdge::Right), Some(280.0));
    // At most what leaves the center its minimum and the gap: 800 - 200 - 8.
    let s = center(&h, "splitter:right");
    h.drag(s, Point::new(s.x - 900.0, s.y), 4);
    h.run_until_idle(100);
    assert_eq!(dock.read(&h.app).size(DockEdge::Right), Some(592.0));
}

/// Presence (a mode switch, a focus mode): set_present(false) closes every
/// panel toward its own edge, the gaps and the margin with them, and the
/// center grows to the whole dock, all on one spring; mid-way the panels
/// are where shown_dock says; set_present(true) brings the same layout
/// back. No splitter while they come or go.
#[test]
fn panels_leave_together_and_the_center_takes_the_dock() {
    let mut out = None;
    let (mut h, _) = host_sized(Size::new(800.0, 500.0), |app, _| {
        let dock = app.new_view(
            DockView::new(|_| div().name("stage").w_full().h_full())
                .panel(DockEdge::Right, 240.0, 160.0, |_| {
                    div().name("side").w_full().h_full()
                })
                .panel(DockEdge::Bottom, 120.0, 60.0, |_| {
                    div().name("timeline").w_full().h_full()
                })
                .gap(8.0)
                .margin(8.0)
                .cards(10.0)
                .center_card(),
        );
        out = Some(dock);
        Box::new(move |_| div().size(800.0, 500.0).child(Element::view(&dock)))
    });
    let dock = out.unwrap();
    let open = h.app.bounds(find(&h, "stage")).unwrap();
    assert_eq!((open.x, open.y), (8.0, 8.0), "inside the margin");
    assert_eq!(open.width, 800.0 - 8.0 - 240.0 - 8.0 - 8.0);
    DockView::set_present(dock, &mut h.app, false);
    // Mid-way: every part moved by the same share, where shown_dock says.
    let mut shares = Vec::new();
    for _ in 0..6 {
        h.step();
        let d = dock.read(&h.app);
        let p = d.presence();
        let m = d.shown_margin();
        let layout = d.shown_dock().layout(livspeil_ui_layout::Rect::new(
            m,
            m,
            800.0 - 2.0 * m,
            500.0 - 2.0 * m,
        ));
        let stage = h.app.bounds(find(&h, "stage")).unwrap();
        // Element edges are snapped to whole pixels.
        let near = |a: f32, b: f32| (a - b).abs() <= 1.0;
        let c = layout.center;
        assert!(
            near(stage.x, c.x)
                && near(stage.y, c.y)
                && near(stage.width, c.width)
                && near(stage.height, c.height),
            "{stage:?} {c:?} at {p}"
        );
        assert!(
            h.app.find("splitter:right").is_none(),
            "no splitter mid-way"
        );
        shares.push(p);
    }
    assert!(
        shares.windows(2).all(|w| w[1] <= w[0]),
        "it only closes: {shares:?}"
    );
    assert!(shares[0] < 1.0 && shares[5] > 0.0, "moving: {shares:?}");
    h.run_until_idle(300);
    assert_eq!(dock.read(&h.app).presence(), 0.0);
    let closed = h.app.bounds(find(&h, "stage")).unwrap();
    assert_eq!(
        (closed.x, closed.y, closed.width, closed.height),
        (0.0, 0.0, 800.0, 500.0),
        "the center takes the dock"
    );
    assert!(h.app.find("side").is_none() && h.app.find("timeline").is_none());
    DockView::set_present(dock, &mut h.app, true);
    h.run_until_idle(300);
    assert_eq!(
        h.app.bounds(find(&h, "stage")).unwrap(),
        open,
        "the same layout back"
    );
    assert!(h.app.find("splitter:right").is_some());
}
