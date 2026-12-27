// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

use zbus::zvariant::StructureBuilder;

use super::*;

type Properties<'a> = Vec<(&'a str, Value<'a>)>;

/// An item as a child is sent: a variant.
fn node<'a>(item: i32, properties: Properties<'a>, children: Vec<Value<'a>>) -> Value<'a> {
    let properties: HashMap<&str, Value<'_>> = properties.into_iter().collect();
    let node = StructureBuilder::new()
        .add_field(item)
        .add_field(properties)
        .add_field(children)
        .build()
        .unwrap();
    Value::Value(Box::new(Value::Structure(node)))
}

fn named<'a>(item: i32, label: &'a str) -> Value<'a> {
    node(item, vec![("label", label.into())], vec![])
}

fn rows(children: Vec<Value<'_>>) -> Vec<Row> {
    read(7, &(0, HashMap::new(), children))
}

fn labels(rows: &[Row]) -> Vec<&str> {
    let mut labels = Vec::new();
    for row in rows {
        labels.push(match row {
            Row::Item(Item { label, .. }) | Row::Submenu { label, .. } => label.as_str(),
            Row::Separator => "-",
        });
    }
    labels
}

/// As VS Code and Qt send them.
#[test]
fn a_menu_is_read() {
    let keys = Value::from(vec![vec!["Control", "Shift", "N"]]);
    let rows = rows(vec![node(
        1,
        vec![
            ("label", "_File".into()),
            ("children-display", "submenu".into()),
        ],
        vec![
            node(
                2,
                vec![("label", "New _Window".into()), ("shortcut", keys)],
                vec![],
            ),
            node(3, vec![("type", "separator".into())], vec![]),
            node(
                4,
                vec![
                    ("label", "A_uto Save".into()),
                    ("toggle-type", "checkmark".into()),
                    ("toggle-state", 1.into()),
                    ("enabled", false.into()),
                ],
                vec![],
            ),
            node(
                5,
                vec![
                    ("label", "Recent".into()),
                    ("children-display", "submenu".into()),
                ],
                vec![],
            ),
        ],
    )]);
    let item = |item, label: &str, enabled, checked, keys| {
        let id = ItemId::new(7, item);
        Row::Item(Item {
            id,
            label: label.to_owned(),
            enabled,
            checked,
            keys,
        })
    };
    let submenu = |item, label: &str, rows| Row::Submenu {
        id: ItemId::new(7, item),
        label: label.to_owned(),
        enabled: true,
        rows,
    };
    let keys = Keys {
        ctrl: true,
        shift: true,
        key: "n".to_owned(),
        ..Keys::default()
    };
    let file = Rows::Known(vec![
        item(2, "New Window", true, None, Some(keys)),
        Row::Separator,
        item(4, "Auto Save", false, Some(true), None),
        submenu(5, "Recent", Rows::Waiting),
    ]);
    assert_eq!(rows, [submenu(1, "File", file)]);
}

#[test]
fn words_have_no_marks() {
    for (label, is) in [
        ("_File", "File"),
        ("snake__case", "snake_case"),
        ("End_", "End"),
        (" two\nlines ", "two lines"),
        ("\u{202e}gnp.exe", "gnp.exe"),
    ] {
        assert_eq!(words(label), is);
    }
    assert_eq!(words(&"é".repeat(5000)).chars().count(), LONGEST);
}

/// Lines are between rows that are seen.
#[test]
fn no_line_is_left_over() {
    let line = |i| node(i, vec![("type", "separator".into())], vec![]);
    let hidden = node(
        9,
        vec![("label", "x".into()), ("visible", false.into())],
        vec![],
    );
    let all = vec![
        line(1),
        named(2, "a"),
        line(3),
        hidden,
        line(4),
        named(5, "b"),
        line(6),
    ];
    assert_eq!(labels(&rows(all)), ["a", "-", "b"]);
}

/// Too much of it is cut, and nonsense left out.
#[test]
fn a_hostile_menu_is_cut() {
    let many = (0..5000).map(|i| named(i, "x")).collect();
    let file = rows(vec![node(1, vec![("label", "x".into())], many)]);
    let [Row::Submenu { rows: its, .. }] = &file[..] else {
        panic!("{file:?}");
    };
    assert!(matches!(its, Rows::Known(its) if its.len() == MOST_ITEMS - 1));
    let many = (0..5000).map(|i| named(i, "x")).collect();
    assert_eq!(rows(many).len(), MOST_TITLES);

    let mut deep = named(0, "x");
    for i in 1..20 {
        deep = node(i, vec![("label", "x".into())], vec![deep]);
    }
    let mut depth = 0;
    let mut at = rows(vec![deep]);
    while let Some(Row::Submenu { rows, .. }) = at.pop() {
        depth += 1;
        at = match rows {
            Rows::Known(rows) => rows,
            Rows::Waiting | Rows::Silent => Vec::new(),
        };
    }
    assert_eq!(depth, DEEPEST);

    let nonsense = vec![
        Value::from(3),
        node(1, vec![], vec![]),
        node(2, vec![("label", 5.into())], vec![]),
        node(
            3,
            vec![("label", "ok".into()), ("shortcut", 1.into())],
            vec![],
        ),
        node(
            4,
            vec![
                ("label", "ok".into()),
                ("shortcut", vec![vec!["Control"]].into()),
            ],
            vec![],
        ),
    ];
    let rows = rows(nonsense);
    assert_eq!(labels(&rows), ["ok", "ok"]);
    assert!(
        rows.iter()
            .all(|r| matches!(r, Row::Item(Item { keys: None, .. })))
    );
}
