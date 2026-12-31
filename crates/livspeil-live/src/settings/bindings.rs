// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The desktop's shortcuts as Settings changes them: the bindings of
//! `keymap.toml`'s `[bindings]` over the keymap Live starts with.
//!
//! A later binding wins, so the file changes a shortcut by binding the new
//! keys to the action and the action's default keys to
//! [`actions::NONE`](livspeil_ui_core::actions::NONE), which takes them
//! from it. Removing a shortcut binds only its default keys to nothing;
//! reset removes what the file says about the action. Keys another action
//! has are not taken: the change is refused, naming that action.

use std::rc::Rc;

use livspeil_settings::Value;
use livspeil_ui_core::{Keymap, Keystroke, actions::NONE};

/// A file's bindings: its keys as written, and each one's action.
pub(super) type Pairs = Vec<(String, Value)>;

/// A change to one action's shortcut.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Change {
    /// These keys, instead of the ones it has.
    To(Keystroke),
    /// No keys.
    Remove,
    /// Its default keys again.
    Reset,
}

/// The keys asked for are another action's.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Taken(pub(super) Rc<str>);

/// The keymap in effect: `defaults`, then the file's bindings.
pub(super) fn effective(defaults: &Keymap, file: &[(String, Value)]) -> Keymap {
    let mut keymap = defaults.clone();
    for (keys, action) in file {
        if let (Some(keystroke), Value::Text(action)) = (parse(keys), action) {
            keymap.bind(keystroke, action, None);
        }
    }
    keymap
}

/// The keys that give `action` in `keymap`: the last ones bound to it that
/// still do.
pub(super) fn keys_of(keymap: &Keymap, action: &str) -> Option<Keystroke> {
    let bound = keymap.bindings().iter().rev();
    let own = bound.filter(|b| b.context.is_none() && &*b.action == action);
    own.map(|b| b.keystroke)
        .find(|k| keymap.action_for(k, &[]).as_deref() == Some(action))
}

/// Whether the file says anything about `action`: keys of its own, or its
/// default keys taken from it.
pub(super) fn changed(defaults: &Keymap, file: &[(String, Value)], action: &str) -> bool {
    let own = default_keys(defaults, action);
    file.iter().any(|(keys, a)| {
        is(a, action) || (is(a, NONE) && parse(keys).is_some_and(|k| own.contains(&k)))
    })
}

/// The file's bindings after `change` to `action`'s shortcut.
///
/// # Errors
/// The keys `change` gives `action` are another action's.
pub(super) fn change(
    defaults: &Keymap,
    file: &[(String, Value)],
    action: &str,
    change: Change,
) -> Result<Pairs, Taken> {
    let own = default_keys(defaults, action);
    let mut pairs: Pairs = file
        .iter()
        .filter(|(_, a)| !is(a, action))
        .cloned()
        .collect();
    match change {
        Change::To(keys) => {
            if let Some(other) = holder(&effective(defaults, file), &keys, action) {
                return Err(Taken(other));
            }
            pairs.retain(|(k, _)| parse(k) != Some(keys));
            for old in own.iter().filter(|k| **k != keys) {
                unbind(&mut pairs, *old);
            }
            if !own.contains(&keys) {
                pairs.push((keys.to_string(), Value::Text(action.to_owned())));
            }
        }
        Change::Remove => {
            for old in &own {
                unbind(&mut pairs, *old);
            }
        }
        Change::Reset => {
            pairs.retain(|(k, a)| !(is(a, NONE) && parse(k).is_some_and(|k| own.contains(&k))));
            let after = effective(defaults, &pairs);
            if let Some(other) = own.iter().find_map(|k| holder(&after, k, action)) {
                return Err(Taken(other));
            }
        }
    }
    Ok(pairs)
}

/// The file's bindings with every action of `actions` back at its
/// defaults; the person's other bindings stay.
pub(super) fn restore<'a>(
    defaults: &Keymap,
    file: &[(String, Value)],
    actions: impl IntoIterator<Item = &'a str>,
) -> Pairs {
    let actions: Vec<&str> = actions.into_iter().collect();
    let own: Vec<Keystroke> = actions
        .iter()
        .flat_map(|a| default_keys(defaults, a))
        .collect();
    let ours = |keys: &str, a: &Value| {
        actions.iter().any(|action| is(a, action))
            || (is(a, NONE) && parse(keys).is_some_and(|k| own.contains(&k)))
    };
    file.iter().filter(|(k, a)| !ours(k, a)).cloned().collect()
}

/// The action other than `action` and nothing that `keys` give in
/// `keymap`.
fn holder(keymap: &Keymap, keys: &Keystroke, action: &str) -> Option<Rc<str>> {
    keymap
        .action_for(keys, &[])
        .filter(|other| &**other != action && &**other != NONE)
}

/// The keys `defaults` give `action`.
fn default_keys(defaults: &Keymap, action: &str) -> Vec<Keystroke> {
    let own = defaults
        .bindings()
        .iter()
        .filter(|b| b.context.is_none() && &*b.action == action);
    own.map(|b| b.keystroke)
        .filter(|k| defaults.action_for(k, &[]).as_deref() == Some(action))
        .collect()
}

/// Take `keys` from what the defaults give them, unless the file binds
/// them already.
fn unbind(pairs: &mut Pairs, keys: Keystroke) {
    if !pairs.iter().any(|(k, _)| parse(k) == Some(keys)) {
        pairs.push((keys.to_string(), Value::Text(NONE.to_owned())));
    }
}

/// Whether the action `value` is `action`.
fn is(value: &Value, action: &str) -> bool {
    matches!(value, Value::Text(a) if a == action)
}

fn parse(keys: &str) -> Option<Keystroke> {
    Keystroke::parse(keys).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn defaults() -> Keymap {
        let mut keymap = Keymap::default();
        for (keys, action) in [("alt-f", "desk.fill"), ("alt-q", "desk.close")] {
            keymap.bind(Keystroke::parse(keys).unwrap(), action, None);
        }
        keymap
    }

    fn k(keys: &str) -> Keystroke {
        Keystroke::parse(keys).unwrap()
    }

    fn pair(keys: &str, action: &str) -> (String, Value) {
        (keys.to_owned(), Value::Text(action.to_owned()))
    }

    #[test]
    fn new_keys_take_the_old_ones_from_the_action() {
        let d = defaults();
        let file = change(&d, &[], "desk.fill", Change::To(k("alt-g"))).unwrap();
        assert_eq!(file, vec![pair("alt-f", NONE), pair("alt-g", "desk.fill")]);
        let now = effective(&d, &file);
        assert_eq!(keys_of(&now, "desk.fill"), Some(k("alt-g")));
        assert_eq!(now.action_for(&k("alt-f"), &[]).as_deref(), Some(NONE));
        assert!(changed(&d, &file, "desk.fill"));
        // Back to its own keys: the file says nothing of it.
        let file = change(&d, &file, "desk.fill", Change::To(k("alt-f"))).unwrap();
        assert_eq!(file, Vec::new());
    }

    #[test]
    fn keys_another_action_has_are_refused_naming_it() {
        let d = defaults();
        assert_eq!(
            change(&d, &[], "desk.fill", Change::To(k("alt-q"))),
            Err(Taken("desk.close".into()))
        );
        // Taken from it first, they are free.
        let file = change(&d, &[], "desk.close", Change::Remove).unwrap();
        assert_eq!(file, vec![pair("alt-q", NONE)]);
        assert_eq!(keys_of(&effective(&d, &file), "desk.close"), None);
        let file = change(&d, &file, "desk.fill", Change::To(k("alt-q"))).unwrap();
        assert_eq!(
            keys_of(&effective(&d, &file), "desk.fill"),
            Some(k("alt-q"))
        );
    }

    #[test]
    fn reset_removes_what_the_file_says_unless_another_has_the_keys() {
        let d = defaults();
        let mine = vec![pair("ctrl-z", "edit.undo"), pair("alt-f", NONE)];
        let file = change(&d, &mine, "desk.fill", Change::Reset).unwrap();
        assert_eq!(file, vec![pair("ctrl-z", "edit.undo")]);
        let file = change(&d, &[], "desk.close", Change::Remove).unwrap();
        let file = change(&d, &file, "desk.fill", Change::To(k("alt-q"))).unwrap();
        assert_eq!(
            change(&d, &file, "desk.close", Change::Reset),
            Err(Taken("desk.fill".into()))
        );
        let all = restore(&d, &mine, ["desk.fill", "desk.close"]);
        assert_eq!(all, vec![pair("ctrl-z", "edit.undo")]);
    }
}
