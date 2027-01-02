// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The schema holds together (`docs/test-plan.md`, section S;
//! `specs/desk.md` 5d, 1 and 2). That every value it offers is one its
//! file accepts is tested with the files' parsers in Live
//! (`crates/livspeil-live/tests/settings_store.rs`).

use std::collections::{BTreeSet, HashSet};

use livspeil_settings::{
    Control, File, Group, Host, Hosts, Kind, PANES, Row, Setting, pane, pane_of, plan_note,
    setting, settings,
};

const HOSTS: [Host; 3] = [Host::Augmented, Host::Nested, Host::Session];

#[test]
fn s01_every_key_and_every_place_in_a_file_is_one_settings() {
    let mut keys = HashSet::new();
    let mut places = HashSet::new();
    for s in settings() {
        assert!(keys.insert(s.key), "{} twice", s.key);
        assert!(
            s.key.split('.').all(|part| !part.is_empty()),
            "{}: a dotted key",
            s.key
        );
        if let Some(file) = s.file {
            for path in std::iter::once(s.path).chain(s.mirrors.iter().copied()) {
                assert!(!path.is_empty(), "{}: a path", s.key);
                assert!(places.insert((file, path)), "{}: {path:?} twice", s.key);
            }
        }
    }
    assert!(keys.len() > 50, "only {} settings", keys.len());
}

#[test]
fn s02_every_link_leads_to_a_setting_in_the_pane_it_names() {
    let mut links = 0;
    for p in PANES {
        for row in p.sections.iter().flat_map(|s| s.rows) {
            let Row::Link { key, pane: to, .. } = row else {
                continue;
            };
            links += 1;
            assert!(setting(key).is_some(), "{}: no setting {key}", p.id);
            assert_eq!(pane_of(key).map(|p| p.id), Some(*to), "{key}");
            assert_ne!(*to, p.id, "{key}: a link to its own pane");
        }
    }
    assert_eq!(links, 2);
}

#[test]
fn s03_panes_are_unique_in_the_sidebars_order_and_name_their_plans() {
    let ids: BTreeSet<_> = PANES.iter().map(|p| p.id).collect();
    assert_eq!(ids.len(), PANES.len(), "pane ids are unique");
    let groups: Vec<Group> = PANES.iter().map(|p| p.group).collect();
    assert!(groups.is_sorted(), "groups in order: {groups:?}");
    let order: Vec<_> = PANES.iter().map(|p| p.id).collect();
    assert_eq!(
        order,
        [
            "displays",
            "pointer",
            "keyboard",
            "appearance",
            "motion",
            "accessibility",
            "windows",
            "dock",
            "notifications",
            "sound",
            "network",
            "bluetooth",
            "power",
            "users",
            "about"
        ]
    );
    for p in PANES {
        assert_eq!(pane(p.id), Some(p));
        assert!(!p.label.is_empty() && !p.icon.is_empty(), "{}", p.id);
        for plan in p
            .plan
            .into_iter()
            .chain(p.settings().filter_map(|s| s.plan))
        {
            assert!(plan_note(plan).is_some(), "{}: no note for {plan}", p.id);
        }
        if p.plan.is_some() {
            assert!(
                p.settings().all(|s| s.plan == p.plan),
                "{}: a pane not built holds nothing built",
                p.id
            );
        }
    }
}

#[test]
fn s04_every_stored_key_is_named_in_the_configuration_page() {
    let page = include_str!("../../../docs/configuration.md");
    let mut missing = Vec::new();
    for s in settings() {
        let Some(file) = s.file else {
            continue;
        };
        let heading = format!("## `{}`", file.name());
        let start = page.find(&heading).expect("the file's section");
        let rest = &page[start + heading.len()..];
        let section = &rest[..rest.find("\n## ").unwrap_or(rest.len())];
        for path in std::iter::once(s.path).chain(s.mirrors.iter().copied()) {
            // As the page names keys: whole, or a table's key under
            // its table, or a placeholder for a named table.
            let dotted = path.join(".");
            let last = path.last().copied().unwrap_or_default();
            let named = section.contains(&format!("`{dotted}`"))
                || section.contains(&format!("[{dotted}]"))
                || (path.len() > 1
                    && (section.contains(&format!("[{}]", path[..path.len() - 1].join(".")))
                        || section.contains(&format!(".{last}`"))
                        || section.contains(&format!("`{last}`"))));
            if !named {
                missing.push(format!("{}: {dotted}", s.key));
            }
        }
    }
    assert!(missing.is_empty(), "not on the page: {missing:#?}");
}

#[test]
fn s05_every_kind_offers_its_default_inside_its_range() {
    for s in settings() {
        match s.kind {
            Kind::Choice {
                default, options, ..
            } => {
                assert!(
                    options.iter().any(|p| p.value == default),
                    "{}: default offered",
                    s.key
                );
                let mut seen = Vec::new();
                for p in options {
                    assert!(!seen.contains(&p.value), "{}: {:?} twice", s.key, p.value);
                    seen.push(p.value);
                    assert!(!p.label.is_empty(), "{}", s.key);
                }
            }
            Kind::Number {
                default,
                min,
                max,
                step,
                control,
                ..
            } => {
                assert!(min < max, "{}", s.key);
                assert!(
                    (min..=max).contains(&default),
                    "{}: default in range",
                    s.key
                );
                if let Some(step) = step {
                    let steps = (max - min) / step;
                    assert!(
                        (steps - steps.round()).abs() < 1e-9,
                        "{}: the range is whole steps",
                        s.key
                    );
                }
                if let Control::Slider { ticks, .. } = control {
                    assert!(ticks.iter().all(|t| (min..=max).contains(t)), "{}", s.key);
                }
            }
            Kind::Switch { .. }
            | Kind::Accent
            | Kind::Family { .. }
            | Kind::List(_)
            | Kind::Info
            | Kind::Action { .. } => {}
        }
        assert!(!s.label.is_empty(), "{}", s.key);
    }
}

#[test]
fn s06_seat_keys_apply_only_on_the_seat_and_what_is_not_built_nowhere() {
    for s in settings() {
        let applies: Vec<Host> = HOSTS.into_iter().filter(|h| s.applies_in(*h)).collect();
        match (s.plan, s.file) {
            (Some(_), _) => {
                assert_eq!(s.hosts, Hosts::NONE, "{}: not built", s.key);
                assert!(s.file.is_none(), "{}: not built, not stored", s.key);
                assert!(applies.is_empty(), "{}", s.key);
            }
            (None, Some(File::Seat)) => assert_eq!(applies, [Host::Session], "{}", s.key),
            (None, _) => assert_eq!(applies, HOSTS, "{}", s.key),
        }
    }
    let scale = setting("display.scale").expect("the scale");
    assert!(scale.applies_in(Host::Session) && !scale.applies_in(Host::Augmented));
}

#[test]
fn s07_every_setting_is_in_one_pane_and_a_seat_pane_says_why() {
    for s in settings() {
        let holders = PANES
            .iter()
            .filter(|p| p.settings().any(|t: &Setting| t.key == s.key))
            .count();
        assert_eq!(holders, 1, "{}", s.key);
    }
    // A pane whose settings only the seat applies says why a window
    // cannot: the screen, the pointer, the machine's services.
    for p in PANES {
        let seat = p.settings().any(|s| s.file == Some(File::Seat));
        if seat || p.group == Group::Services {
            assert!(p.host_note.is_some(), "{}: says why a window cannot", p.id);
        } else {
            assert!(p.host_note.is_none(), "{}", p.id);
        }
    }
}
