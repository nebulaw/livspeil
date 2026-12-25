// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! What a window's client hears of the size its window is seen at (D117).

use std::cell::RefCell;
use std::rc::Rc;

use livspeil_desk::{Command, Launch, Rect, Request, Size, SurfaceId};
use livspeil_ui_core::{Element, div};
use livspeil_ui_theme::Theme;

use super::Live;
use crate::client::{Client, ClientEvent, Configure, Outbox};
use crate::frame::TITLE_BAR;

type Heard = Rc<RefCell<Vec<(SurfaceId, Configure)>>>;

/// An app with two windows that keeps what it is told of them.
struct Hears(Heard);

impl Client for Hears {
    fn start(&mut self, out: &mut Outbox) {
        for title in ["a", "b"] {
            out.send(Request::OpenWindow {
                title: title.into(),
                app_id: "test.hears".into(),
                size: window(400.0, 300.0),
            });
        }
    }

    fn event(&mut self, event: ClientEvent, _: &mut Outbox) {
        if let ClientEvent::Configure(surface, configure) = event {
            self.0.borrow_mut().push((surface, configure));
        }
    }

    fn content(&mut self, _: SurfaceId, _: &Theme) -> Element {
        div()
    }
}

/// A desktop with two windows, the second with the keyboard, and what their
/// app has heard since it was last asked.
struct Fixture {
    live: Live,
    heard: Heard,
    a: SurfaceId,
    b: SurfaceId,
}

fn fixture() -> Fixture {
    let mut live = Live::new(Rect::new(0.0, 0.0, 1200.0, 800.0));
    let heard = Heard::default();
    live.launch(Launch::User, Box::new(Hears(heard.clone())))
        .unwrap();
    let id = |title: &str| {
        let mut stack = live.desktop().stack();
        stack.find(|s| s.title() == title).expect("open").id()
    };
    let (a, b) = (id("a"), id("b"));
    live.command(Command::Focus(b)).unwrap();
    assert_eq!(live.desktop().focus(), Some(b));
    heard.borrow_mut().clear();
    Fixture { live, heard, a, b }
}

impl Fixture {
    /// What was heard of `surface` since the last call: sizes, and whether
    /// each was on its way.
    fn sizes(&self, surface: SurfaceId) -> Vec<(f32, f32, bool)> {
        let heard = self.heard.borrow();
        let of = heard.iter().filter(|(s, _)| *s == surface);
        of.map(|(_, c)| (c.size.width, c.size.height, c.resizing))
            .collect()
    }

    fn placed(&self, surface: SurfaceId) -> Size {
        let rect = self.live.desktop().surface(surface).unwrap().rect();
        Size::new(rect.width, rect.height)
    }

    fn place(&mut self, surface: SurfaceId, width: f32, height: f32) {
        let rect = Rect::new(50.0, 50.0, width, height + TITLE_BAR);
        self.live.command(Command::Place { surface, rect }).unwrap();
    }
}

fn window(width: f32, height: f32) -> Size {
    Size::new(width, height + TITLE_BAR)
}

#[test]
fn a_window_on_a_stage_hears_the_size_it_is_seen_at() {
    let mut f = fixture();
    let asked = f.live.seen(f.a, window(500.4, 320.0), true);
    assert_eq!(asked, Some(Size::new(500.0, 320.0)), "whole pixels");
    assert_eq!(f.sizes(f.a), [(500.0, 320.0, true)]);
    // Said again, it is not told again.
    f.live.seen(f.a, window(500.4, 320.0), true);
    assert_eq!(f.sizes(f.a).len(), 1);
    // Where it is placed, it hears the desktop's size.
    f.live.seen(f.a, f.placed(f.a), false);
    assert_eq!(f.sizes(f.a).last(), Some(&(400.0, 300.0, false)));
    assert!(f.sizes(f.b).is_empty(), "the other window hears nothing");
}

#[test]
fn a_window_on_no_stage_hears_where_it_is_placed_at_once() {
    let mut f = fixture();
    f.place(f.a, 640.0, 480.0);
    assert_eq!(f.sizes(f.a), [(640.0, 480.0, false)]);
}

/// The frame the desktop gives a window another size: what the stage says
/// before it has followed is of where the window was going.
#[test]
fn a_window_given_another_size_hears_once_when_the_stage_has_followed() {
    let mut f = fixture();
    f.live.seen(f.a, f.placed(f.a), false);
    f.heard.borrow_mut().clear();
    f.place(f.a, 800.0, 600.0);
    assert!(f.sizes(f.a).is_empty(), "the stage has not said");
    f.live.seen(f.a, window(410.0, 310.0), true);
    f.live.seen(f.a, window(520.0, 380.0), true);
    assert!(f.sizes(f.a).is_empty(), "nor followed");
    f.live.settle_sizes();
    assert_eq!(f.sizes(f.a), [(520.0, 380.0, true)]);
    // From then on at once, as the stage says.
    f.live.seen(f.a, window(700.0, 500.0), true);
    f.live.seen(f.a, window(800.0, 600.0), false);
    assert_eq!(
        f.sizes(f.a)[1..],
        [(700.0, 500.0, true), (800.0, 600.0, false)]
    );
}

/// A stage that leaves a window as it is (one in the hand): what else changed
/// of it is heard with the size it is seen at.
#[test]
fn a_window_the_stage_leaves_hears_the_rest_at_the_size_it_is_seen_at() {
    let mut f = fixture();
    f.live.seen(f.a, f.placed(f.a), false);
    f.heard.borrow_mut().clear();
    f.place(f.a, 800.0, 600.0);
    f.live.settle_sizes();
    f.live.command(Command::Focus(f.a)).unwrap();
    // Where it is and that it has the keyboard, at the size it is seen at.
    assert_eq!(f.sizes(f.a), [(400.0, 300.0, false); 2]);
    assert!(f.heard.borrow().last().unwrap().1.focused);
}

/// A99 with D117: the keyboard goes with the press, also to a window that is
/// on its way to another size.
#[test]
fn a_window_on_its_way_hears_of_the_keyboard_at_once() {
    let mut f = fixture();
    f.live.seen(f.a, f.placed(f.a), false);
    f.live.seen(f.b, f.placed(f.b), false);
    f.place(f.a, 800.0, 600.0);
    f.live.seen(f.a, window(500.0, 400.0), true);
    f.live.settle_sizes();
    // Both on their way, the one that had the keyboard too.
    f.place(f.b, 200.0, 150.0);
    f.heard.borrow_mut().clear();
    f.live.command(Command::Focus(f.a)).unwrap();
    let heard = f.heard.borrow().clone();
    let told: Vec<_> = heard
        .iter()
        .map(|(s, c)| (*s, c.focused, c.size.width))
        .collect();
    // The one that loses it first, each at the size it is seen at.
    assert_eq!(told, [(f.b, false, 400.0), (f.a, true, 500.0)]);
}

#[test]
fn windows_given_other_sizes_hear_in_the_order_they_were_opened() {
    let mut f = fixture();
    f.live.seen(f.a, f.placed(f.a), false);
    f.live.seen(f.b, f.placed(f.b), false);
    f.heard.borrow_mut().clear();
    f.place(f.b, 700.0, 500.0);
    f.place(f.a, 800.0, 600.0);
    f.live.seen(f.b, window(450.0, 350.0), true);
    f.live.seen(f.a, window(460.0, 360.0), true);
    f.live.settle_sizes();
    let order: Vec<_> = f.heard.borrow().iter().map(|(s, _)| *s).collect();
    assert_eq!(order, [f.a, f.b]);
}

#[test]
fn a_closed_window_is_forgotten() {
    let mut f = fixture();
    f.live.seen(f.a, window(500.0, 400.0), true);
    f.place(f.a, 800.0, 600.0);
    assert!(f.live.untold.contains(&f.a));
    f.live.command(Command::ForceClose(f.a)).unwrap();
    assert!(!f.live.shown.contains_key(&f.a) && !f.live.untold.contains(&f.a));
    assert_eq!(f.live.seen(f.a, window(500.0, 400.0), true), None);
    f.live.settle_sizes();
    assert!(!f.live.shown.contains_key(&f.a));
}
