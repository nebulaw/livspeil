// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The desktop: windows, the dock and the launcher, notifications.

use super::{menu, pick, slider, stepper, switch};
use crate::schema::{File, Group, Kind, ListOf, Pane, Row, Section, Setting, Unit};

pub(super) const WINDOWS: Pane = Pane {
    id: "windows",
    label: "Desktop & Windows",
    icon: "layout",
    group: Group::Desktop,
    intro: Some("Where windows open, and rules for particular apps."),
    host_note: None,
    plan: None,
    sections: &[
        Section {
            title: Some("Windows"),
            rows: &[
                Row::Setting(Setting {
                    synonyms: "placement position",
                    ..Setting::stored(
                        File::Rules,
                        "rules.open_position",
                        &["open_position"],
                        "New windows open",
                        menu(
                            "centre",
                            &[
                                pick("centre", "In the centre"),
                                pick("remembered", "Where the app's window was"),
                            ],
                        ),
                    )
                }),
                Row::Setting(Setting {
                    description: Some(
                        "A window opens at the size its app's last floating window had.",
                    ),
                    ..Setting::stored(
                        File::Rules,
                        "rules.remember_size",
                        &["remember_size"],
                        "Remember each app's size",
                        switch(true),
                    )
                }),
                Row::Setting(Setting {
                    description: Some("Where arrange and close are in a window's bar."),
                    synonyms: "title bar close maximize left right",
                    ..Setting::stored(
                        File::Rules,
                        "rules.window.buttons",
                        &["window", "buttons"],
                        "Window buttons",
                        menu(
                            "trailing",
                            &[
                                pick("trailing", "At the end"),
                                pick("leading", "At the start"),
                            ],
                        ),
                    )
                }),
                Row::Setting(Setting {
                    description: Some(
                        "How long the pointer rests on a window's arrange button before its menu opens.",
                    ),
                    synonyms: "hover tiling menu",
                    ..Setting::stored(
                        File::Rules,
                        "rules.arrange_menu_delay",
                        &["arrange_menu_delay"],
                        "Arrange menu delay",
                        slider(
                            0.7,
                            (0.0, 2.0, 0.1),
                            Unit::Seconds,
                            Some(("At once", "2 s")),
                            &[0.7],
                        ),
                    )
                }),
            ],
            footnote: None,
        },
        Section {
            title: Some("Window rules"),
            rows: &[Row::Setting(Setting::stored(
                File::Rules,
                "rules.rule",
                &["rule"],
                "Window rules",
                Kind::List(ListOf::Tables),
            ))],
            footnote: Some(
                "Every rule that matches applies, top to bottom, a later one winning. Use * for any text and ? for one character.",
            ),
        },
    ],
};

/// A size in pixels on a slider of whole pixels.
const fn pixels(
    default: f64,
    (min, max, step): (f64, f64, f64),
    ends: (&'static str, &'static str),
) -> Kind {
    slider(default, (min, max, step), Unit::Px, Some(ends), &[])
}

pub(super) const DOCK: Pane = Pane {
    id: "dock",
    label: "Dock & Launcher",
    icon: "dock-bottom",
    group: Group::Desktop,
    intro: Some("The dock at the bottom of the screen, and the launcher."),
    host_note: None,
    plan: None,
    sections: &[
        Section {
            title: Some("Dock"),
            rows: &[
                Row::Setting(Setting {
                    synonyms: "icon size",
                    ..Setting::stored(
                        File::Theme,
                        "theme.components.dock.icon_size",
                        &["components", "dock", "icon_size"],
                        "Size",
                        pixels(44.0, (16.0, 128.0, 1.0), ("Small", "Large")),
                    )
                }),
                Row::Setting(Setting::stored(
                    File::Theme,
                    "theme.components.dock.gap",
                    &["components", "dock", "gap"],
                    "Spacing",
                    pixels(7.0, (0.0, 24.0, 1.0), ("Tight", "Loose")),
                )),
                Row::Setting(Setting::stored(
                    File::Theme,
                    "theme.components.dock.columns",
                    &["components", "dock", "columns"],
                    "Apps in a row of the board",
                    stepper(8.0, 3.0, 24.0),
                )),
                Row::Setting(Setting {
                    description: Some("More apps scroll."),
                    ..Setting::stored(
                        File::Theme,
                        "theme.components.dock.rows",
                        &["components", "dock", "rows"],
                        "Rows of the board",
                        stepper(6.0, 1.0, 24.0),
                    )
                }),
            ],
            footnote: None,
        },
        Section {
            title: Some("Launcher"),
            rows: &[
                Row::Setting(Setting {
                    synonyms: "search spotlight",
                    ..Setting::stored(
                        File::Theme,
                        "theme.components.launcher.width",
                        &["components", "launcher", "width"],
                        "Width",
                        pixels(680.0, (400.0, 1200.0, 10.0), ("Narrow", "Wide")),
                    )
                }),
                Row::Setting(Setting {
                    description: Some("More results scroll."),
                    ..Setting::stored(
                        File::Theme,
                        "theme.components.launcher.rows",
                        &["components", "launcher", "rows"],
                        "Rows shown",
                        stepper(8.0, 1.0, 20.0),
                    )
                }),
                Row::Setting(Setting::stored(
                    File::Theme,
                    "theme.components.launcher.dim",
                    &["components", "launcher", "dim"],
                    "Dim the screen behind",
                    slider(
                        0.0,
                        (0.0, 1.0, 0.05),
                        Unit::Fraction,
                        Some(("Not at all", "Black")),
                        &[],
                    ),
                )),
            ],
            footnote: None,
        },
    ],
};

pub(super) const NOTIFICATIONS: Pane = Pane {
    id: "notifications",
    label: "Notifications",
    icon: "bell",
    group: Group::Desktop,
    intro: Some("How notifications look at the bottom right of the screen."),
    host_note: None,
    plan: None,
    sections: &[
        Section {
            title: None,
            rows: &[
                Row::Setting(Setting::stored(
                    File::Theme,
                    "theme.components.toast.width",
                    &["components", "toast", "width"],
                    "Width",
                    pixels(340.0, (240.0, 600.0, 10.0), ("Narrow", "Wide")),
                )),
                Row::Setting(Setting {
                    description: Some(
                        "An icon beside the words that says what the notification is about.",
                    ),
                    ..Setting::stored(
                        File::Theme,
                        "theme.components.toast.icon",
                        &["components", "toast", "icon"],
                        "Show what it's about",
                        switch(true),
                    )
                }),
            ],
            footnote: None,
        },
        Section {
            title: Some("Focus"),
            rows: &[
                Row::Setting(Setting {
                    description: Some("Notifications wait in the list without showing."),
                    synonyms: "dnd silence",
                    ..Setting::planned(
                        "F14.4",
                        "notifications.do_not_disturb",
                        "Do not disturb",
                        switch(false),
                    )
                }),
                Row::Setting(Setting::planned(
                    "F14.4",
                    "notifications.group",
                    "Group by app",
                    switch(true),
                )),
            ],
            footnote: None,
        },
    ],
};
