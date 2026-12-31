// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The machine's services and its accounts: designed, not built yet. Their
//! settings come from the system's own services on Linux, so they apply on
//! the seat only once built.

use super::{menu, pick, segments, slider, switch};
use crate::schema::{Group, Kind, ListOf, Pane, Row, Section, Setting, Unit};

/// Why the services cannot change in a window.
const SERVICES: &str = "These come from the machine's own services on Linux, so they can't change in a window on macOS.";

/// Status and controls (F14.3) build the services' panes.
const STATUS: &str = "F14.3";

/// Accounts and logging in (F14.6) build the accounts' pane.
const ACCOUNTS: &str = "F14.6";

/// A level from 0 to 100 percent.
const fn level(default: f64) -> Kind {
    slider(default, (0.0, 100.0, 1.0), Unit::Percent, None, &[])
}

pub(super) const SOUND: Pane = Pane {
    id: "sound",
    label: "Sound",
    icon: "volume-full",
    group: Group::Services,
    intro: Some("Output, input and the volume."),
    host_note: Some(SERVICES),
    plan: Some(STATUS),
    sections: &[
        Section {
            title: Some("Output"),
            rows: &[
                Row::Setting(Setting::planned(
                    STATUS,
                    "sound.output.volume",
                    "Volume",
                    level(60.0),
                )),
                Row::Setting(Setting::planned(
                    STATUS,
                    "sound.output.device",
                    "Play sound through",
                    menu(
                        "speakers",
                        &[
                            pick("speakers", "Speakers"),
                            pick("headphones", "Headphones"),
                            pick("hdmi", "HDMI display"),
                        ],
                    ),
                )),
                Row::Setting(Setting::planned(
                    STATUS,
                    "sound.output.mute",
                    "Mute",
                    switch(false),
                )),
            ],
            footnote: None,
        },
        Section {
            title: Some("Input"),
            rows: &[
                Row::Setting(Setting::planned(
                    STATUS,
                    "sound.input.device",
                    "Microphone",
                    menu(
                        "builtin",
                        &[
                            pick("builtin", "Built-in microphone"),
                            pick("headset", "Headset"),
                        ],
                    ),
                )),
                Row::Setting(Setting::planned(
                    STATUS,
                    "sound.input.level",
                    "Input level",
                    level(70.0),
                )),
            ],
            footnote: None,
        },
    ],
};

pub(super) const NETWORK: Pane = Pane {
    id: "network",
    label: "Wi-Fi & Network",
    icon: "wifi",
    group: Group::Services,
    intro: Some("The networks this machine joins."),
    host_note: Some(SERVICES),
    plan: Some(STATUS),
    sections: &[Section {
        title: None,
        rows: &[
            Row::Setting(Setting {
                synonyms: "wireless internet",
                ..Setting::planned(STATUS, "network.wifi", "Wi-Fi", switch(true))
            }),
            Row::Setting(Setting::planned(
                STATUS,
                "network.current",
                "Connected to",
                Kind::Info,
            )),
            Row::Setting(Setting::planned(
                STATUS,
                "network.ask",
                "Ask to join new networks",
                switch(false),
            )),
        ],
        footnote: None,
    }],
};

pub(super) const BLUETOOTH: Pane = Pane {
    id: "bluetooth",
    label: "Bluetooth",
    icon: "bluetooth",
    group: Group::Services,
    intro: Some("Devices nearby: headphones, keyboards, controllers."),
    host_note: Some(SERVICES),
    plan: Some(STATUS),
    sections: &[Section {
        title: None,
        rows: &[
            Row::Setting(Setting::planned(
                STATUS,
                "bluetooth.on",
                "Bluetooth",
                switch(true),
            )),
            Row::Setting(Setting::planned(
                STATUS,
                "bluetooth.devices",
                "Devices",
                Kind::List(ListOf::Tables),
            )),
        ],
        footnote: None,
    }],
};

pub(super) const POWER: Pane = Pane {
    id: "power",
    label: "Battery & Power",
    icon: "battery",
    group: Group::Services,
    intro: Some("Power use, sleep and the battery."),
    host_note: Some(SERVICES),
    plan: Some(STATUS),
    sections: &[Section {
        title: None,
        rows: &[
            Row::Setting(Setting::planned(
                STATUS,
                "power.mode",
                "Power mode",
                segments(
                    "balanced",
                    &[
                        pick("saver", "Saver"),
                        pick("balanced", "Balanced"),
                        pick("performance", "Performance"),
                    ],
                ),
            )),
            Row::Setting(Setting::planned(
                STATUS,
                "power.percentage",
                "Show battery percentage",
                switch(true),
            )),
            Row::Setting(Setting::planned(
                STATUS,
                "power.screen_off",
                "Turn the screen off after",
                menu(
                    "10",
                    &[
                        pick("5", "5 minutes"),
                        pick("10", "10 minutes"),
                        pick("30", "30 minutes"),
                        pick("never", "Never"),
                    ],
                ),
            )),
        ],
        footnote: None,
    }],
};

pub(super) const USERS: Pane = Pane {
    id: "users",
    label: "Users & Accounts",
    icon: "user",
    group: Group::Services,
    intro: Some("Who can log in, and the lock screen."),
    host_note: Some(
        "Accounts belong to the system on Linux, so they can't change in a window on macOS.",
    ),
    plan: Some(ACCOUNTS),
    sections: &[
        Section {
            title: Some("Users"),
            rows: &[
                Row::Setting(Setting::planned(
                    ACCOUNTS,
                    "users.owner",
                    "Owner",
                    Kind::Info,
                )),
                Row::Setting(Setting::planned(
                    ACCOUNTS,
                    "users.add",
                    "Add a user",
                    Kind::Action {
                        label: "Add User…"
                    },
                )),
            ],
            footnote: None,
        },
        Section {
            title: Some("Lock screen"),
            rows: &[
                Row::Setting(Setting::planned(
                    ACCOUNTS,
                    "lock.after",
                    "Lock after the screen turns off",
                    menu(
                        "now",
                        &[
                            pick("now", "At once"),
                            pick("1", "After 1 minute"),
                            pick("5", "After 5 minutes"),
                        ],
                    ),
                )),
                Row::Setting(Setting {
                    description: Some("A personal touch. It never unlocks anything."),
                    ..Setting::planned(
                        ACCOUNTS,
                        "lock.signature",
                        "Show my signature on the login screen",
                        switch(false),
                    )
                }),
            ],
            footnote: None,
        },
    ],
};
