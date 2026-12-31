// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: MPL-2.0

//! The Settings app's controls (A129) driven headlessly: the slider's
//! ticks, ends and logarithmic scale, the stepper, the swatches, the key
//! recorder and the navigation list.

mod common;

use common::{click, find, host};
use livspeil_ui_core::{Element, Keystroke, Model, Role, TestHost, View, div};
use livspeil_ui_theme::Color;
use livspeil_ui_widgets::{
    KeyRecorder, MODIFIER_PROMPT, NO_SHORTCUT, NavGroup, NavItem, NavList, RECORDING_PROMPT,
    Recording, Slider, Stepper, Swatch, Swatches,
};

fn key(h: &mut TestHost, k: &str) {
    h.key(k);
    h.run_until_idle(100);
}

fn near(a: f32, b: f32) -> bool {
    (a - b).abs() < 1e-3
}

// ---- slider ----------------------------------------------------------

#[test]
fn a_logarithmic_slider_lies_by_ratio_and_its_keys_always_move() {
    let mut app = livspeil_ui_core::App::new();
    let value = app.new_model(1.0_f32);
    let s = Slider::new(value, 0.1, 10.0, 0.05).logarithmic();
    // 1 is the middle of 0.1 to 10 by ratio.
    assert!(near(s.fraction(1.0), 0.5), "{}", s.fraction(1.0));
    assert!(near(s.value_at_fraction(0.5), 1.0));
    assert!(near(s.value_at_fraction(0.0), 0.1) && near(s.value_at_fraction(1.0), 10.0));
    for f in [0.1, 0.33, 0.9] {
        assert!(near(s.fraction(s.value_at_fraction(f)), f), "{f}");
    }
    // A key is a hundredth of the track, and at least one step.
    assert!(s.stepped(1.0, 1.0) > 1.0);
    assert!(near(s.stepped(0.1, 1.0), 0.15), "{}", s.stepped(0.1, 1.0));
    assert!(near(s.stepped(10.0, 1.0), 10.0), "clamped");
    assert!(s.stepped(5.0, 10.0) > s.stepped(5.0, 1.0));
    // A range that cannot be by ratio is linear.
    let linear = Slider::new(value, 0.0, 10.0, 1.0).logarithmic();
    assert!(near(linear.fraction(5.0), 0.5));
    assert!(near(linear.stepped(5.0, 1.0), 6.0));
}

#[test]
fn a_slider_marks_its_ticks_labels_its_ends_and_formats_its_value() {
    let mut model = None;
    let (mut h, _) = host(|app, _| {
        let value = app.new_model(1.0_f32);
        let slider = app.new_view(
            Slider::new(value, 0.1, 10.0, 0.05)
                .logarithmic()
                .label("Speed")
                .ticks([0.1, 1.0, 10.0, 20.0])
                .ends("Slow", "Fast")
                .format_with(|v| format!("{v:.2}x"))
                .show_value(),
        );
        model = Some(value);
        Box::new(move |_| div().p(16.0).child(Element::view(&slider)))
    });
    let value: Model<f32> = model.unwrap();
    let tree = h.app.dump_tree();
    assert_eq!(tree.matches("tick-").count(), 3, "20 is outside: {tree}");
    assert!(
        tree.contains("\"Slow\"") && tree.contains("\"Fast\""),
        "{tree}"
    );
    assert!(tree.contains("\"1.00x\""), "{tree}");
    let s = find(&h, "slider");
    let node = h.app.semantic_node(s).unwrap();
    assert_eq!(node.role(), Some(Role::Slider));
    // The middle tick is where the thumb's centre is at 1.
    let track = h.app.bounds(s).unwrap();
    let thumb = h
        .app
        .children_of(s)
        .into_iter()
        .find(|c| h.app.label(*c).as_deref() == Some("thumb"))
        .unwrap();
    let tick = h
        .app
        .children_of(s)
        .into_iter()
        .find(|c| h.app.label(*c).as_deref() == Some("tick-1"))
        .unwrap();
    let centre = track.x + h.app.translation(thumb).unwrap().x + 8.0;
    let at = h.app.bounds(tick).unwrap().center().x;
    assert!((centre - at).abs() <= 1.0, "{centre} {at}");
    // Under the track, the ends.
    let ends = h.app.bounds(find(&h, "slider-ends")).unwrap();
    assert!(ends.y >= track.y + track.height);
    h.app.focus(s);
    key(&mut h, "end");
    assert!(near(*value.read(&h.app), 10.0));
    assert!(h.app.dump_tree().contains("\"10.00x\""));
}

// ---- stepper ---------------------------------------------------------

fn stepper_host(start: f64) -> (TestHost, Model<f64>) {
    let mut model = None;
    let (h, _) = host(|app, _| {
        let value = app.new_model(start);
        let stepper = app.new_view(Stepper::new(value, 1.0, 5.0, 1.0).label("Rows shown"));
        model = Some(value);
        Box::new(move |_| div().p(16.0).child(Element::view(&stepper)))
    });
    (h, model.unwrap())
}

#[test]
fn a_stepper_steps_within_its_bounds_by_buttons_and_keys() {
    let (mut h, value) = stepper_host(4.0);
    click(&mut h, "stepper-increase");
    assert_eq!(*value.read(&h.app), 5.0);
    click(&mut h, "stepper-increase");
    assert_eq!(*value.read(&h.app), 5.0, "at its maximum");
    click(&mut h, "stepper-decrease");
    assert_eq!(*value.read(&h.app), 4.0);
    let stepper = find(&h, "stepper");
    h.app.focus(stepper);
    key(&mut h, "down");
    key(&mut h, "left");
    assert_eq!(*value.read(&h.app), 2.0);
    key(&mut h, "home");
    assert_eq!(*value.read(&h.app), 1.0);
    key(&mut h, "down");
    assert_eq!(*value.read(&h.app), 1.0, "at its minimum");
    key(&mut h, "shift-up");
    assert_eq!(*value.read(&h.app), 5.0, "ten steps, held at the end");
    // A held key repeats.
    key(&mut h, "home");
    for _ in 0..3 {
        h.key_event(
            livspeil_ui_core::Key::Named(livspeil_ui_core::NamedKey::Up),
            livspeil_ui_core::Modifiers::NONE,
            true,
        );
    }
    h.run_until_idle(100);
    assert_eq!(*value.read(&h.app), 4.0);
    assert!(h.app.dump_tree().contains("\"4\""));
    let node = h.app.semantic_node(stepper).unwrap();
    assert_eq!(node.role(), Some(Role::SpinButton));
    assert_eq!(node.label(), Some("Rows shown"));
}

// ---- swatches --------------------------------------------------------

#[test]
fn swatches_choose_by_click_and_arrows_and_report_the_custom_press() {
    let mut models = None;
    let (mut h, _) = host(|app, _| {
        let chosen = app.new_model(Some(0_usize));
        let pressed = app.new_model(0_u32);
        models = Some((chosen, pressed));
        Box::new(move |cx| {
            let theme = cx.theme().clone();
            let swatches = [
                Swatch::new(Color::oklch(0.9, 0.0, 0.0, 1.0), "Neutral"),
                Swatch::new(Color::oklch(0.6, 0.15, 300.0, 1.0), "Your colour"),
            ];
            div().p(16.0).child(
                Swatches::new(swatches, *chosen.read(cx))
                    .label("Accent colour")
                    .on_select(move |i, cx| {
                        chosen.update(cx, |c, cx| {
                            *c = Some(i);
                            cx.notify();
                        });
                    })
                    .custom("Choose a colour", move |cx| {
                        pressed.update(cx, |n, cx| {
                            *n += 1;
                            cx.notify();
                        });
                    })
                    .render(&theme),
            )
        })
    });
    let (chosen, pressed): (Model<Option<usize>>, Model<u32>) = models.unwrap();
    let ring_of = |h: &TestHost, name: &str| {
        let swatch = find(h, name);
        h.app
            .children_of(swatch)
            .into_iter()
            .any(|c| h.app.label(c).as_deref() == Some("ring"))
    };
    assert!(ring_of(&h, "swatch:Neutral") && !ring_of(&h, "swatch:Your colour"));
    click(&mut h, "swatch:Your colour");
    assert_eq!(*chosen.read(&h.app), Some(1));
    assert!(ring_of(&h, "swatch:Your colour") && !ring_of(&h, "swatch:Neutral"));
    let group = find(&h, "swatch-group");
    h.app.focus(group);
    key(&mut h, "right");
    assert_eq!(*chosen.read(&h.app), Some(0), "wraps");
    key(&mut h, "left");
    assert_eq!(*chosen.read(&h.app), Some(1));
    click(&mut h, "swatch-custom");
    assert_eq!(*pressed.read(&h.app), 1);
    assert_eq!(
        *chosen.read(&h.app),
        Some(1),
        "the custom swatch chooses nothing"
    );
    assert_eq!(
        h.app.semantic_node(group).unwrap().role(),
        Some(Role::RadioGroup)
    );
}

// ---- key recorder ----------------------------------------------------

fn recorder_host(start: Option<&str>) -> (TestHost, Model<Option<Keystroke>>, View<KeyRecorder>) {
    let mut made = None;
    let (h, _) = host(|app, _| {
        let value = app.new_model(start.map(|k| Keystroke::parse(k).unwrap()));
        let recorder = app.new_view(KeyRecorder::new(value).label("Open the launcher"));
        made = Some((value, recorder));
        Box::new(move |_| {
            div()
                .p(16.0)
                .flex_col()
                .gap(8.0)
                .child(Element::view(&recorder))
                .child(div().name("elsewhere").size(40.0, 20.0).focusable())
        })
    });
    let (value, recorder) = made.unwrap();
    (h, value, recorder)
}

fn says(h: &TestHost, words: &str) -> bool {
    h.app.dump_tree().contains(&format!("\"{words}\""))
}

#[test]
fn a_key_recorder_records_the_next_key_with_a_modifier() {
    let (mut h, value, recorder) = recorder_host(Some("alt-space"));
    let shown = livspeil_ui_widgets::format_keystroke_as(
        &Keystroke::parse("alt-space").unwrap(),
        h.app.key_labels(),
    );
    assert!(says(&h, &shown), "{}", h.app.dump_tree());
    assert!(!h.app.keys_claimed());
    click(&mut h, "key-recorder");
    assert_eq!(recorder.read(&h.app).recording(), Recording::Listening);
    assert!(says(&h, RECORDING_PROMPT));
    assert!(h.app.keys_claimed(), "it claims every key while it records");
    // A modifier alone waits; a key without one asks for one.
    h.key_event(
        livspeil_ui_core::Key::Unnamed,
        livspeil_ui_core::Modifiers {
            cmd: true,
            ..livspeil_ui_core::Modifiers::NONE
        },
        true,
    );
    h.run_until_idle(100);
    assert!(says(&h, RECORDING_PROMPT));
    key(&mut h, "k");
    assert!(says(&h, MODIFIER_PROMPT));
    assert_eq!(
        *value.read(&h.app),
        Some(Keystroke::parse("alt-space").unwrap())
    );
    // Tab is a key like the others: it does not move the focus.
    key(&mut h, "tab");
    assert!(says(&h, MODIFIER_PROMPT));
    key(&mut h, "ctrl-shift-k");
    assert_eq!(
        *value.read(&h.app),
        Some(Keystroke::parse("ctrl-shift-k").unwrap())
    );
    assert_eq!(recorder.read(&h.app).recording(), Recording::Idle);
    assert!(!h.app.keys_claimed());
    // Space presses it again.
    key(&mut h, "space");
    assert!(recorder.read(&h.app).is_recording());
}

#[test]
fn escape_or_the_focus_leaving_stops_recording_and_keeps_the_shortcut() {
    let (mut h, value, recorder) = recorder_host(None);
    assert!(says(&h, NO_SHORTCUT));
    click(&mut h, "key-recorder");
    key(&mut h, "escape");
    assert_eq!(recorder.read(&h.app).recording(), Recording::Idle);
    assert_eq!(*value.read(&h.app), None);
    assert!(says(&h, NO_SHORTCUT));
    click(&mut h, "key-recorder");
    assert!(recorder.read(&h.app).is_recording());
    let elsewhere = find(&h, "elsewhere");
    h.app.focus(elsewhere);
    h.run_until_idle(100);
    assert!(!recorder.read(&h.app).is_recording(), "it lets go");
    key(&mut h, "cmd-k");
    assert_eq!(*value.read(&h.app), None);
    let node = h.app.semantic_node(find(&h, "key-recorder")).unwrap();
    assert_eq!(node.role(), Some(Role::Button));
    assert_eq!(node.label(), Some("Open the launcher"));
}

#[test]
fn s43_delete_or_backspace_while_recording_removes_the_shortcut() {
    for clear in ["backspace", "delete"] {
        let (mut h, value, recorder) = recorder_host(Some("alt-space"));
        click(&mut h, "key-recorder");
        key(&mut h, clear);
        assert_eq!(*value.read(&h.app), None, "{clear}");
        assert!(!recorder.read(&h.app).is_recording());
        assert!(says(&h, NO_SHORTCUT));
    }
    // With a modifier it is a shortcut like any other.
    let (mut h, value, _) = recorder_host(Some("alt-space"));
    click(&mut h, "key-recorder");
    key(&mut h, "ctrl-backspace");
    assert_eq!(
        *value.read(&h.app),
        Some(Keystroke::parse("ctrl-backspace").unwrap())
    );
}

// ---- navigation list -------------------------------------------------

fn panes() -> Vec<NavGroup> {
    vec![
        NavGroup::new([
            NavItem::new("displays", "Displays", "filled/bx-windows").trailing("basic/bx-lock"),
            NavItem::new("keyboard", "Keyboard", "filled/bx-keyboard"),
        ]),
        NavGroup::new([NavItem::new("about", "About", "filled/bx-info-circle")]),
    ]
}

fn nav_host(query: &'static str) -> (TestHost, Model<Option<String>>) {
    let mut model = None;
    let (h, _) = host(|app, _| {
        let selected = app.new_model(Some("keyboard".to_owned()));
        model = Some(selected);
        Box::new(move |cx| {
            let theme = cx.theme().clone();
            let searching = !query.is_empty();
            let shown = if searching {
                None
            } else {
                selected.read(cx).clone()
            };
            div().p(16.0).w(220.0).child(
                NavList::new(panes())
                    .label("Settings")
                    .retain(|i| i.label.to_lowercase().contains(query))
                    .selected(shown)
                    .on_select(move |id, cx| {
                        let id = id.to_owned();
                        selected.update(cx, |s, cx| {
                            *s = Some(id);
                            cx.notify();
                        });
                    })
                    .render(&theme),
            )
        })
    });
    (h, model.unwrap())
}

#[test]
fn a_nav_list_moves_its_selection_with_the_keys_and_a_click() {
    let (mut h, selected) = nav_host("");
    let list = find(&h, "nav-list");
    h.app.focus(list);
    key(&mut h, "down");
    assert_eq!(
        selected.read(&h.app).as_deref(),
        Some("about"),
        "across groups"
    );
    key(&mut h, "down");
    assert_eq!(selected.read(&h.app).as_deref(), Some("about"), "no wrap");
    key(&mut h, "home");
    assert_eq!(selected.read(&h.app).as_deref(), Some("displays"));
    key(&mut h, "up");
    assert_eq!(selected.read(&h.app).as_deref(), Some("displays"));
    click(&mut h, "nav:keyboard");
    assert_eq!(selected.read(&h.app).as_deref(), Some("keyboard"));
    let row = find(&h, "nav:keyboard");
    assert_eq!(
        h.app.background(row),
        Some(h.app.theme().colors().row_highlight)
    );
    let node = h.app.semantic_node(list).unwrap();
    assert_eq!(node.role(), Some(Role::ListBox));
}

#[test]
fn a_nav_list_row_does_not_light_under_the_pointer() {
    let (mut h, _) = nav_host("");
    let row = find(&h, "nav:about");
    let before = h.app.background(row);
    let at = h.app.visual_bounds(row).expect("drawn").center();
    h.pointer_move(at.x, at.y);
    h.run_until_idle(100);
    assert_eq!(h.app.background(row), before);
}

#[test]
fn a_searching_nav_list_shows_only_what_matches_and_selects_nothing() {
    let (mut h, selected) = nav_host("o");
    let tree = h.app.dump_tree();
    assert!(tree.contains("nav:keyboard") && tree.contains("nav:about"));
    assert!(!tree.contains("nav:displays"), "{tree}");
    let row = find(&h, "nav:keyboard");
    assert_ne!(
        h.app.background(row),
        Some(h.app.theme().colors().row_highlight)
    );
    h.app.focus(find(&h, "nav-list"));
    key(&mut h, "down");
    assert_eq!(
        selected.read(&h.app).as_deref(),
        Some("keyboard"),
        "the first"
    );
}
