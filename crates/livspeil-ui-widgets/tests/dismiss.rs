// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: MPL-2.0

//! Who has the keyboard around what opens over the content: menus, lists,
//! dialogs and toasts.

mod common;

use common::host_sized;
use livspeil_ui_core::{ElementId, Phase, TestHost, View, div};
use livspeil_ui_layout::{Point, Rect, Size};
use livspeil_ui_widgets::{
    Dialog, Env, Menu, MenuAnchor, MenuItem, Toast, Toasts, open_menu, open_menu_on_rest,
};
use std::cell::RefCell;
use std::rc::Rc;

struct Fx {
    h: TestHost,
    env: Env,
    /// The keys that reached the content.
    keys: Rc<RefCell<Vec<String>>>,
    dialog: View<Dialog>,
}

/// A window that is a field "work", which has the keyboard, with a dialog that
/// a press beside it closes, or not (`closes`).
fn fixture(closes: bool) -> Fx {
    let keys: Rc<RefCell<Vec<String>>> = Rc::default();
    let log = keys.clone();
    let mut out = None;
    let (mut h, env) =
        host_sized(Size::new(600.0, 400.0), |app, env| {
            out = Some(app.new_view(Dialog::new(env, "Question").dismiss_on_scrim(closes)));
            Box::new(move |_| {
                let log = log.clone();
                div().name("work").w_full().h_full().focusable().on_key(
                    Phase::Bubble,
                    move |ev, _| {
                        if ev.pressed {
                            log.borrow_mut().push(format!("{:?}", ev.key));
                        }
                    },
                )
            })
        });
    h.run_until_idle(100);
    let work = h.app.find("work").unwrap();
    env.focus(&mut h.app, work);
    Fx {
        h,
        env,
        keys,
        dialog: out.unwrap(),
    }
}

fn menu() -> Menu {
    Menu::new()
        .item(MenuItem::new("Fill"))
        .submenu("More", Menu::new().item(MenuItem::new("Centre")))
}

fn at() -> MenuAnchor {
    MenuAnchor::Below(Rect::new(20.0, 20.0, 40.0, 20.0))
}

impl Fx {
    fn work(&self) -> Option<ElementId> {
        self.h.app.find("work")
    }

    fn menu_open(&self) -> bool {
        self.env
            .menus()
            .is_some_and(|menu| menu.read(&self.h.app).is_open())
    }

    fn center(&self, name: &str) -> Point {
        let id = self.h.app.find(name).unwrap_or_else(|| panic!("{name}"));
        self.h.app.visual_bounds(id).expect("laid out").center()
    }

    fn click(&mut self, at: Point) {
        self.h.click(at.x, at.y);
        self.h.run_until_idle(300);
    }

    fn key(&mut self, key: &str) {
        self.h.key(key);
        self.h.run_until_idle(300);
    }
}

#[test]
fn a_menu_opened_by_a_resting_pointer_leaves_the_keyboard() {
    let mut f = fixture(true);
    let rest = |f: &mut Fx| {
        open_menu_on_rest(&f.env, &mut f.h.app, menu(), at());
        f.h.run_until_idle(100);
        assert!(f.menu_open());
        assert_eq!(f.h.app.focused(), f.work());
    };
    rest(&mut f);
    f.key("x");
    assert!(!f.menu_open());
    rest(&mut f);
    f.key("escape");
    assert!(!f.menu_open());
    assert_eq!(*f.keys.borrow(), ["Char('x')"], "Escape was the menu's");
    // Used, it is a menu like any other.
    rest(&mut f);
    let more = f.center("menuitem:More");
    f.click(more);
    f.key("down");
    assert!(f.menu_open());
    f.key("escape");
    f.key("escape");
    assert!(!f.menu_open());
    assert_eq!(f.h.app.focused(), f.work());
    assert_eq!(f.keys.borrow().len(), 1, "{:?}", f.keys.borrow());
    // One that is used keeps the keyboard when another opens by itself.
    open_menu(&f.env, &mut f.h.app, menu(), at());
    open_menu_on_rest(&f.env, &mut f.h.app, menu(), at());
    f.key("down");
    assert!(f.menu_open());
    f.key("escape");
    assert_eq!(f.h.app.focused(), f.work());
}

#[test]
fn a_press_beside_a_menu_gives_the_keyboard_back() {
    let mut f = fixture(true);
    open_menu(&f.env, &mut f.h.app, menu(), at());
    f.h.run_until_idle(100);
    assert_ne!(f.h.app.focused(), f.work());
    // At once, while the menu still fades.
    f.h.click(500.0, 300.0);
    assert_eq!(f.h.app.focused(), f.work());
}

#[test]
fn what_a_press_beside_it_closes_can_be_dismissed() {
    let mut f = fixture(true);
    Dialog::open(f.dialog, &mut f.h.app, None);
    f.h.run_until_idle(100);
    open_menu(&f.env, &mut f.h.app, menu(), at());
    f.h.run_until_idle(100);
    f.env.dismiss_popups(&mut f.h.app);
    assert!(!f.menu_open() && !f.dialog.read(&f.h.app).is_open());
    assert_eq!(f.h.app.focused(), f.work(), "back through both");
    // Nothing is open: nothing changes.
    f.h.run_until_idle(300);
    f.env.dismiss_popups(&mut f.h.app);
    assert_eq!(f.h.app.focused(), f.work());
    // A dialog that needs an answer waits for it.
    let mut f = fixture(false);
    Dialog::open(f.dialog, &mut f.h.app, None);
    f.h.run_until_idle(100);
    f.env.dismiss_popups(&mut f.h.app);
    assert!(f.dialog.read(&f.h.app).is_open());
}

#[test]
fn a_toast_is_pressed_without_taking_the_keyboard() {
    let mut f = fixture(true);
    let toasts = Toasts::new(&f.env, &mut f.h.app);
    let toast = Toast::new("Saved").action("Undo", |_| {});
    let id = Toasts::show(toasts, &mut f.h.app, toast);
    for _ in 0..30 {
        f.h.step();
    }
    let words = f.center("toast");
    f.h.click(words.x - 60.0, words.y);
    assert_eq!(f.h.app.focused(), f.work());
    let undo = f.center(&format!("toast-action:{id}"));
    f.h.click(undo.x, undo.y);
    assert_eq!(f.h.app.focused(), f.work());
    let id = Toasts::show(toasts, &mut f.h.app, Toast::new("Saved again"));
    for _ in 0..90 {
        f.h.step();
    }
    let close = f.center(&format!("toast-close:{id}"));
    f.h.click(close.x, close.y);
    assert_eq!(f.h.app.focused(), f.work());
    f.h.run_until_idle(300);
    assert!(f.h.app.find("toast").is_none());
    assert_eq!(f.h.app.focused(), f.work());
}

/// What had the keyboard may be gone when a menu closes: then keys go where
/// they go when nothing has it, and not to nobody.
#[test]
fn a_menu_closed_after_its_field_went_leaves_keys_a_home() {
    let keys = Rc::new(RefCell::new(0));
    let shown = Rc::new(std::cell::Cell::new(true));
    let (heard, field) = (keys.clone(), shown.clone());
    let mut view = None;
    let (mut h, env) = host_sized(Size::new(600.0, 400.0), |app, _| {
        let there = app.new_model(());
        view = Some(there);
        Box::new(move |cx| {
            let () = *there.read(cx);
            let heard = heard.clone();
            let home = div()
                .name("home")
                .w_full()
                .h_full()
                .focus_home()
                .on_key(Phase::Bubble, move |ev, _| {
                    *heard.borrow_mut() += u32::from(ev.pressed)
                });
            let name = div().name("field").size(80.0, 20.0).focusable();
            if field.get() { home.child(name) } else { home }
        })
    });
    h.run_until_idle(100);
    let name = h.app.find("field").unwrap();
    env.focus(&mut h.app, name);
    open_menu(&env, &mut h.app, menu(), at());
    h.run_until_idle(100);
    shown.set(false);
    h.app.notify(view.unwrap().id());
    h.run_until_idle(100);
    assert!(h.app.find("field").is_none());
    h.key("escape");
    h.run_until_idle(100);
    h.key("a");
    assert_eq!(*keys.borrow(), 1);
}
