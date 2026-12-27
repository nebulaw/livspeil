// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: MPL-2.0

//! Picker: narrowing by typing, keys, pointer and focus.

mod common;

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use common::{click, find, golden_dir, host_sized, scene};
use livspeil_testkit::assert_golden;
use livspeil_ui_core::{TestHost, div};
use livspeil_ui_layout::Size;
use livspeil_ui_theme::Components;
use livspeil_ui_widgets::{Picker, PickerItem, searching};

struct Fx {
    h: TestHost,
    picker: Picker,
    picked: Rc<RefCell<Vec<usize>>>,
}

/// A window with a focusable `below` and a picker of 20 numbered items.
fn fixture() -> Fx {
    let picked = Rc::new(RefCell::new(Vec::new()));
    let log = picked.clone();
    let mut out = None;
    let (mut h, env) = host_sized(Size::new(800.0, 600.0), |app, env| {
        let items = (0..20)
            .map(|i| {
                PickerItem::new(format!("item{i}"), format!("number {i}")).icon("filled/bx-window")
            })
            .collect::<Vec<_>>();
        out = Some(Picker::new(
            app,
            env,
            "pick",
            "Choose",
            searching(items),
            move |item, _| {
                let n = item.label.trim_start_matches("item").parse().unwrap();
                log.borrow_mut().push(n);
            },
        ));
        Box::new(|_| {
            div()
                .w_full()
                .h_full()
                .child(div().name("below").size(40.0, 40.0).focusable())
        })
    });
    let below = find(&h, "below");
    env.focus(&mut h.app, below);
    h.run_until_idle(100);
    Fx {
        h,
        picker: out.unwrap(),
        picked,
    }
}

impl Fx {
    /// Change the component styles, as saving theme.toml does.
    fn style(&mut self, change: impl FnOnce(&mut Components)) {
        let mut theme = self.h.app.theme().clone();
        change(&mut theme.tokens.components);
        self.h.app.set_theme(theme);
        self.h.run_until_idle(300);
    }

    /// Float, starting at `top` of the window's height.
    fn float_at(&mut self, top: f32) {
        self.style(|c| c.launcher.top = top);
        self.picker.float(&mut self.h.app);
    }

    fn open(&mut self) {
        self.picker.open(&mut self.h.app);
        self.h.run_until_idle(300);
    }

    fn key(&mut self, key: &str) {
        self.h.key(key);
        self.h.run_until_idle(300);
    }

    fn type_text(&mut self, text: &str) {
        self.h.type_text(text);
        self.h.run_until_idle(300);
    }

    fn shows(&self, name: &str) -> bool {
        self.h.app.find(name).is_some()
    }

    fn open_now(&self) -> bool {
        self.picker.is_open(&self.h.app)
    }

    fn focused(&self) -> Option<std::rc::Rc<str>> {
        self.h
            .app
            .focused()
            .and_then(|f| self.h.app.label(f))
            .map(|l| l.to_string().into())
    }
}

#[test]
fn typing_narrows_and_enter_chooses_the_highlighted_item() {
    let mut f = fixture();
    f.open();
    assert_eq!(f.focused().as_deref(), Some("pick-query"));
    assert!(f.shows("pick:item0"));
    f.type_text("item1");
    // item1 itself, then item10..item19.
    assert!(f.shows("pick:item19") && !f.shows("pick:item2"));
    f.key("down");
    f.key("down");
    f.key("up");
    f.key("enter");
    assert_eq!(*f.picked.borrow(), [10]);
    assert!(!f.open_now());
    assert_eq!(f.focused().as_deref(), Some("below"));

    // Opening again starts over.
    f.open();
    assert!(f.shows("pick:item0"));
    f.key("up");
    f.key("enter");
    assert_eq!(*f.picked.borrow(), [10, 0]);
}

#[test]
fn escape_and_an_empty_result_choose_nothing() {
    let mut f = fixture();
    f.open();
    f.type_text("zzz");
    assert!(f.shows("pick-none"));
    f.key("enter");
    assert!(f.open_now(), "there is nothing to choose");
    f.key("down");
    f.key("escape");
    assert!(!f.open_now());
    assert!(f.picked.borrow().is_empty());
    assert_eq!(f.focused().as_deref(), Some("below"));
}

#[test]
fn the_list_follows_the_highlight_and_takes_clicks() {
    let mut f = fixture();
    f.open();
    let bounds = |f: &Fx, name: &str| f.h.app.visual_bounds(find(&f.h, name)).unwrap();
    let list = bounds(&f, "pick-list");
    f.key("pagedown");
    f.key("pagedown");
    f.key("down");
    // item19 is highlighted and inside the list.
    let row = bounds(&f, "pick:item19");
    assert!(
        row.y >= list.y - 1.0 && row.bottom() <= list.bottom() + 1.0,
        "{row:?} {list:?}"
    );
    f.key("pageup");
    f.key("pageup");
    f.key("pageup");
    assert!((bounds(&f, "pick:item0").y - list.y).abs() < 1.0);
    click(&mut f.h, "pick:item3");
    f.h.run_until_idle(300);
    assert_eq!(*f.picked.borrow(), [3]);
    assert!(!f.open_now());
}

#[test]
fn in_a_launcher_a_click_selects_and_a_double_click_chooses() {
    let mut f = fixture();
    f.float_at(0.1);
    f.open();
    let at = |f: &Fx, name: &str| f.h.app.visual_bounds(find(&f.h, name)).unwrap().center();
    // The pointer over a row changes nothing.
    let three = at(&f, "pick:item3");
    f.h.pointer_move(1.0, 1.0);
    f.h.run_until_idle(300);
    let before = scene(&f.h);
    f.h.pointer_move(three.x, three.y);
    f.h.run_until_idle(300);
    assert_eq!(scene(&f.h), before, "no hover look");
    // A click selects; the keyboard stays in the query, and Enter chooses.
    f.h.click(three.x, three.y);
    f.h.advance(Duration::from_millis(600));
    assert!(f.open_now() && f.picked.borrow().is_empty());
    assert_eq!(f.focused().as_deref(), Some("pick-query"));
    // A slow second click, and a quick one on another row, are not a double.
    f.h.click(three.x, three.y);
    let two = at(&f, "pick:item2");
    f.h.click(two.x, two.y);
    f.h.advance(Duration::from_millis(600));
    assert!(f.open_now() && f.picked.borrow().is_empty());
    f.key("down");
    f.key("enter");
    assert_eq!(*f.picked.borrow(), [3], "from the clicked row");
    // A double click chooses.
    f.open();
    f.h.click(two.x, two.y);
    f.h.advance(Duration::from_millis(120));
    f.h.click(two.x, two.y);
    f.h.run_until_idle(300);
    assert_eq!(*f.picked.borrow(), [3, 2]);
    assert!(!f.open_now());
}

#[test]
fn it_looks_like_this() {
    let mut f = fixture();
    f.open();
    f.type_text("item1");
    f.key("down");
    assert_golden(&golden_dir(), "picker", &scene(&f.h));
}

#[test]
fn the_floating_launcher_looks_like_this() {
    let mut f = fixture();
    f.float_at(0.1);
    f.picker.set_rows(&mut f.h.app, 9);
    f.open();
    f.type_text("item1");
    f.key("down");
    assert_golden(&golden_dir(), "picker-floating", &scene(&f.h));
}

#[test]
fn the_source_is_asked_at_every_query_and_every_opening() {
    let asked = Rc::new(RefCell::new(Vec::new()));
    let picked = Rc::new(RefCell::new(Vec::new()));
    let (queries, chosen) = (asked.clone(), picked.clone());
    let mut out = None;
    let (mut h, _) = host_sized(Size::new(640.0, 520.0), |app, env| {
        // Offers back what was typed.
        let source = move |query: &str| {
            queries.borrow_mut().push(query.to_owned());
            if query.is_empty() {
                Vec::new()
            } else {
                vec![PickerItem::new(query.to_owned(), "as typed")]
            }
        };
        let picker = Picker::new(app, env, "echo", "Echo", source, move |item, _| {
            chosen.borrow_mut().push(item.label.to_string());
        });
        picker.set_hints(app, "Say something", "Nothing said");
        out = Some(picker);
        Box::new(|_| div().w_full().h_full())
    });
    let picker = out.unwrap();
    picker.open(&mut h.app);
    h.run_until_idle(300);
    assert!(scene(&h).contains("Nothing said"));
    assert!(scene(&h).contains("Say something"));
    h.type_text("a/b");
    h.run_until_idle(300);
    h.key("enter");
    h.run_until_idle(300);
    assert_eq!(*picked.borrow(), ["a/b"]);
    picker.open(&mut h.app);
    h.run_until_idle(300);
    assert_eq!(*asked.borrow(), ["", "a/b", ""]);
}

#[test]
fn a_floating_picker_shows_its_rows_and_note() {
    let mut f = fixture();
    f.float_at(0.1);
    f.picker.set_rows(&mut f.h.app, 4);
    f.picker.set_note(&mut f.h.app, "A note under the list");
    f.open();
    // No title drawn; the panel is 60 px from the top.
    assert!(!f.shows("dialog-title"));
    let panel = f.h.app.visual_bounds(find(&f.h, "dialog")).unwrap();
    assert!((panel.y - 60.0).abs() < 1.0, "{panel:?}");
    assert!(scene(&f.h).contains("A note under the list"));
    // Four rows show; page down moves four.
    let bounds = |name: &str| f.h.app.visual_bounds(find(&f.h, name)).unwrap();
    let (list, last) = (bounds("pick-list"), bounds("pick:item3"));
    assert!((list.bottom() - last.bottom()).abs() < 1.0, "{list:?}");
    // The rows keep clear of the panel's edges, alike on both sides.
    let (left, right) = (last.x - panel.x, panel.right() - last.right());
    assert!(left > 0.0 && (left - right).abs() < 1.0, "{left} {right}");
    f.key("pagedown");
    f.key("enter");
    assert_eq!(*f.picked.borrow(), [4]);
    // No note: none is drawn.
    f.picker.set_note(&mut f.h.app, "");
    f.open();
    assert!(!scene(&f.h).contains("A note under the list"));
}

#[test]
fn a_changed_style_reaches_an_open_picker() {
    fn change(c: &mut Components) {
        c.picker.row_height = 60.0;
        c.picker.row_gap = 9.0;
        c.picker.icon_size = 32.0;
        c.picker.search.height = 80.0;
        c.picker.search.text_size = 20.0;
        c.picker.search.icon_size = 40.0;
        c.launcher.width = 500.0;
        c.launcher.radius = 30.0;
        c.launcher.pad_x = 20.0;
        c.launcher.rows = 3;
        c.launcher.top = 0.05;
        c.launcher.dim = 0.8;
    }
    let shown = |before: bool| {
        let mut f = fixture();
        f.float_at(0.1);
        if before {
            f.style(change);
        }
        f.open();
        if !before {
            f.style(change);
        }
        f.type_text("item1");
        scene(&f.h)
    };
    assert_eq!(shown(false), shown(true));
}

#[test]
fn the_search_icon_starts_at_the_panels_padding() {
    let mut f = fixture();
    f.float_at(0.1);
    f.open();
    let bounds = |f: &Fx, name: &str| f.h.app.visual_bounds(find(&f.h, name)).unwrap();
    let query = |f: &Fx| bounds(f, "pick-query").x - bounds(f, "dialog").x;
    // The panel's padding, the icon and the gap, with nothing between them
    // (and the panel's border, at most).
    assert!((query(&f) - (15.0 + 32.0 + 6.0)).abs() <= 1.0);
    f.style(|c| c.picker.search.pad_x = 10.0);
    assert!((query(&f) - (15.0 + 10.0 + 32.0 + 6.0)).abs() <= 1.0);
}

#[test]
fn dim_sets_how_dark_the_screen_behind_gets() {
    let mut f = fixture();
    f.float_at(0.1);
    f.open();
    let scrim = |f: &Fx| {
        let scene = scene(&f.h);
        let line = scene.lines().find(|l| l.contains("dialog-scrim"));
        line.map(str::to_owned)
    };
    // By default the screen behind stays as it is: nothing is drawn.
    assert_eq!(scrim(&f), None);
    f.style(|c| c.launcher.dim = 0.2);
    let dimmed = scrim(&f).unwrap();
    assert!(dimmed.contains("/ 0.2)"), "{dimmed}");
}

/// Whatever closes it says so once, before what was chosen is given.
#[test]
fn it_says_when_it_closed() {
    let mut f = fixture();
    let closed = Rc::new(RefCell::new(Vec::new()));
    let (log, picked, picker) = (closed.clone(), f.picked.clone(), f.picker);
    picker.on_close(&mut f.h.app, move |app| {
        assert!(!picker.is_open(app));
        log.borrow_mut().push(picked.borrow().len());
    });
    picker.close(&mut f.h.app);
    assert!(closed.borrow().is_empty(), "it was not open");
    f.open();
    f.key("escape");
    f.open();
    f.h.click(4.0, 4.0);
    f.h.run_until_idle(300);
    f.open();
    f.key("enter");
    assert_eq!(*closed.borrow(), [0, 0, 0]);
    assert_eq!(*f.picked.borrow(), [0]);
    f.open();
    picker.close(&mut f.h.app);
    picker.close(&mut f.h.app);
    assert_eq!(closed.borrow().len(), 4);
}
