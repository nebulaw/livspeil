// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The checked writer of the settings files with the files' real parsers
//! (`docs/test-plan.md`, section S; `specs/desk.md` 5d, 3). Every file is
//! in a temporary folder, never the owner's.

use livspeil_desk::{Rect, Rules};
use livspeil_live::config::ConfigFiles;
use livspeil_live::seat::parse_seat;
use livspeil_live::settings_store::{SettingsStore, StoreError, check};
use livspeil_live::{HostMode, Live, mount_for_mode};
use livspeil_settings::{EditError, File, Kind, Lit, Setting, Value, setting, settings};
use livspeil_ui_core::App;
use livspeil_ui_text::FontSystem;
use livspeil_ui_theme::{ChangeKind, MotionConfig, Theme};
use livspeil_ui_widgets::Env;

/// A store over the files of a new temporary folder.
fn store() -> (tempfile::TempDir, SettingsStore) {
    let dir = tempfile::tempdir().expect("a temporary folder");
    let files = ConfigFiles {
        ui: Some(dir.path().join("ui")),
        rules: Some(dir.path().join("desk/rules.toml")),
        seat: Some(dir.path().join("desk/seat.toml")),
    };
    (dir, SettingsStore::new(files))
}

fn key(key: &str) -> &'static Setting {
    setting(key).unwrap_or_else(|| panic!("no setting {key}"))
}

/// The text of `setting`'s file in `store`, empty when it is not there.
fn text(store: &SettingsStore, setting: &Setting) -> String {
    std::fs::read_to_string(path_of(store, setting)).unwrap_or_default()
}

/// Put `text` in `setting`'s file, as a person would.
fn write(store: &SettingsStore, setting: &Setting, text: &str) {
    let path = path_of(store, setting);
    std::fs::create_dir_all(path.parent().expect("a folder")).expect("its folder");
    std::fs::write(path, text).expect("the file");
}

fn path_of(store: &SettingsStore, setting: &Setting) -> std::path::PathBuf {
    store.path(setting.file.expect("a file")).expect("a path")
}

/// The values a setting is tried with: its default, the ends of its
/// range, every option, both states.
fn values(setting: &Setting) -> Vec<Value> {
    let mut values: Vec<Value> = setting.default_value().into_iter().collect();
    match setting.kind {
        Kind::Switch { .. } => values.extend([Value::Bool(true), Value::Bool(false)]),
        Kind::Number { min, max, .. } => values.extend([Value::Number(min), Value::Number(max)]),
        Kind::Choice { options, .. } => values.extend(options.iter().map(|p| p.value.value())),
        Kind::Accent => values.extend([
            Value::Name(Some("#a776e8".to_owned())),
            Value::Name(Some("oklch(0.70 0.15 300)".to_owned())),
            Value::Name(None),
        ]),
        Kind::Family { .. } => values.extend([
            Value::Name(Some("Test Family".to_owned())),
            Value::Name(None),
        ]),
        Kind::List(_) | Kind::Info | Kind::Action { .. } => {}
    }
    values
}

/// Every setting a file stores as one value.
fn stored() -> impl Iterator<Item = &'static Setting> {
    settings().filter(|s| s.file.is_some() && s.default_value().is_some())
}

#[test]
fn s10_every_value_offered_is_accepted_by_its_files_parser_and_reads_back() {
    let mut tried = 0;
    for setting in stored() {
        let (_dir, store) = store();
        for value in values(setting) {
            store
                .write(setting, &value)
                .unwrap_or_else(|e| panic!("{} = {value}: {e}", setting.key));
            let file = setting.file.expect("a file");
            check(file, &text(&store, setting))
                .unwrap_or_else(|e| panic!("{} = {value}: {e}", setting.key));
            assert_eq!(store.read(setting), Ok(value.clone()), "{}", setting.key);
            tried += 1;
        }
        store.reset(setting).expect("a reset");
        assert_eq!(
            text(&store, setting),
            "",
            "{}: reset leaves nothing",
            setting.key
        );
    }
    assert!(tried > 100, "only {tried} values tried");
}

/// `path = value` as a person would write it.
fn literal(path: &[&str], value: &Value) -> String {
    let shown = match value {
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => format!("{n:?}"),
        Value::Text(t) | Value::Name(Some(t)) => format!("\"{t}\""),
        Value::Name(None) => return String::new(),
        Value::List(_) | Value::Table(_) => value.to_string(),
    };
    match path.split_last() {
        Some((last, [])) => format!("{last} = {shown}\n"),
        Some((last, parents)) => format!("[{}]\n{last} = {shown}\n", parents.join(".")),
        None => String::new(),
    }
}

/// Whether `a` and `b` mean the same to `file`'s parser.
fn same(file: File, a: &str, b: &str) -> bool {
    match file {
        File::Seat => parse_seat(a) == parse_seat(b),
        File::Rules => Rules::parse(a) == Rules::parse(b),
        File::Theme => Theme::parse(a).ok() == Theme::parse(b).ok(),
        File::Motion => match (MotionConfig::parse(a), MotionConfig::parse(b)) {
            (Ok(a), Ok(b)) => motion(&a) == motion(&b),
            _ => false,
        },
        File::Keymap => true,
    }
}

/// What a motion config does, rather than how it was written: an
/// override of speed 1 is kept as an override, and does what none does.
fn motion(config: &MotionConfig) -> String {
    let scopes = [None, Some("windows"), Some("workspaces"), Some("picker")];
    let by_scope: Vec<_> = scopes
        .iter()
        .map(|scope| (config.speed(*scope), config.reduce_motion(*scope)))
        .collect();
    let interrupts: Vec<_> = ChangeKind::ALL
        .iter()
        .map(|kind| config.resolve_interrupt(*kind))
        .collect();
    format!("{:?} {by_scope:?} {interrupts:?}", config.active_profile())
}

#[test]
fn s11_every_default_is_the_files_own() {
    let mut differ = Vec::new();
    for setting in stored() {
        // A top-level `interrupt` also changes the kinds whose built-in
        // default differs (workspace), so its default is written as no key
        // (S17), never as `continue`.
        if setting.key == "motion.interrupt" {
            continue;
        }
        let default = setting.default_value().expect("a default");
        let file = setting.file.expect("a file");
        let written = literal(setting.path, &default);
        assert!(check(file, &written).is_ok(), "{}: {written}", setting.key);
        if !same(file, &written, "") {
            differ.push(format!("{}: {written:?}", setting.key));
        }
    }
    assert!(
        differ.is_empty(),
        "defaults the files do not have:\n{}",
        differ.join("\n")
    );
}

#[test]
fn s12_an_edit_keeps_the_persons_keys_and_comments_and_reset_removes_its_key() {
    let (_dir, store) = store();
    let sm = key("theme.radii.sm");
    let mine = "# my theme\nscheme = \"light\" # bright\n\n[radii]\nmd = 9 # groups\n";
    write(&store, sm, mine);
    store.write(sm, &Value::Number(8.0)).expect("written");
    let after = text(&store, sm);
    assert_eq!(
        after,
        "# my theme\nscheme = \"light\" # bright\n\n[radii]\nmd = 9 # groups\nsm = 8\n"
    );
    store.write(sm, &Value::Number(12.0)).expect("written");
    assert!(text(&store, sm).contains("sm = 12\n"));
    store.reset(sm).expect("reset");
    assert_eq!(text(&store, sm), mine, "only its key went");
}

#[test]
fn s13_a_file_with_a_mistake_refuses_every_change_with_its_words() {
    let (_dir, store) = store();
    let density = key("theme.density");
    let broken = "scheme = \"blue\" # mine\n";
    write(&store, density, broken);
    let words = check(File::Theme, broken).expect_err("a mistake");
    assert!(words.starts_with("theme.toml"), "{words}");
    let refused = store.write(density, &Value::Text("pro".to_owned()));
    assert_eq!(refused, Err(StoreError::Broken(words.clone())));
    assert_eq!(store.reset(density), Err(StoreError::Broken(words)));
    assert_eq!(text(&store, density), broken, "not overwritten");
    // A seat file's mistake is named with its file too.
    let vrr = key("display.vrr");
    write(&store, vrr, "vrr = \"sometimes\"\n");
    let Err(StoreError::Broken(words)) = store.write(vrr, &Value::Text("off".to_owned())) else {
        panic!("refused");
    };
    assert!(words.starts_with("seat.toml: "), "{words}");
}

#[test]
fn s14_a_value_its_file_refuses_is_not_written_and_leaves_no_partial_file() {
    let (dir, store) = store();
    let speed = key("motion.speed");
    // The slider offers 0.25 to 4; the file takes 0 to 100.
    store
        .write(speed, &Value::Number(0.0))
        .expect("instant is allowed");
    let before = text(&store, speed);
    let Err(StoreError::Refused(words)) = store.write(speed, &Value::Number(1000.0)) else {
        panic!("refused");
    };
    assert!(words.starts_with("motion.toml"), "{words}");
    assert_eq!(text(&store, speed), before);
    let files: Vec<_> = std::fs::read_dir(dir.path().join("ui"))
        .expect("the folder")
        .map(|e| e.expect("an entry").file_name())
        .collect();
    assert_eq!(files, ["motion.toml"], "no staging file is left");
    // A value the setting does not hold never reaches the file.
    let vrr = key("display.vrr");
    assert!(matches!(
        store.write(vrr, &Value::Text("sometimes".to_owned())),
        Err(StoreError::Edit(EditError::WrongValue { .. }))
    ));
    assert!(!path_of(&store, vrr).exists());
}

#[test]
fn s15_the_accent_is_one_colour_for_both_schemes_and_neutral_removes_it() {
    let (_dir, store) = store();
    let accent = key("theme.accent");
    let colour = Value::Name(Some("#a776e8".to_owned()));
    store.write(accent, &colour).expect("written");
    let theme = Theme::parse(&text(&store, accent)).expect("a theme");
    let dark = text(&store, accent);
    assert!(
        dark.contains("[colors.dark]\naccent = \"#a776e8\""),
        "{dark}"
    );
    assert!(
        dark.contains("[colors.light]\naccent = \"#a776e8\""),
        "{dark}"
    );
    assert_ne!(theme, Theme::parse("").expect("the default"));
    assert_eq!(store.read(accent), Ok(colour));
    store.write(accent, &Value::Name(None)).expect("neutral");
    assert_eq!(text(&store, accent), "");
    assert_eq!(store.read(accent), Ok(Value::Name(None)));
}

#[test]
fn s16_what_no_file_stores_is_refused_and_no_file_is_made() {
    let (dir, store) = store();
    let dnd = key("notifications.do_not_disturb");
    assert_eq!(
        store.write(dnd, &Value::Bool(true)),
        Err(StoreError::Edit(EditError::NotStored { key: dnd.key }))
    );
    let rules = key("rules.rule");
    assert!(matches!(
        store.write(rules, &Value::Number(1.0)),
        Err(StoreError::Edit(EditError::WrongValue { .. }))
    ));
    assert_eq!(
        std::fs::read_dir(dir.path()).expect("the folder").count(),
        0
    );
}

#[test]
fn s17_choosing_the_default_removes_the_key() {
    let (_dir, store) = store();
    let most = key("motion.interrupt");
    let workspace = key("motion.changes.workspace.interrupt");
    store
        .write(most, &Value::Text("finish".to_owned()))
        .expect("written");
    assert_eq!(text(&store, most), "interrupt = \"finish\"\n");
    store
        .write(most, &Value::Text("continue".to_owned()))
        .expect("written");
    assert_eq!(text(&store, most), "", "the default is no key");
    // So switching workspaces keeps its own default, finish.
    assert_eq!(
        store.read(workspace),
        Ok(Lit::Text("finish").value()),
        "the row says what applies"
    );
}

#[test]
fn s19_live_knows_its_host_and_a_setting_says_where_it_applies() {
    for mode in [HostMode::Augmented, HostMode::Nested, HostMode::Session] {
        let mut app = App::new();
        let env = Env::new(&mut app, FontSystem::test());
        let live = Live::new(Rect::new(0.0, 0.0, 800.0, 600.0));
        let mounted = mount_for_mode(&mut app, &env, live, 0.0, mode);
        let host = mounted.live.read(&app).host();
        assert_eq!(host, mode);
        assert_eq!(
            key("display.scale").applies_in(host),
            mode == HostMode::Session
        );
        assert!(key("theme.density").applies_in(host));
        assert!(!key("notifications.group").applies_in(host));
    }
    assert_eq!(
        Live::new(Rect::new(0.0, 0.0, 1.0, 1.0)).host(),
        HostMode::Augmented
    );
}

#[test]
fn s20_a_file_that_is_not_there_reads_as_the_defaults() {
    let (_dir, store) = store();
    for setting in stored() {
        assert_eq!(
            store.read(setting).as_ref(),
            Ok(&setting.default_value().expect("a default")),
            "{}",
            setting.key
        );
    }
}

/// A rule for windows whose app id is `app`, with `more` keys.
fn rule(app: &str, more: &[(&str, Value)]) -> Value {
    let matcher = Value::Table(vec![("app_id".to_owned(), Value::Text(app.to_owned()))]);
    let mut pairs = vec![("match".to_owned(), matcher)];
    pairs.extend(more.iter().map(|(k, v)| ((*k).to_owned(), v.clone())));
    Value::Table(pairs)
}

fn rules_of(store: &SettingsStore) -> Vec<Value> {
    match store.read(key("rules.rule")) {
        Ok(Value::List(rules)) => rules,
        other => panic!("{other:?}"),
    }
}

#[test]
fn s39_adding_changing_and_removing_a_rule_writes_rules_toml_and_keeps_its_comments() {
    let (_dir, store) = store();
    let rules = key("rules.rule");
    let mine = "# where windows open\nremember_size = false # mine\n\n# terminals\n[[rule]]\nmatch = { app_id = \"term\" }\nstate = \"tiled\" # tiles\n";
    write(&store, rules, mine);
    let mut list = rules_of(&store);
    list.push(rule("player", &[("workspace", Value::Number(3.0))]));
    store
        .write(rules, &Value::List(list.clone()))
        .expect("added");
    assert!(
        text(&store, rules).starts_with(mine),
        "{}",
        text(&store, rules)
    );
    assert_eq!(rules_of(&store), list);
    list[0] = rule("term", &[("state", Value::Text("filled".to_owned()))]);
    store
        .write(rules, &Value::List(list.clone()))
        .expect("changed");
    let after = text(&store, rules);
    assert!(after.contains("state = \"filled\" # tiles"), "{after}");
    assert!(after.contains("remember_size = false # mine"), "{after}");
    assert_eq!(Rules::parse(&after).expect("good").rules.len(), 2);
    list.remove(0);
    store
        .write(rules, &Value::List(list.clone()))
        .expect("removed");
    let after = text(&store, rules);
    assert!(!after.contains("term"), "{after}");
    assert!(
        after.starts_with("# where windows open\nremember_size = false # mine\n"),
        "{after}"
    );
    assert_eq!(
        rules_of(&store),
        vec![rule("player", &[("workspace", Value::Number(3.0))])]
    );
}

#[test]
fn s40_a_rule_rules_toml_refuses_writes_nothing() {
    let (_dir, store) = store();
    let rules = key("rules.rule");
    let mine = "# mine\n[[rule]]\nmatch = { title = \"*\" }\n";
    write(&store, rules, mine);
    let mut list = rules_of(&store);
    list.push(rule("player", &[("workspace", Value::Number(40.0))]));
    match store.write(rules, &Value::List(list)) {
        Err(StoreError::Refused(words)) => {
            assert!(
                words.contains("workspaces are numbered from 1 to 32"),
                "{words}"
            );
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(text(&store, rules), mine);
}
