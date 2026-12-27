// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: MPL-2.0

//! Menus that are filled or change while they are open, as another program's
//! menus do.

mod common;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use common::{center, find, host_sized, scene, wait};
use livspeil_ui_core::{App, Element, TestHost, View, div};
use livspeil_ui_layout::{Point, Size};
use livspeil_ui_widgets::{
    Env, Menu, MenuAnchor, MenuBar, MenuItem, MenuPopup, open_menu, open_menu_on_rest,
};

/// What was opened (`+7`) and closed (`-7`), and what was chosen.
type Log = Rc<RefCell<Vec<String>>>;

struct Fx {
    h: TestHost,
    env: Env,
    bar: View<MenuBar>,
    log: Log,
}

fn fixture() -> Fx {
    let log = Log::default();
    let mut out = None;
    let (mut h, env) = host_sized(Size::new(600.0, 300.0), |app, env| {
        let bar = app.new_view(MenuBar::new(env));
        env.set_menubar(bar);
        out = Some(bar);
        Box::new(move |_| {
            let area = div().name("area").size(600.0, 200.0).focusable();
            div().flex_col().child(Element::view(&bar)).child(area)
        })
    });
    let area = find(&h, "area");
    h.app.focus(area);
    Fx {
        h,
        env,
        bar: out.unwrap(),
        log,
    }
}

impl Fx {
    /// A menu that is called `id`, with `items`.
    fn menu(&self, id: u64, items: &[&str]) -> Menu {
        let log = Rc::clone(&self.log);
        let menu = Menu::new().on_show(id, move |_, shown| {
            let sign = if shown { '+' } else { '-' };
            log.borrow_mut().push(format!("{sign}{id}"));
        });
        items.iter().fold(menu, |menu, name| {
            let (log, chosen) = (Rc::clone(&self.log), (*name).to_owned());
            let choose = move |_: &mut App| log.borrow_mut().push(chosen.clone());
            menu.item(MenuItem::new(*name).on_select(choose))
        })
    }

    fn set(&mut self, menus: Vec<(&str, Menu)>) {
        let menus = menus.into_iter().map(|(t, m)| (t.into(), m)).collect();
        MenuBar::set_menus(self.bar, &mut self.h.app, menus);
        self.h.run_until_idle(100);
    }

    fn press(&mut self, title: &str) {
        let at = center(&self.h, &format!("menubar:{title}"));
        self.h.click(at.x, at.y);
        self.h.run_until_idle(100);
    }

    fn key(&mut self, key: &str) {
        self.h.key(key);
        self.h.run_until_idle(100);
    }

    fn popup(&self) -> &MenuPopup {
        self.env.menus().expect("one was opened").read(&self.h.app)
    }

    fn log(&self) -> Vec<String> {
        std::mem::take(&mut self.log.borrow_mut())
    }
}

/// Opened before it has anything in it, a menu is not seen; it is there as
/// soon as it is filled, and a key that opened it has its first item.
#[test]
fn a_menu_is_filled_while_it_is_open() {
    let mut f = fixture();
    let empty = f.menu(1, &[]);
    f.set(vec![("File", empty)]);
    let before = scene(&f.h);
    f.press("File");
    assert!(f.popup().is_open());
    assert_eq!(f.log(), ["+1"]);
    assert!(f.h.app.find("menu-level-0").is_none(), "an empty box");
    assert_ne!(scene(&f.h), before, "its title is lit");

    let full = f.menu(1, &["New", "Open"]);
    f.set(vec![("File", full)]);
    let bounds = |name| f.h.app.visual_bounds(find(&f.h, name)).unwrap();
    let (title, menu) = (bounds("menubar:File"), bounds("menu-level-0"));
    assert_eq!(menu.y, title.bottom(), "below its title");
    assert_eq!(f.popup().highlighted(), [None]);
    assert_eq!(f.log(), [""; 0], "it is the same menu");
    let open = center(&f.h, "menuitem:Open");
    f.h.click(open.x, open.y);
    f.h.run_until_idle(100);
    assert_eq!(f.log(), ["-1", "Open"]);

    let empty = f.menu(1, &[]);
    f.set(vec![("File", empty)]);
    f.key("f10");
    f.key("down");
    let full = f.menu(1, &["New", "Open"]);
    f.set(vec![("File", full)]);
    assert_eq!(f.popup().highlighted(), [Some(0)]);
}

/// Your place is kept by the words of the item, wherever it is now; a submenu
/// stays open beside its item, and goes with it.
#[test]
fn a_menu_changes_under_the_pointer() {
    let mut f = fixture();
    let sub = |f: &Fx, items| f.menu(2, items);
    let menu = f.menu(1, &["New"]).submenu("Recent", sub(&f, &["a", "b"]));
    f.set(vec![("File", menu)]);
    f.key("f10");
    for key in ["down", "down", "right", "down"] {
        f.key(key);
    }
    assert_eq!(f.popup().highlighted(), [Some(1), Some(1)]);
    let was = f.popup().rects()[1];
    assert_eq!(f.log(), ["+1", "+2"]);

    // Something new above both.
    let menu = f
        .menu(1, &["New", "Open"])
        .submenu("Recent", sub(&f, &["c", "a", "b"]));
    f.set(vec![("File", menu)]);
    assert_eq!(f.popup().highlighted(), [Some(2), Some(2)]);
    assert!(f.popup().rects()[1].y > was.y, "it moved with its item");
    assert_eq!(f.log(), [""; 0]);

    // The item goes.
    let menu = f.menu(1, &["New", "Open"]);
    f.set(vec![("File", menu)]);
    assert_eq!(f.popup().highlighted(), [None]);
    assert_eq!(f.log(), ["-2"]);
}

/// The same words for another menu (its program made it anew): the one that
/// was open is closed and the new one is opened, so that it gets filled.
#[test]
fn a_menu_made_anew_is_opened_anew() {
    let mut f = fixture();
    let menu = f.menu(1, &["New"]);
    f.set(vec![("File", menu)]);
    f.press("File");
    let menu = f.menu(9, &[]);
    f.set(vec![("File", menu)]);
    assert_eq!(f.log(), ["+1", "-1", "+9"]);
    assert!(f.popup().is_open());
}

/// The open menu follows its title, and closes when that goes.
#[test]
fn the_open_menu_is_its_titles() {
    let mut f = fixture();
    let (file, edit) = (f.menu(1, &["New"]), f.menu(2, &["Copy"]));
    f.set(vec![("File", file.clone()), ("Edit", edit.clone())]);
    f.press("Edit");
    f.set(vec![("Edit", edit), ("File", file.clone())]);
    assert_eq!(f.bar.read(&f.h.app).open_menu(), Some(0));
    let title = f.h.app.visual_bounds(find(&f.h, "menubar:Edit")).unwrap();
    assert_eq!(f.popup().rects()[0].x, title.x, "it went with its title");
    assert_eq!(f.log(), ["+2"]);
    f.set(vec![("File", file)]);
    assert!(!f.popup().is_open());
    assert_eq!(f.bar.read(&f.h.app).open_menu(), None);
    assert_eq!(f.log(), ["-2"]);
}

/// Every way a menu is left says so once, the deepest first.
#[test]
fn a_menu_that_is_left_says_so() {
    let mut f = fixture();
    let menu = f.menu(1, &["New"]).submenu("Recent", f.menu(2, &["a"]));
    let edit = f.menu(3, &["Copy"]);
    f.set(vec![("File", menu), ("Edit", edit)]);
    f.press("File");
    let at = center(&f.h, "menuitem:Recent");
    f.h.pointer_move(at.x, at.y);
    wait(&mut f.h, 300);
    assert_eq!(f.log(), ["+1", "+2"], "by resting on it");
    let at = center(&f.h, "menuitem:New");
    f.h.pointer_move(at.x, at.y);
    wait(&mut f.h, 300);
    assert_eq!(f.log(), ["-2"], "by resting on another");
    let at = center(&f.h, "menuitem:Recent");
    f.h.click(at.x, at.y);
    f.h.run_until_idle(100);
    f.key("escape");
    assert_eq!(f.log(), ["+2", "-2"]);
    f.key("right");
    f.key("left");
    assert_eq!(f.log(), ["+2", "-2"]);
    f.key("right");
    let at = center(&f.h, "menubar:Edit");
    f.h.pointer_move(at.x, at.y);
    f.h.run_until_idle(100);
    assert_eq!(f.log(), ["+2", "-2", "-1", "+3"], "to the next title");
    f.h.click(500.0, 250.0);
    f.h.run_until_idle(100);
    assert_eq!(f.log(), ["-3"]);
}

/// The menu changes while the pointer rests on an item whose menu was left
/// with Escape just before: what the pointer waited for is over.
#[test]
fn a_menu_changes_after_escape_from_a_submenu() {
    let mut f = fixture();
    let set = |f: &mut Fx, last: &str| {
        let deep = f.menu(3, &["x"]);
        let sub = f.menu(2, &["a"]).submenu("Deeper", deep);
        let menu = f.menu(1, &["New", last]).submenu("Recent", sub);
        f.set(vec![("File", menu)]);
    };
    set(&mut f, "Open");
    f.press("File");
    let at = center(&f.h, "menuitem:Recent");
    f.h.click(at.x, at.y);
    f.h.run_until_idle(100);
    let at = center(&f.h, "menuitem:Deeper");
    f.h.pointer_move(at.x, at.y);
    f.h.key("escape");
    set(&mut f, "Close");
    assert_eq!(f.popup().depth(), 1);
    wait(&mut f.h, 300);
    assert_eq!(f.popup().depth(), 1, "nothing opens by itself");
}

/// Something comes in above the pointer between the press and the release: it
/// is not what was pressed, and is not chosen.
#[test]
fn what_moves_under_the_pointer_is_not_chosen() {
    let mut f = fixture();
    let set = |f: &mut Fx, items: &[&str]| {
        let menu = f.menu(1, items);
        f.set(vec![("Edit", menu)]);
    };
    set(&mut f, &["Copy", "Paste"]);
    // A click.
    f.press("Edit");
    let at = center(&f.h, "menuitem:Copy");
    f.h.pointer_move(at.x, at.y);
    f.h.pointer_down(at.x, at.y);
    set(&mut f, &["Delete All", "Copy", "Paste"]);
    f.h.pointer_up(at.x, at.y);
    f.h.run_until_idle(100);
    assert_eq!(f.log(), ["+1"]);
    f.key("escape");
    // A press on the title, let go on an item.
    set(&mut f, &["Copy", "Paste"]);
    let title = center(&f.h, "menubar:Edit");
    f.h.pointer_down(title.x, title.y);
    f.h.run_until_idle(100);
    let at = center(&f.h, "menuitem:Copy");
    f.h.pointer_move(at.x, at.y);
    set(&mut f, &["Delete All", "Copy", "Paste"]);
    f.h.pointer_up(at.x, at.y);
    f.h.run_until_idle(100);
    assert_eq!(f.log(), ["-1", "+1"]);
    // Pressed anew, it is.
    f.h.click(at.x, at.y);
    f.h.run_until_idle(100);
    assert_eq!(f.log(), ["-1", "Delete All"]);
}

/// Another menu opened over the bar's is left alone by what the bar has.
#[test]
fn another_menu_is_not_the_bars() {
    let mut f = fixture();
    let file = f.menu(1, &["New"]);
    f.set(vec![("File", file)]);
    f.press("File");
    let other = f.menu(2, &["Other"]);
    let env = f.env.clone();
    let at = MenuAnchor::Point(Point::new(300.0, 100.0));
    open_menu(&env, &mut f.h.app, other, at);
    f.h.run_until_idle(100);
    let file = f.menu(1, &["New", "Open"]);
    f.set(vec![("File", file)]);
    find(&f.h, "menuitem:Other");
}

/// Keys come back to what has them now while any menu is open, also one that
/// opened under a resting pointer and is pressed: whoever watches the focus is
/// never told otherwise on the way.
#[test]
fn keys_return_from_a_menu_however_it_opened() {
    let mut f = fixture();
    let area = find(&f.h, "area");
    let owner = f.h.app.new_model(());
    let away = Rc::new(Cell::new(0));
    let (env, times) = (f.env.clone(), Rc::clone(&away));
    f.h.app.observe_focus(owner.id(), move |app| {
        if !env.keys_return_to(app, area) {
            times.set(times.get() + 1);
        }
    });
    let env = f.env.clone();
    let at = MenuAnchor::Point(Point::new(300.0, 100.0));
    for open in [open_menu, open_menu_on_rest] {
        let menu = f.menu(1, &[]).submenu("More", f.menu(2, &["a"]));
        open(&env, &mut f.h.app, menu, at);
        f.h.run_until_idle(100);
        let more = center(&f.h, "menuitem:More");
        f.h.click(more.x, more.y);
        f.h.run_until_idle(100);
        assert!(!f.h.app.keys_reach(area), "the menu has them");
        f.key("escape");
        f.key("escape");
        assert!(f.h.app.keys_reach(area));
    }
    assert_eq!(away.get(), 0);
}
