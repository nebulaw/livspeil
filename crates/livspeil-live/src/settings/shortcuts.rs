// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The desktop's shortcuts: each action by its words, in groups, with a key
//! recorder that shows its keys. A click on the keys and the new ones
//! pressed change them; Delete or Backspace while it records removes them;
//! reset puts the default back, and Restore Defaults every one. Keys
//! another action has are not taken: the row says which action has them.
//!
//! The recorders are made once, when the app starts, each bound to a model
//! that follows the keymap file; a change the person records is written to
//! `keymap.toml` through the store ([`super::bindings`] says what the file
//! becomes), checked by `Keymap::parse`. A refused change springs back.

use std::rc::Rc;

use livspeil_settings::{Setting, Value};
use livspeil_ui_core::{App, Element, Keymap, Keystroke, Model, View, div, text};
use livspeil_ui_layout::style::LengthPercentage;
use livspeil_ui_theme::Theme;
use livspeil_ui_widgets::{
    Button, IconButton, IconSize, KeyRecorder, format_keystroke_as, keymap as widget_keymap,
};

use super::bindings::{self, Change, Pairs, Taken};
use super::look::{body, hair, note, separator, sizes, small};
use super::rows::{RowCx, row_frame};
use super::values::Values;
use crate::builtin::Home;
use crate::keys;

/// The key of the shortcuts' setting.
const SHORTCUTS: &str = "keys.shortcuts";

/// The groups the shortcuts are listed in, in order: a heading, and the
/// prefixes of the actions it holds. An action no group holds is in the
/// first.
const GROUPS: [(&str, &[&str]); 4] = [
    (
        "Windows",
        &[
            "desk.fill",
            "desk.full",
            "desk.min",
            "desk.close",
            "desk.float",
            "desk.focus.",
            "desk.move.",
            "desk.cycle",
        ],
    ),
    ("Arrange", &["desk.arrange.", "desk.resize."]),
    (
        "Workspaces",
        &["desk.workspace", "desk.to_workspace.", "desk.layout."],
    ),
    ("Launcher and session", &["desk.launch", "desk.quit"]),
];

/// One action's shortcut: its model and its recorder.
struct Row {
    action: &'static str,
    keys: Model<Option<Keystroke>>,
    recorder: View<KeyRecorder>,
}

/// The shortcuts' recorders, made once, and the last refusal.
pub(super) struct Shortcuts {
    /// The keymap's bindings' setting, which the schema has.
    setting: Option<&'static Setting>,
    /// The keymap Live starts with in this host, before the file.
    defaults: Keymap,
    rows: Vec<Row>,
    /// The last change refused: the action, and the one that has the keys.
    refused: Model<Option<(&'static str, Rc<str>)>>,
}

impl Shortcuts {
    /// A recorder for each of the desktop's actions in this host, showing
    /// `values` and following them from now on.
    pub(super) fn make(home: &mut Home<'_>, values: Model<Values>) -> Rc<Shortcuts> {
        let setting = livspeil_settings::setting(SHORTCUTS);
        let desktop = keys::host_keymap(home.host);
        let mut defaults = Keymap::defaults();
        defaults.extend(&widget_keymap());
        defaults.extend(&desktop);
        let file = file(values.read(home.app), setting);
        let now = bindings::effective(&defaults, &file);
        let actions = keys::actions()
            .filter(|a| a.starts_with("desk.") && bindings::keys_of(&desktop, a).is_some());
        let rows: Vec<Row> = actions
            .map(|action| {
                let keys = home.app.new_model(bindings::keys_of(&now, action));
                let recorder = KeyRecorder::new(keys)
                    .label(words(action))
                    .name(format!("keys:{action}"));
                let recorder = home.app.new_view(recorder);
                home.own(keys.id());
                home.own(recorder.id());
                Row {
                    action,
                    keys,
                    recorder,
                }
            })
            .collect();
        let refused = home.app.new_model(None);
        home.own(refused.id());
        let shortcuts = Rc::new(Shortcuts {
            setting,
            defaults,
            rows,
            refused,
        });
        for row in &shortcuts.rows {
            let (writing, action, model) = (Rc::clone(&shortcuts), row.action, row.keys);
            let _ = home.app.observe(model.id(), move |app| {
                let keys = *model.read(app);
                let change = keys.map_or(Change::Remove, Change::To);
                writing.change(app, values, action, change);
            });
        }
        let following = Rc::clone(&shortcuts);
        let _ = home
            .app
            .observe(values.id(), move |app| following.follow(app, values));
        shortcuts
    }

    /// Every recorder shows the keys the file gives its action now.
    fn follow(&self, app: &mut App, values: Model<Values>) {
        let now = self.now(app, values);
        for row in &self.rows {
            let keys = bindings::keys_of(&now, row.action);
            row.keys.update(app, |held, cx| {
                if *held != keys {
                    *held = keys;
                    cx.notify();
                }
            });
        }
    }

    /// The keymap in effect, as the file says it.
    fn now(&self, app: &App, values: Model<Values>) -> Keymap {
        let file = file(values.read(app), self.setting);
        bindings::effective(&self.defaults, &file)
    }

    /// Change `action`'s shortcut as `change` says, unless it is what the
    /// file says already; keys another action has are refused.
    fn change(&self, app: &mut App, values: Model<Values>, action: &'static str, change: Change) {
        let file = file(values.read(app), self.setting);
        let now = bindings::effective(&self.defaults, &file);
        if let Change::To(keys) = change
            && bindings::keys_of(&now, action) == Some(keys)
        {
            return;
        }
        if change == Change::Remove && bindings::keys_of(&now, action).is_none() {
            return;
        }
        let refusal = match bindings::change(&self.defaults, &file, action, change) {
            Ok(new) => {
                self.write(app, values, new);
                None
            }
            Err(Taken(other)) => Some((action, other)),
        };
        self.refused.update(app, |r, cx| {
            *r = refusal;
            cx.notify();
        });
        self.follow(app, values);
    }

    /// Every shortcut back at its default.
    fn restore(&self, app: &mut App, values: Model<Values>) {
        let file = file(values.read(app), self.setting);
        let actions = self.rows.iter().map(|r| r.action);
        let new = bindings::restore(&self.defaults, &file, actions);
        self.write(app, values, new);
        self.refused.update(app, |r, cx| {
            *r = None;
            cx.notify();
        });
    }

    /// Write `pairs` as the file's bindings.
    fn write(&self, app: &mut App, values: Model<Values>, pairs: Pairs) {
        let Some(setting) = self.setting else {
            return;
        };
        values.update(app, |values, cx| {
            values.set(setting, &Value::Table(pairs));
            cx.notify();
        });
    }
}

/// The bindings the file of `setting` holds.
fn file(values: &Values, setting: Option<&'static Setting>) -> Pairs {
    pairs(setting.and_then(|s| values.get(s)))
}

/// The bindings a `[bindings]` value holds.
fn pairs(value: Option<Value>) -> Pairs {
    match value {
        Some(Value::Table(pairs)) => pairs,
        _ => Vec::new(),
    }
}

/// The words of `action`, its name when it has none.
fn words(action: &str) -> String {
    keys::words(action).map_or_else(|| action.to_owned(), str::to_owned)
}

/// The group `action` is in.
fn group_of(action: &str) -> usize {
    let holds = |(_, prefixes): &(&str, &[&str])| prefixes.iter().any(|p| action.starts_with(p));
    GROUPS.iter().position(holds).unwrap_or(0)
}

/// The shortcuts' list: its groups, a row per action, Restore Defaults.
pub(super) fn shortcuts_list(cx: &RowCx<'_>, setting: &'static Setting) -> Element {
    let theme = cx.theme;
    let c = theme.colors();
    let shortcuts = &cx.shared.shortcuts;
    let values = cx.shared.values.read(cx.app);
    let file = pairs(values.get(setting));
    let mut list = div()
        .key(format!("list:{}", setting.key))
        .name("shortcuts-list")
        .flex_col()
        .w_full()
        .bg(c.surface[1])
        .border(1.0, hair(theme))
        .rounded(theme.tokens.radii.md);
    for (group, (heading, _)) in GROUPS.iter().enumerate() {
        let rows: Vec<&Row> = shortcuts
            .rows
            .iter()
            .filter(|r| group_of(r.action) == group)
            .collect();
        if rows.is_empty() {
            continue;
        }
        list = list.child(subheading(heading, theme));
        for (index, row) in rows.into_iter().enumerate() {
            if index > 0 {
                list = list.child(separator(theme));
            }
            list = list.child(shortcut_row(cx, row, &file));
        }
    }
    if let Some(refused) = values.note(setting) {
        list = list.child(row_frame("shortcuts-refused", theme).child(note(
            refused.to_owned(),
            c.danger,
            theme,
        )));
    }
    let any = shortcuts
        .rows
        .iter()
        .any(|r| bindings::changed(&shortcuts.defaults, &file, r.action));
    list.child(div().h(1.0).w_full().bg(hair(theme)))
        .child(restore_bar(cx, any))
}

/// A group's heading inside the list.
fn subheading(words: &str, theme: &Theme) -> Element {
    div()
        .key(format!("group:{words}"))
        .flex_row()
        .w_full()
        .style(|s| {
            s.padding.left = LengthPercentage::length(sizes(theme).row_inset);
            s.padding.top = LengthPercentage::length(10.0);
            s.padding.bottom = LengthPercentage::length(2.0);
        })
        .child(
            text(words.to_owned())
                .font_size(small(theme))
                .font_weight(600.0)
                .text_color(theme.colors().text_tertiary),
        )
}

/// The row of `row`'s action: its words, and its keys.
fn shortcut_row(cx: &RowCx<'_>, row: &Row, file: &[(String, Value)]) -> Element {
    let theme = cx.theme;
    let c = theme.colors();
    let shortcuts = &cx.shared.shortcuts;
    let mut words_part = div()
        .key("words")
        .flex_col()
        .grow()
        .gap(2.0)
        .child(body(words(row.action), theme));
    if cx.shared.nav.read(cx.app).show_keys() {
        words_part = words_part.child(note(row.action, c.text_tertiary, theme).key("keys"));
    }
    if let Some((_, other)) = shortcuts
        .refused
        .read(cx.app)
        .as_ref()
        .filter(|(action, _)| *action == row.action)
    {
        let taken = format!("{} has these keys. Choose others.", words(other));
        words_part = words_part.child(note(taken, c.danger, theme).key("taken"));
    }
    let mut trailing = div().key("trailing").flex_row().items_center().gap(8.0);
    if bindings::changed(&shortcuts.defaults, file, row.action) {
        let default = bindings::keys_of(&shortcuts.defaults, row.action)
            .map(|k| format_keystroke_as(&k, cx.app.key_labels()))
            .unwrap_or_else(|| "none".to_owned());
        let (shared, action) = (cx.shared.clone(), row.action);
        trailing = trailing.child(
            IconButton::new("basic/bx-rotate-ccw", format!("Reset to {default}"))
                .size(IconSize::S14)
                .quiet()
                .on_click(move |_, cx| {
                    let values = shared.values;
                    shared.shortcuts.change(cx, values, action, Change::Reset);
                })
                .render(theme)
                .key("reset"),
        );
    }
    trailing = trailing.child(Element::view(&row.recorder));
    row_frame(&format!("shortcut:{}", row.action), theme)
        .child(words_part)
        .child(trailing)
}

/// Restore Defaults, at the list's trailing side.
fn restore_bar(cx: &RowCx<'_>, any: bool) -> Element {
    let shared = cx.shared.clone();
    div()
        .key("bar")
        .flex_row()
        .w_full()
        .px(10.0)
        .py(8.0)
        .child(div().grow())
        .child(
            Button::new("Restore Defaults")
                .disabled(!any)
                .on_click(move |_, cx| {
                    let values = shared.values;
                    shared.shortcuts.restore(cx, values);
                })
                .render(cx.theme)
                .key("restore"),
        )
}
