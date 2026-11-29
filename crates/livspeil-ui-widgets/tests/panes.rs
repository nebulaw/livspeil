// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: MPL-2.0

//! PaneView: proportions, splitter drags, keys, limits and maximizing.

mod common;

use common::{Build, center, down, find, host_sized, moved, up};
use livspeil_ui_core::{App, CursorShape, Element, Model, Modifiers, TestHost, View, div, text};
use livspeil_ui_layout::{Point, Rect, Size, SplitNode, SplitTree};
use livspeil_ui_widgets::{Env, Pane, PaneView};

/// 801 × 601, so 800 and 600 are left after a line.
const SIZE: Size = Size::new(801.0, 601.0);

fn pane(id: &'static str, title: &'static str, min: (f32, f32)) -> SplitNode<Pane> {
    SplitNode::leaf(
        Pane::new(id, title, move |_| {
            div()
                .name(format!("body:{id}"))
                .w_full()
                .h_full()
                .focusable()
                .child(text(title))
        })
        .focus_target(format!("body:{id}")),
        Size::new(min.0, min.1),
    )
}

fn fixture() -> (TestHost, View<PaneView>) {
    let (h, panes, _) = sized();
    (h, panes)
}

/// Also the size of the box the panes are in.
fn sized() -> (TestHost, View<PaneView>, Model<Size>) {
    let mut out = None;
    let (h, _) = host_sized(SIZE, |app: &mut App, env: &Env| {
        let tree = SplitTree::new(SplitNode::row(
            0.6,
            pane("view", "View", (200.0, 100.0)),
            SplitNode::column(
                0.5,
                pane("top", "Top", (240.0, 100.0)),
                pane("bottom", "Bottom", (200.0, 150.0)),
            ),
        ));
        let panes = app.new_view(PaneView::new(env, tree));
        let size = app.new_model(SIZE);
        out = Some((panes, size));
        let build: Build = Box::new(move |cx| {
            let size = *size.read(cx);
            div()
                .size(size.width, size.height)
                .child(Element::view(&panes))
        });
        build
    });
    let (panes, size) = out.unwrap();
    (h, panes, size)
}

fn rect(h: &TestHost, name: &str) -> Rect {
    h.app.bounds(find(h, name)).unwrap()
}

fn drag(h: &mut TestHost, from: Point, to: Point) {
    let m = Modifiers::default();
    down(h, from, m);
    moved(
        h,
        Point::new((from.x + to.x) / 2.0, (from.y + to.y) / 2.0),
        m,
    );
    moved(h, to, m);
    up(h, to, m);
    h.run_until_idle(200);
}

fn key(h: &mut TestHost, keys: &str) {
    h.key(keys);
    h.run_until_idle(200);
}

fn resize(h: &mut TestHost, size: Model<Size>, to: Size) {
    size.update(&mut h.app, |s, cx| {
        *s = to;
        cx.notify();
    });
    h.run_until_idle(200);
}

#[test]
fn panes_take_their_shares() {
    let (h, _) = fixture();
    assert_eq!(rect(&h, "pane:view"), Rect::new(0.0, 0.0, 480.0, 601.0));
    assert_eq!(rect(&h, "pane:top"), Rect::new(481.0, 0.0, 320.0, 300.0));
    assert_eq!(
        rect(&h, "pane:bottom"),
        Rect::new(481.0, 301.0, 320.0, 300.0)
    );
    // Grabbed from both sides of the line.
    assert_eq!(rect(&h, "splitter:0"), Rect::new(476.0, 0.0, 9.0, 601.0));
    assert_eq!(rect(&h, "splitter:1"), Rect::new(481.0, 296.0, 320.0, 9.0));
}

#[test]
fn minimums_hold_and_proportions_come_back_after_a_small_window() {
    let (mut h, _, size) = sized();
    // 480 left: the column needs 240, more than its 0.4 of it.
    resize(&mut h, size, Size::new(481.0, 301.0));
    assert_eq!(rect(&h, "pane:view").width, 240.0);
    assert_eq!(rect(&h, "pane:top").width, 240.0);
    // 300 left: the bottom pane keeps its 150.
    assert_eq!(rect(&h, "pane:top").height, 150.0);
    assert_eq!(rect(&h, "pane:bottom").height, 150.0);
    resize(&mut h, size, SIZE);
    assert_eq!(rect(&h, "pane:view").width, 480.0);
    assert_eq!(rect(&h, "pane:top").height, 300.0);
}

#[test]
fn a_splitter_follows_the_pointer_within_the_minimums_and_resets() {
    let (mut h, _) = fixture();
    moved(&mut h, Point::new(478.0, 200.0), Modifiers::default());
    assert_eq!(h.app.take_cursor_request(), Some(CursorShape::ResizeEw));
    // Left of the line, over the first pane.
    drag(&mut h, Point::new(478.0, 200.0), Point::new(398.0, 200.0));
    assert_eq!(rect(&h, "pane:view").width, 400.0);
    assert_eq!(rect(&h, "pane:top").width, 400.0);
    // Past the right column's minimum of 240.
    let p = center(&h, "splitter:0");
    drag(&mut h, p, Point::new(790.0, p.y));
    assert_eq!(rect(&h, "pane:view").width, 560.0);
    assert_eq!(rect(&h, "pane:top").width, 240.0);
    // A double press restores it.
    let p = center(&h, "splitter:0");
    h.click(p.x, p.y);
    h.click(p.x, p.y);
    h.run_until_idle(200);
    assert_eq!(rect(&h, "pane:view").width, 480.0);
}

#[test]
fn a_focused_splitter_moves_with_the_arrows_and_enter_restores_it() {
    let (mut h, _) = fixture();
    let p = center(&h, "splitter:1");
    h.click(p.x, p.y);
    h.run_until_idle(200);
    key(&mut h, "down");
    key(&mut h, "down");
    assert_eq!(rect(&h, "pane:top").height, 324.0);
    key(&mut h, "up");
    assert_eq!(rect(&h, "pane:top").height, 312.0);
    key(&mut h, "enter");
    assert_eq!(rect(&h, "pane:top").height, 300.0);
}

#[test]
fn the_pane_under_the_pointer_is_maximized_and_restored() {
    let (mut h, panes) = fixture();
    // The keyboard is in the top pane, the pointer over the bottom one.
    let p = center(&h, "body:top");
    h.click(p.x, p.y);
    let p = center(&h, "body:bottom");
    moved(&mut h, p, Modifiers::default());
    let body = find(&h, "body:bottom");
    key(&mut h, "ctrl-b");
    assert_eq!(panes.read(&h.app).maximized(), Some("bottom"));
    assert_eq!(
        rect(&h, "pane:bottom"),
        Rect::new(0.0, 0.0, SIZE.width, SIZE.height)
    );
    for hidden in ["pane:view", "pane:top", "splitter:0", "splitter:1"] {
        assert!(h.app.find(hidden).is_none(), "{hidden}");
    }
    // The same element, now with the keyboard.
    assert_eq!(find(&h, "body:bottom"), body);
    assert_eq!(h.app.focused(), Some(body));
    key(&mut h, "ctrl-b");
    assert_eq!(panes.read(&h.app).maximized(), None);
    assert_eq!(rect(&h, "pane:view").width, 480.0);
    assert_eq!(find(&h, "body:bottom"), body);
    assert_eq!(h.app.focused(), Some(body));
}

#[test]
fn a_pane_is_maximized_by_its_button() {
    let (mut h, panes) = fixture();
    let p = center(&h, "maximize:view");
    h.click(p.x, p.y);
    h.run_until_idle(200);
    assert_eq!(panes.read(&h.app).maximized(), Some("view"));
    assert_eq!(rect(&h, "pane:view").width, SIZE.width);
    assert_eq!(h.app.focused(), h.app.find("body:view"));
    let p = center(&h, "maximize:view");
    h.click(p.x, p.y);
    h.run_until_idle(200);
    assert_eq!(panes.read(&h.app).maximized(), None);
}
