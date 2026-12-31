// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The devices: the screen, the pointer and the keyboard.

use super::{factor, menu, pick, segments, slider, switch};
use crate::schema::{
    ChoiceStyle, File, Group, Kind, ListOf, Lit, Pane, Pick, Row, Section, Setting, Unit,
};

pub(super) const DISPLAYS: Pane = Pane {
    id: "displays",
    label: "Displays",
    icon: "desktop",
    group: Group::Devices,
    intro: Some("How big everything is, and how the screen refreshes."),
    host_note: Some(
        "macOS sets this window's display, so the scale, variable refresh and direct scanout apply only when Livspeil runs on the seat.",
    ),
    plan: None,
    sections: &[Section {
        title: Some("Screen"),
        rows: &[
            Row::Setting(Setting {
                description: Some(
                    "Larger makes everything bigger. Automatic picks it from the monitor's size.",
                ),
                synonyms: "resolution size zoom retina hidpi larger text",
                ..Setting::stored(
                    File::Seat,
                    "display.scale",
                    &["scale"],
                    "Scale",
                    Kind::Choice {
                        default: Lit::Text("auto"),
                        options: SCALES,
                        style: ChoiceStyle::Menu,
                    },
                )
            }),
            Row::Setting(Setting {
                description: Some(
                    "Automatic: while a game or video fills the screen and draws steadily.",
                ),
                synonyms: "vrr freesync gsync adaptive sync refresh rate",
                ..Setting::stored(
                    File::Seat,
                    "display.vrr",
                    &["vrr"],
                    "Variable refresh",
                    menu(
                        "auto",
                        &[
                            pick("auto", "Automatic"),
                            pick("fullscreen", "For fullscreen apps"),
                            pick("off", "Off"),
                        ],
                    ),
                )
            }),
            Row::Setting(Setting {
                description: Some(
                    "A fullscreen game or video goes to the screen without being composed: less latency and less GPU work.",
                ),
                synonyms: "scanout latency fullscreen games",
                ..Setting::stored(
                    File::Seat,
                    "display.scanout",
                    &["scanout"],
                    "Direct to screen",
                    menu(
                        "auto",
                        &[
                            pick("auto", "Automatic"),
                            pick("on", "For every fullscreen app"),
                            pick("off", "Off"),
                        ],
                    ),
                )
            }),
        ],
        footnote: None,
    }],
};

/// The scales offered: automatic, or a factor.
const SCALES: &[Pick] = &[
    pick("auto", "Automatic"),
    scale(1.0, "1×"),
    scale(1.25, "1.25×"),
    scale(1.5, "1.5×"),
    scale(1.75, "1.75×"),
    scale(2.0, "2×"),
    scale(2.5, "2.5×"),
    scale(3.0, "3×"),
];

const fn scale(value: f64, label: &'static str) -> Pick {
    Pick {
        value: Lit::Number(value),
        label,
        description: None,
    }
}

const ACCELERATION: &[Pick] = &[pick("adaptive", "Adaptive"), pick("flat", "Flat")];

/// Pointer speed: -1 to 1, 0 the device's own.
const POINTER_SPEED: Kind = slider(
    0.0,
    (-1.0, 1.0, 0.05),
    Unit::Signed,
    Some(("Slow", "Fast")),
    &[0.0],
);

const SCROLL_SPEED: Kind = factor((0.1, 10.0), ("0.1×", "10×"));

pub(super) const POINTER: Pane = Pane {
    id: "pointer",
    label: "Mouse & Trackpad",
    icon: "mouse",
    group: Group::Devices,
    intro: Some("How the pointer and scrolling follow your hand."),
    host_note: Some(
        "macOS handles the mouse and trackpad in this window. These apply when Livspeil runs on the seat.",
    ),
    plan: None,
    sections: &[
        Section {
            title: Some("Mouse"),
            rows: &[
                Row::Setting(Setting {
                    synonyms: "sensitivity tracking",
                    ..Setting::stored(
                        File::Seat,
                        "mouse.speed",
                        &["mouse", "speed"],
                        "Pointer speed",
                        POINTER_SPEED,
                    )
                }),
                Row::Setting(Setting {
                    description: Some(
                        "Adaptive: faster moves go further. Flat: as far as your hand, at any speed.",
                    ),
                    ..Setting::stored(
                        File::Seat,
                        "mouse.acceleration",
                        &["mouse", "acceleration"],
                        "Acceleration",
                        segments("adaptive", ACCELERATION),
                    )
                }),
                Row::Setting(Setting::stored(
                    File::Seat,
                    "mouse.scroll_speed",
                    &["mouse", "scroll_speed"],
                    "Scrolling speed",
                    SCROLL_SPEED,
                )),
                Row::Setting(Setting {
                    description: Some("Content follows your fingers: scrolling down moves it up."),
                    ..Setting::stored(
                        File::Seat,
                        "mouse.natural_scroll",
                        &["mouse", "natural_scroll"],
                        "Natural scrolling",
                        switch(false),
                    )
                }),
            ],
            footnote: None,
        },
        Section {
            title: Some("Trackpad"),
            rows: &[
                Row::Setting(Setting::stored(
                    File::Seat,
                    "touchpad.speed",
                    &["touchpad", "speed"],
                    "Pointer speed",
                    POINTER_SPEED,
                )),
                Row::Setting(Setting::stored(
                    File::Seat,
                    "touchpad.acceleration",
                    &["touchpad", "acceleration"],
                    "Acceleration",
                    segments("adaptive", ACCELERATION),
                )),
                Row::Setting(Setting::stored(
                    File::Seat,
                    "touchpad.scroll_speed",
                    &["touchpad", "scroll_speed"],
                    "Scrolling speed",
                    SCROLL_SPEED,
                )),
                Row::Setting(Setting::stored(
                    File::Seat,
                    "touchpad.natural_scroll",
                    &["touchpad", "natural_scroll"],
                    "Natural scrolling",
                    switch(false),
                )),
                Row::Setting(Setting {
                    description: Some("A light tap clicks, without pressing the pad down."),
                    ..Setting::stored(
                        File::Seat,
                        "touchpad.tap_to_click",
                        &["touchpad", "tap_to_click"],
                        "Tap to click",
                        switch(true),
                    )
                }),
            ],
            footnote: None,
        },
    ],
};

pub(super) const KEYBOARD: Pane = Pane {
    id: "keyboard",
    label: "Keyboard",
    icon: "keyboard",
    group: Group::Devices,
    intro: Some("The desktop's shortcuts. Click a shortcut, then press the keys you want."),
    host_note: None,
    plan: None,
    sections: &[
        Section {
            title: Some("Desktop key"),
            rows: &[Row::Setting(Setting {
                description: Some(
                    "Every desktop shortcut starts with Super. In a window on macOS it is Option.",
                ),
                ..Setting::fact("keys.desktop", "Desktop key")
            })],
            footnote: None,
        },
        Section {
            title: Some("Shortcuts"),
            rows: &[Row::Setting(Setting::stored(
                File::Keymap,
                "keys.shortcuts",
                &["bindings"],
                "Shortcuts",
                Kind::List(ListOf::Keys),
            ))],
            footnote: Some(
                "Holding keys repeats only focus moves, moves, resizes and workspace steps. Everything else happens once per press.",
            ),
        },
    ],
};
