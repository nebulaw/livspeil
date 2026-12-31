// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Every setting, in the panes of the Settings app, in the order and with
//! the words of the owner's approved design (December 31).
//!
//! A setting is written once, in the row of the one pane that holds it;
//! another pane that mentions it holds a [`Row::Link`] to it.

mod desktop;
mod devices;
mod look;
mod services;

use crate::schema::{
    ChoiceStyle, Control, Group, Kind, Lit, Pane, Pick, Row, Scale, Setting, Unit,
};

/// The panes, in the sidebar's order: the devices, look and feel, the
/// desktop, the services, then About.
pub const PANES: &[Pane] = &[
    devices::DISPLAYS,
    devices::POINTER,
    devices::KEYBOARD,
    look::APPEARANCE,
    look::MOTION,
    look::ACCESSIBILITY,
    desktop::WINDOWS,
    desktop::DOCK,
    desktop::NOTIFICATIONS,
    services::SOUND,
    services::NETWORK,
    services::BLUETOOTH,
    services::POWER,
    services::USERS,
    ABOUT,
];

/// The release, where settings live, export, import and resetting
/// everything (A132): drawn by the app, with no rows of settings.
const ABOUT: Pane = Pane {
    id: "about",
    label: "About",
    icon: "info-circle",
    group: Group::About,
    intro: None,
    host_note: None,
    plan: None,
    sections: &[],
};

/// What a row of a part not built yet says, by its deliverable.
const PLANS: &[(&str, &str)] = &[
    (
        "F14.3",
        "Designed, not built yet: comes with status and controls (F14.3).",
    ),
    (
        "F14.4",
        "Designed, not built yet: comes with notifications (F14.4).",
    ),
    (
        "F14.6",
        "Designed, not built yet: comes with accounts and logging in (F14.6).",
    ),
];

/// The note for what `plan` builds, as a row or a pane shows it.
#[must_use]
pub fn plan_note(plan: &str) -> Option<&'static str> {
    PLANS
        .iter()
        .find(|(id, _)| *id == plan)
        .map(|(_, note)| *note)
}

/// Every setting, in the panes' order.
pub fn settings() -> impl Iterator<Item = &'static Setting> {
    PANES.iter().flat_map(Pane::settings)
}

/// The setting with dotted key `key`.
#[must_use]
pub fn setting(key: &str) -> Option<&'static Setting> {
    settings().find(|s| s.key == key)
}

/// The pane with id `id`.
#[must_use]
pub fn pane(id: &str) -> Option<&'static Pane> {
    PANES.iter().find(|p| p.id == id)
}

/// The pane that holds the setting with key `key`.
#[must_use]
pub fn pane_of(key: &str) -> Option<&'static Pane> {
    PANES.iter().find(|p| p.settings().any(|s| s.key == key))
}

/// A row that leads to `key`, kept in pane `pane`.
const fn link(key: &'static str, label: &'static str, pane: &'static str) -> Row {
    Row::Link { key, label, pane }
}

/// An option written as a string.
const fn pick(value: &'static str, label: &'static str) -> Pick {
    Pick {
        value: Lit::Text(value),
        label,
        description: None,
    }
}

/// A switch.
const fn switch(default: bool) -> Kind {
    Kind::Switch { default }
}

/// A choice in a pop-up menu, its default written as a string.
const fn menu(default: &'static str, options: &'static [Pick]) -> Kind {
    Kind::Choice {
        default: Lit::Text(default),
        options,
        style: ChoiceStyle::Menu,
    }
}

/// A choice in a row of segments, its default written as a string.
const fn segments(default: &'static str, options: &'static [Pick]) -> Kind {
    Kind::Choice {
        default: Lit::Text(default),
        options,
        style: ChoiceStyle::Segments,
    }
}

/// A number on a slider of even steps.
const fn slider(
    default: f64,
    (min, max, step): (f64, f64, f64),
    unit: Unit,
    ends: Option<(&'static str, &'static str)>,
    ticks: &'static [f64],
) -> Kind {
    Kind::Number {
        default,
        min,
        max,
        step: Some(step),
        scale: Scale::Linear,
        unit,
        control: Control::Slider { ends, ticks },
    }
}

/// A factor on a logarithmic slider with any value, marked at 1.
const fn factor((min, max): (f64, f64), ends: (&'static str, &'static str)) -> Kind {
    Kind::Number {
        default: 1.0,
        min,
        max,
        step: None,
        scale: Scale::Log,
        unit: Unit::Times,
        control: Control::Slider {
            ends: Some(ends),
            ticks: &[1.0],
        },
    }
}

/// A count on a stepper.
const fn stepper(default: f64, min: f64, max: f64) -> Kind {
    Kind::Number {
        default,
        min,
        max,
        step: Some(1.0),
        scale: Scale::Linear,
        unit: Unit::Plain,
        control: Control::Stepper,
    }
}
