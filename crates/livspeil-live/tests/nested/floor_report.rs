// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! What the Debug mode's Floor report says of X11 apps (A46).

use std::time::{Duration, Instant};

use livspeil_inspect::{Inspection, Row, Subject};
use x11rb::connection::Connection as _;
use x11rb::protocol::xproto::{
    AtomEnum, ConnectionExt as _, CreateWindowAux, PropMode, WindowClass,
};
use x11rb::wrapper::ConnectionExt as _;

use super::fullscreen::{X11App, focused};
use super::{Fx, fx};

/// The section of the X11 windows their apps do not show.
const HIDDEN: &str = "X11 windows not shown";

/// The section `label` of the report: its own row and its children.
fn section(rows: &[Row], label: &str) -> Option<(String, Vec<Row>)> {
    let at = rows.iter().position(|r| r.label == label)?;
    let children = rows[at + 1..]
        .iter()
        .take_while(|r| r.depth > rows[at].depth)
        .cloned()
        .collect();
    Some((rows[at].value.clone(), children))
}

/// Ask for the report until `done` says it is what the test waits for.
fn report_until(fx: &mut Fx, what: &str, done: impl Fn(&[Row]) -> bool) -> Vec<Row> {
    let report = fx.nested.floor_report();
    // The answer shown first is from the last time it was asked: let a few
    // pass.
    for _ in 0..50 {
        let _ = Inspection::of(&report);
        fx.step();
    }
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let rows = Inspection::of(&report).rows().to_vec();
        if done(&rows) {
            return rows;
        }
        assert!(Instant::now() < deadline, "{what}: {rows:#?}");
        fx.step();
    }
}

/// X05: an X11 app's helper windows (made, never shown) are one row each
/// apart from the windows that are open, with whose they are; they leave
/// the report when the app destroys them, so none is stale.
#[test]
fn x05_windows_an_x11_app_never_shows_are_reported_apart() {
    let mut fx = fx();
    let Some(app) = X11App::start(&mut fx) else {
        return;
    };
    app.open("shown", false);
    fx.until("the window opens", |fx| fx.window("shown").is_some());
    let helper = app.conn.generate_id().expect("id");
    app.conn
        .create_window(
            0,
            helper,
            app.root,
            -100,
            -100,
            10,
            10,
            0,
            WindowClass::INPUT_OUTPUT,
            0,
            &CreateWindowAux::new(),
        )
        .expect("create");
    app.conn
        .change_property8(
            PropMode::REPLACE,
            helper,
            AtomEnum::WM_CLASS,
            AtomEnum::STRING,
            b"helper\0Helper\0",
        )
        .expect("class");
    app.conn.flush().expect("flush");

    let rows = report_until(&mut fx, "the helper is reported", |rows| {
        section(rows, HIDDEN).is_some_and(|(_, r)| r.iter().any(|r| r.value.contains("Helper")))
    });
    let (count, hidden) = section(&rows, HIDDEN).expect("the section");
    assert_eq!(hidden.len().to_string(), count, "one row each");
    let row = hidden
        .iter()
        .find(|r| r.value.contains("Helper"))
        .expect("the helper");
    assert!(matches!(row.subject, Some(Subject::Window(_))));
    assert!(row.value.contains("10x10 at -100,-100"), "{}", row.value);
    assert!(!row.value.contains("holds"), "{}", row.value);
    let (count, windows) = section(&rows, "windows").expect("the windows");
    assert_eq!(count, "1", "only the one that is open: {windows:#?}");
    assert!(windows.iter().all(|r| r.subject != row.subject));

    app.conn.destroy_window(helper).expect("destroy");
    app.conn.flush().expect("flush");
    report_until(&mut fx, "destroyed, it is gone", |rows| {
        !rows.is_empty() && rows.iter().all(|r| !r.value.contains("Helper"))
    });
}

/// X07: the X11 window with the keyboard is destroyed: the next window gets
/// the keyboard, from the desktop, the Floor and the X server alike, though
/// the Floor forgets the window before Live says it lost the keyboard.
#[test]
fn x07_after_the_focused_x11_window_is_destroyed_the_next_has_the_keyboard() {
    let mut fx = fx();
    let Some(first) = X11App::start(&mut fx) else {
        return;
    };
    let next = first.open("next", false);
    fx.until("the first app's window", |fx| focused(fx, "next"));
    let second = X11App::start(&mut fx).expect("XWayland runs");
    let window = second.open("gone", false);
    fx.until("the second app's window", |fx| focused(fx, "gone"));
    let keyboard = || {
        let focus = first.conn.get_input_focus().expect("ask").reply();
        focus.expect("the X server's focus").focus
    };
    fx.until("it has the keyboard", |_| keyboard() == window);

    second.conn.destroy_window(window).expect("destroy");
    second.conn.flush().expect("flush");
    fx.until("the desktop's focus moves on", |fx| focused(fx, "next"));
    fx.until("the keyboard moves on", |_| keyboard() == next);
}

/// X06: windows an X11 app opened and destroyed leave the Floor: after
/// many, the report is as long as before the first. They stayed for the
/// whole session, so the Debug mode's report grew with every menu and
/// window an X11 app had shown (A46, A66).
#[test]
fn x06_destroyed_x11_windows_leave_the_floor() {
    let mut fx = fx();
    let Some(app) = X11App::start(&mut fx) else {
        return;
    };
    app.open("stays", false);
    fx.until("the window opens", |fx| fx.window("stays").is_some());
    let before = report_until(&mut fx, "the window is reported", |rows| {
        section(rows, "windows").is_some_and(|(n, _)| n == "1")
    });
    for round in 0..4 {
        let names: Vec<String> = (0..5).map(|i| format!("brief {round} {i}")).collect();
        let windows: Vec<_> = names.iter().map(|n| app.open(n, false)).collect();
        fx.until("they open", |fx| {
            names.iter().all(|n| fx.window(n).is_some())
        });
        for window in windows {
            app.conn.destroy_window(window).expect("destroy");
        }
        app.conn.flush().expect("flush");
        fx.until("they close", |fx| {
            names.iter().all(|n| fx.window(n).is_none())
        });
    }
    report_until(&mut fx, "only the first is left", |rows| {
        rows.len() == before.len()
            && section(rows, "windows").is_some_and(|(n, _)| n == "1")
            && section(rows, HIDDEN).is_none()
    });
}
