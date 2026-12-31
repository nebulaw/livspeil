// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Window rules: the file, the patterns and what rules do (plan section I).

mod common;

use std::time::Duration;

use common::*;
use livspeil_desk::{
    Actor, Change, Command, Desktop, Layout, Origin, Pattern, Placement, Rect, Refused, Request,
    Rules, Size, SurfaceId, WindowState,
};

fn rules(text: &str) -> Rules {
    Rules::parse(text).unwrap_or_else(|e| panic!("{e}"))
}

#[track_caller]
fn error(text: &str) -> (usize, usize, String) {
    match Rules::parse(text) {
        Ok(r) => panic!("parsed: {r:?}"),
        Err(e) => (e.line, e.column, e.message),
    }
}

/// A window opened with an application id, as a rule sees it.
fn app(d: &mut Desktop, app_id: &str, title: &str) -> SurfaceId {
    let c = client(d);
    match d.request(
        c,
        Request::OpenWindow {
            title: title.into(),
            app_id: app_id.into(),
            size: Size::new(400.0, 300.0),
            style: livspeil_desk::WindowStyle::Framed,
        },
    ) {
        Ok(livspeil_desk::Reply::Opened(id)) => id,
        other => panic!("{other:?}"),
    }
}

#[test]
fn i01_the_documented_file_reads() {
    let r = rules(
        r#"
arrange_menu_delay = 0.25

[[rule]]
match = { app_id = "terminal" }
state = "tiled"
workspace = 2

[[rule]]
match = { title = "Picture in picture*" }
state = "floating"
size = [480, 270]
layer = "pinned"
"#,
    );
    assert_eq!(r.arrange_menu_delay, Duration::from_millis(250));
    assert_eq!(r.rules.len(), 2);
    assert_eq!(r.rules[0].actions.state, Some(Placement::Tiled));
    assert_eq!(r.rules[0].actions.workspace, Some(1));
    assert_eq!(r.rules[1].actions.size, Some(Size::new(480.0, 270.0)));
    assert_eq!(r.rules[1].actions.layer.as_deref(), Some("pinned"));
    assert_eq!(Rules::parse("").unwrap(), Rules::default());
}

#[test]
fn i02_an_unknown_key_is_an_error_at_its_line() {
    let (line, _, msg) = error("[[rule]]\nmatch = { app_id = \"a\" }\ncolour = \"red\"\n");
    assert_eq!(line, 3);
    assert!(msg.contains("colour"), "{msg}");
    let (line, _, msg) = error("[[rule]]\nmatch = { app = \"a\" }\n");
    assert_eq!(line, 2);
    assert!(msg.contains("app"), "{msg}");
}

#[test]
fn i03_an_unknown_state_names_the_ones_there_are() {
    let (line, column, msg) = error("[[rule]]\nmatch = { app_id = \"a\" }\nstate = \"sideways\"\n");
    assert_eq!((line, column), (3, 9));
    assert!(msg.contains("floating") && msg.contains("filled"), "{msg}");
}

#[test]
fn i04_a_size_is_two_numbers_above_zero_at_most_16384() {
    for size in ["[0, 100]", "[100, -1]", "[20000, 10]", "[nan, 10]"] {
        let text = format!("[[rule]]\nmatch = {{ app_id = \"a\" }}\nsize = {size}\n");
        let (line, _, _) = error(&text);
        assert_eq!(line, 3, "{size}");
    }
    let (line, _, _) = error("[[rule]]\nmatch = { app_id = \"a\" }\nsize = [1, 2, 3]\n");
    assert_eq!(line, 3);
}

#[test]
fn i05_workspaces_are_numbered_from_1_to_32() {
    for n in ["0", "33", "-1"] {
        let text = format!("[[rule]]\nmatch = {{ app_id = \"a\" }}\nworkspace = {n}\n");
        let (line, _, msg) = error(&text);
        assert_eq!(line, 3, "{n}: {msg}");
    }
    let r = rules("[[rule]]\nmatch = { app_id = \"a\" }\nworkspace = 32\n");
    assert_eq!(r.rules[0].actions.workspace, Some(31));
}

#[test]
fn i06_a_rule_must_match_something() {
    let (line, _, msg) = error("[[rule]]\nmatch = {}\n");
    assert_eq!(line, 2);
    assert!(msg.contains("app_id"), "{msg}");
    let (_, _, msg) = error("[[rule]]\nstate = \"floating\"\n");
    assert!(msg.contains("match"), "{msg}");
}

#[test]
fn i07_at_most_256_rules() {
    let one = "[[rule]]\nmatch = { app_id = \"a\" }\n";
    assert!(Rules::parse(&one.repeat(256)).is_ok());
    let (_, _, msg) = error(&one.repeat(257));
    assert!(msg.contains("256"), "{msg}");
}

#[test]
fn i08_the_menu_delay_is_between_0_and_10_seconds() {
    for bad in ["-1", "11", "nan"] {
        let (line, _, _) = error(&format!("arrange_menu_delay = {bad}\n"));
        assert_eq!(line, 1, "{bad}");
    }
    assert_eq!(
        rules("arrange_menu_delay = 0\n").arrange_menu_delay,
        Duration::ZERO
    );
}

#[test]
fn i09_patterns_match_as_documented() {
    let cases = [
        ("*", "", true),
        ("*", "anything", true),
        ("", "", true),
        ("", "a", false),
        ("a*c", "abc", true),
        ("a*c", "ac", true),
        ("a*c", "ab", false),
        ("a**b", "ab", true),
        ("?", "", false),
        ("a?c", "abc", true),
        ("a?c", "abbc", false),
        ("*.*", "a.b", true),
        ("Picture in picture*", "Picture in picture - Video", true),
        ("Firefox", "firefox", false),
        ("ტ*", "ტესტი", true),
        ("*a*a*a*a*b", &"a".repeat(200), false),
    ];
    for (pattern, text, want) in cases {
        assert_eq!(
            Pattern::new(pattern).matches(text),
            want,
            "{pattern:?} {text:?}"
        );
    }
}

#[test]
fn i10_every_key_of_a_match_must_match() {
    let r = rules(
        "[[rule]]\nmatch = { app_id = \"browser\", title = \"*Meet*\" }\nstate = \"floating\"\n",
    );
    assert_eq!(r.matching("browser", "Google Meet - call"), [0]);
    assert!(r.matching("browser", "Inbox").is_empty());
    assert!(r.matching("editor", "Meet notes").is_empty());
}

#[test]
fn i11_every_matching_rule_applies_and_later_ones_win() {
    let mut d = desk();
    d.set_rules(rules(
        r#"
[[rule]]
match = { app_id = "player" }
state = "floating"
size = [400, 300]

[[rule]]
match = { title = "*" }
size = [500, 300]
"#,
    ));
    tile(&mut d);
    let w = app(&mut d, "player", "Song");
    assert_eq!(state(&d, w), WindowState::Floating);
    assert_eq!(rect(&d, w).size(), Size::new(500.0, 300.0));
}

#[test]
fn i12_a_floating_rule_on_a_tiled_workspace_floats_centred_at_its_size() {
    let mut d = desk();
    d.set_rules(rules(
        "[[rule]]\nmatch = { app_id = \"calc\" }\nstate = \"floating\"\nsize = [300, 400]\n",
    ));
    let other = app(&mut d, "editor", "Editor");
    tile(&mut d);
    let w = app(&mut d, "calc", "Calculator");
    assert_eq!(state(&d, w), WindowState::Floating);
    assert_rect(&d, w, Rect::new(450.0, 200.0, 300.0, 400.0));
    assert_rect(&d, other, Rect::new(8.0, 8.0, 1184.0, 784.0));
}

#[test]
fn i13_a_workspace_rule_makes_it_and_the_window_waits_there() {
    let mut d = desk();
    d.set_rules(rules(
        "[[rule]]\nmatch = { app_id = \"chat\" }\nworkspace = 3\n",
    ));
    let here = app(&mut d, "editor", "Editor");
    let w = app(&mut d, "chat", "Chat");
    assert_eq!(d.workspaces().len(), 3);
    assert_eq!(d.shown_workspace(), 0);
    assert_eq!(shown(&d), [here]);
    assert_eq!(d.focus(), Some(here));
    assert!(d.surface(w).unwrap().wants_attention());
    let there: Vec<_> = d.stack_on(2).map(|s| s.id()).collect();
    assert_eq!(there, [w]);
}

#[test]
fn i14_a_filled_rule_fills() {
    let mut d = desk();
    d.set_rules(rules(
        "[[rule]]\nmatch = { app_id = \"video\" }\nstate = \"filled\"\n",
    ));
    let w = app(&mut d, "video", "Film");
    assert!(d.surface(w).unwrap().is_filled());
    assert_eq!(rect(&d, w), AREA);
}

#[test]
fn i15_a_new_title_applies_only_rules_that_did_not_match_before() {
    let mut d = desk();
    d.set_rules(rules(
        "[[rule]]\nmatch = { title = \"Docs*\" }\nworkspace = 2\n",
    ));
    let c = client(&mut d);
    let w = open(&mut d, c, "Loading", 400.0, 300.0);
    assert_eq!(d.workspaces().len(), 1);
    let retitle = |d: &mut Desktop, t: &str| {
        d.request(
            c,
            Request::SetTitle {
                surface: w,
                title: t.into(),
            },
        )
        .unwrap();
    };
    retitle(&mut d, "Docs - plan");
    assert_eq!(d.stack_on(1).count(), 1, "the rule now matches");
    user(&mut d, Command::ShowWorkspace(1));
    user(
        &mut d,
        Command::ToWorkspace {
            surface: w,
            index: 0,
        },
    );
    retitle(&mut d, "Docs - notes");
    assert_eq!(
        d.stack_on(0).count(),
        1,
        "the same rule does not move it again"
    );
    retitle(&mut d, "Loading");
    retitle(&mut d, "Docs - again");
    assert_eq!(d.stack_on(1).count(), 1, "matching anew applies it again");
}

#[test]
fn i16_a_layer_that_does_not_exist_is_reported_and_the_rest_applies() {
    let mut d = desk();
    let problems = d.set_rules(rules(
        "[[rule]]\nmatch = { app_id = \"pip\" }\nlayer = \"pinned\"\nstate = \"filled\"\n",
    ));
    assert_eq!(problems.len(), 1);
    assert!(problems[0].contains("pinned"));
    let w = app(&mut d, "pip", "Video");
    assert!(d.surface(w).unwrap().is_filled());
    assert_eq!(
        d.layer(d.surface(w).unwrap().layer()).unwrap().name(),
        "windows"
    );
}

#[test]
fn i17_new_rules_do_not_move_windows_already_open() {
    let mut d = desk();
    let w = app(&mut d, "term", "Terminal");
    let before = (rect(&d, w), state(&d, w));
    d.set_rules(rules(
        "[[rule]]\nmatch = { app_id = \"term\" }\nstate = \"filled\"\n",
    ));
    assert_eq!((rect(&d, w), state(&d, w)), before);
}

#[test]
fn i18_what_rules_did_is_journaled_with_their_positions() {
    let mut d = desk();
    d.set_rules(rules(
        "[[rule]]\nmatch = { app_id = \"x\" }\nsize = [300, 300]\n\n[[rule]]\nmatch = { app_id = \"term\" }\nstate = \"filled\"\n",
    ));
    let w = app(&mut d, "term", "Terminal");
    let last = d.journal().last().unwrap();
    assert_eq!(last.origin, Origin::Actor(Actor::Rule));
    assert_eq!(
        last.change,
        Change::Rule {
            surface: w,
            rules: vec![1]
        }
    );
}

#[test]
fn i19_a_tiled_rule_on_a_floating_workspace_floats() {
    let mut d = desk();
    d.set_rules(rules(
        "[[rule]]\nmatch = { app_id = \"term\" }\nstate = \"tiled\"\n",
    ));
    let w = app(&mut d, "term", "Terminal");
    assert_eq!(state(&d, w), WindowState::Floating);
}

#[test]
fn i20_a_size_rule_centres_a_floating_window_at_that_size() {
    let mut d = desk();
    d.set_rules(rules(
        "[[rule]]\nmatch = { app_id = \"notes\" }\nsize = [600, 500]\n",
    ));
    window(&mut d, "first", 400.0, 300.0);
    let w = app(&mut d, "notes", "Notes");
    assert_rect(&d, w, Rect::new(300.0, 150.0, 600.0, 500.0));
}

#[test]
fn i21_a_rule_can_send_to_the_last_workspace_there_can_be() {
    let mut d = desk();
    d.set_rules(rules(
        "[[rule]]\nmatch = { app_id = \"far\" }\nworkspace = 32\n",
    ));
    let w = app(&mut d, "far", "Far");
    assert_eq!(d.workspaces().len(), 32);
    assert_eq!(d.stack_on(31).map(|s| s.id()).collect::<Vec<_>>(), [w]);
}

#[test]
fn i22_a_tiled_workspace_made_by_hand_takes_a_tiled_rule() {
    let mut d = desk();
    d.set_rules(rules(
        "[[rule]]\nmatch = { app_id = \"term\" }\nworkspace = 2\nstate = \"tiled\"\n",
    ));
    user(&mut d, Command::AddWorkspace);
    user(&mut d, Command::SetLayout(Layout::Dwindle));
    user(&mut d, Command::ShowWorkspace(0));
    let w = app(&mut d, "term", "Terminal");
    assert_eq!(state(&d, w), WindowState::Tiled);
    assert_rect(&d, w, Rect::new(8.0, 8.0, 1184.0, 784.0));
}

#[test]
fn i23_rules_match_the_cleaned_title() {
    let mut d = desk();
    d.set_rules(rules(
        "[[rule]]\nmatch = { app_id = \"bank\", title = \"Bank login\" }\nstate = \"filled\"\n",
    ));
    let w = app(&mut d, "\u{202E}bank", "Bank\r\nlogin ");
    assert!(d.surface(w).unwrap().is_filled());
}

#[test]
fn i24_a_rule_that_tiles_onto_full_tiles_refuses_the_window() {
    let mut d = desk();
    d.set_rules(rules(
        "[[rule]]\nmatch = { app_id = \"term\" }\nworkspace = 2\n\n\
         [[rule]]\nmatch = { app_id = \"calc\" }\nworkspace = 2\nstate = \"floating\"\n",
    ));
    user(&mut d, Command::AddWorkspace);
    tile(&mut d);
    let tiles = fill_tiles(&mut d);
    user(&mut d, Command::ShowWorkspace(0));
    let c = client(&mut d);
    let entries = d.journal().count();
    let r = d.request(
        c,
        Request::OpenWindow {
            title: "Terminal".into(),
            app_id: "term".into(),
            size: Size::new(400.0, 300.0),
            style: livspeil_desk::WindowStyle::Framed,
        },
    );
    assert_eq!(r, Err(Refused::TilesFull));
    assert_eq!(d.journal().count(), entries);
    assert_eq!(d.stack_on(1).count(), tiles.len());
    // One the rule floats there needs no tile.
    let w = app(&mut d, "calc", "Calculator");
    assert_eq!(state(&d, w), WindowState::Floating);
    assert_eq!(d.stack_on(1).count(), tiles.len() + 1);
    assert_tiles_roomy(&d);
}

#[test]
fn i25_a_retitle_that_matches_a_rule_with_no_room_keeps_the_window_where_it_is() {
    let mut d = desk();
    d.set_rules(rules(
        "[[rule]]\nmatch = { title = \"Docs*\" }\nworkspace = 2\n",
    ));
    user(&mut d, Command::AddWorkspace);
    tile(&mut d);
    fill_tiles(&mut d);
    user(&mut d, Command::ShowWorkspace(0));
    let c = client(&mut d);
    let w = open(&mut d, c, "Browser", 400.0, 300.0);
    let before = rect(&d, w);
    d.request(
        c,
        Request::SetTitle {
            surface: w,
            title: "Docs - plan".into(),
        },
    )
    .unwrap();
    let s = d.surface(w).unwrap();
    assert_eq!(s.title(), "Docs - plan");
    assert_eq!(shown(&d), [w]);
    assert_eq!((state(&d, w), rect(&d, w)), (WindowState::Floating, before));
}

#[test]
fn i26_the_end_of_the_bar_with_the_buttons_is_a_setting_that_changes_every_window() {
    assert_eq!(
        Rules::default().window_buttons,
        livspeil_desk::WindowButtons::Trailing
    );
    let leading = rules("[window]\nbuttons = \"leading\"\n");
    assert_eq!(
        leading.window_buttons,
        livspeil_desk::WindowButtons::Leading
    );
    assert_eq!(error("[window]\nbuttons = \"left\"\n").0, 2);
    assert_eq!(error("[window]\ncolour = 1\n").0, 2);
    let mut d = desk();
    let (a, b) = (
        window(&mut d, "A", 400.0, 300.0),
        window(&mut d, "B", 400.0, 300.0),
    );
    d.take_events();
    d.set_rules(leading.clone());
    let changed: Vec<_> = d
        .take_events()
        .into_iter()
        .filter_map(|e| match e {
            livspeil_desk::Event::Changed(id) => Some(id),
            _ => None,
        })
        .collect();
    assert!(changed.contains(&a) && changed.contains(&b), "{changed:?}");
    // The same rules again change nothing.
    d.set_rules(leading);
    assert!(d.take_events().is_empty());
}

#[test]
fn i27_a_window_keeps_the_style_its_app_opened_it_with() {
    let mut d = desk();
    let c = client(&mut d);
    let framed = open(&mut d, c, "Framed", 400.0, 300.0);
    let Ok(livspeil_desk::Reply::Opened(unified)) = d.request(
        c,
        Request::OpenWindow {
            title: "Unified".into(),
            app_id: "org.example.app".into(),
            size: Size::new(400.0, 300.0),
            style: livspeil_desk::WindowStyle::Unified,
        },
    ) else {
        panic!("not opened");
    };
    let style = |id| d.surface(id).unwrap().style();
    assert_eq!(style(framed), livspeil_desk::WindowStyle::Framed);
    assert_eq!(style(unified), livspeil_desk::WindowStyle::Unified);
}
