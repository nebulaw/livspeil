// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: MPL-2.0

//! SearchList: long lists build only the rows in view, and long labels are
//! cut rather than run out of their row (A139).

mod common;

use std::cell::Cell;
use std::rc::Rc;

use common::{find, host_sized, scene};
use livspeil_ui_core::{TestHost, div};
use livspeil_ui_layout::Size;
use livspeil_ui_widgets::{ListLook, PickerItem, SearchList, searching};

/// The width of a pop-up menu in Settings.
const MENU: f32 = 184.0;

/// A `ListLook::Menu` search list `MENU` wide and 340 high over `items`,
/// with the keyboard in its query.
fn menu(items: Vec<PickerItem>) -> TestHost {
    let made: Rc<Cell<Option<SearchList>>> = Rc::default();
    let shown = Rc::clone(&made);
    let (mut h, env) = host_sized(Size::new(400.0, 400.0), |app, env| {
        let owner = app.new_model(()).id();
        let list = SearchList::new(app, env, owner, "font", searching(items), |_, _| {});
        list.set_look(app, ListLook::Menu);
        list.set_height(app, Some(340.0));
        list.reset(app, "");
        made.set(Some(list));
        Box::new(move |_| {
            div()
                .w(MENU)
                .h(340.0)
                .children(shown.get().map(SearchList::element))
        })
    });
    h.run_until_idle(300);
    let list = made.get().expect("made");
    let query = h.app.find(&list.query_name(&h.app)).expect("a query field");
    env.focus(&mut h.app, query);
    h.run_until_idle(300);
    h
}

fn families(n: usize) -> Vec<PickerItem> {
    (0..n)
        .map(|i| {
            let name = format!("Family {i:03}");
            PickerItem::new(name.clone(), "").in_family(name)
        })
        .collect()
}

#[test]
fn a_long_list_builds_only_the_rows_in_view() {
    let mut h = menu(families(469));
    let built = |h: &TestHost| {
        (0..469)
            .filter(|i| h.app.find(&format!("font:Family {i:03}")).is_some())
            .count()
    };
    let first = built(&h);
    assert!((1..20).contains(&first), "{first} rows built");
    // The keys move the highlight down the list; the rows come with it.
    for _ in 0..60 {
        h.key("pagedown");
    }
    h.run_until_idle(300);
    let last = find(&h, "font:Family 468");
    let list = h.app.visual_bounds(find(&h, "font-list")).unwrap();
    let row = h.app.visual_bounds(last).unwrap();
    assert!(
        row.y >= list.y - 1.0 && row.bottom() <= list.bottom() + 1.0,
        "{row:?} in {list:?}"
    );
    assert!(built(&h) < 20, "still only the rows in view");
    assert!(h.app.find("font:Family 000").is_none());
}

#[test]
fn a_long_label_is_cut_in_its_row_and_named_whole() {
    let long = "A Family Whose Name Is Far Longer Than Any Menu Is Wide";
    let h = menu(vec![PickerItem::new(long, "").in_family(long)]);
    let row = find(&h, &format!("font:{long}"));
    let label = h.app.bounds(row.child("words").child("label")).unwrap();
    let inside = h.app.bounds(row).unwrap();
    assert!(
        label.right() <= inside.right() + 0.5,
        "{label:?} inside {inside:?}"
    );
    let drawn = scene(&h);
    assert!(
        drawn
            .lines()
            .any(|l| l.contains("text label") && l.contains(long) && l.contains("truncate")),
        "cut with an ellipsis when painted:\n{drawn}"
    );
    let node = h.app.semantic_node(row).expect("an option");
    assert_eq!(node.label(), Some(long), "named whole");
}
