// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Look and feel: the theme, motion and accessibility.

use super::{factor, link, menu, pick, segments, slider, switch};
use crate::schema::{ChoiceStyle, File, Group, Kind, Lit, Pane, Pick, Row, Section, Setting, Unit};

/// A corner radius in pixels, from square to round.
const fn radius(default: f64, max: f64) -> Kind {
    slider(
        default,
        (0.0, max, 1.0),
        Unit::Px,
        Some(("Square", "Round")),
        &[],
    )
}

pub(super) const APPEARANCE: Pane = Pane {
    id: "appearance",
    label: "Appearance",
    icon: "palette",
    group: Group::LookAndFeel,
    intro: Some("Colours, size and materials. Changes apply as you make them."),
    host_note: None,
    plan: None,
    sections: &[
        Section {
            title: None,
            rows: &[
                Row::Setting(Setting {
                    synonyms: "dark mode light mode theme",
                    ..Setting::stored(
                        File::Theme,
                        "theme.scheme",
                        &["scheme"],
                        "Appearance",
                        Kind::Choice {
                            default: Lit::Text("dark"),
                            options: &[pick("dark", "Dark"), pick("light", "Light")],
                            style: ChoiceStyle::Scheme,
                        },
                    )
                }),
                Row::Setting(Setting {
                    mirrors: &[&["colors", "light", "accent"]],
                    description: Some(
                        "Neutral is near white in dark and near black in light. Livspeil keeps any colour readable against its surfaces.",
                    ),
                    synonyms: "color highlight tint",
                    ..Setting::stored(
                        File::Theme,
                        "theme.accent",
                        &["colors", "dark", "accent"],
                        "Accent colour",
                        Kind::Accent,
                    )
                }),
                Row::Setting(Setting {
                    description: Some("Pro uses smaller text and rows, so more fits."),
                    synonyms: "compact text size rows",
                    ..Setting::stored(
                        File::Theme,
                        "theme.density",
                        &["density"],
                        "Density",
                        segments("simple", &[pick("simple", "Simple"), pick("pro", "Pro")]),
                    )
                }),
            ],
            footnote: None,
        },
        Section {
            title: Some("Font"),
            rows: &[
                Row::Setting(Setting {
                    description: Some("Menus, labels and everything you read."),
                    synonyms: "font typeface family type sans text",
                    ..Setting::stored(
                        File::Theme,
                        "theme.fonts.sans",
                        &["fonts", "sans", "family"],
                        "Interface",
                        Kind::Family { monospaced: false },
                    )
                }),
                Row::Setting(Setting {
                    description: Some("Titles of windows, panes and dialogs."),
                    synonyms: "font typeface family type display titles",
                    ..Setting::stored(
                        File::Theme,
                        "theme.fonts.display",
                        &["fonts", "display", "family"],
                        "Headings",
                        Kind::Family { monospaced: false },
                    )
                }),
                Row::Setting(Setting {
                    description: Some("Code and figures that line up."),
                    synonyms: "font typeface family type mono code fixed pitch",
                    ..Setting::stored(
                        File::Theme,
                        "theme.fonts.mono",
                        &["fonts", "mono", "family"],
                        "Monospaced",
                        Kind::Family { monospaced: true },
                    )
                }),
            ],
            footnote: None,
        },
        Section {
            title: Some("Materials"),
            rows: &[
                Row::Setting(Setting {
                    description: Some(
                        "Menus, the dock and notifications are glass over what is behind them. Lower quality costs the GPU less.",
                    ),
                    synonyms: "blur glass transparency performance",
                    ..Setting::stored(
                        File::Theme,
                        "theme.tier",
                        &["tier"],
                        "Quality",
                        menu(
                            "t2",
                            &[
                                pick("t2", "Full: blur and saturation"),
                                pick("t1", "Lighter: half the blur"),
                                pick("t0", "Opaque: no blur"),
                            ],
                        ),
                    )
                }),
                link(
                    "theme.reduce_transparency",
                    "Reduce transparency",
                    "accessibility",
                ),
            ],
            footnote: None,
        },
        Section {
            title: Some("Shape"),
            rows: &[
                Row::Setting(Setting {
                    synonyms: "corner radius rounded",
                    ..Setting::stored(
                        File::Theme,
                        "theme.radii.sm",
                        &["radii", "sm"],
                        "Controls",
                        radius(6.0, 16.0),
                    )
                }),
                Row::Setting(Setting {
                    synonyms: "corner radius",
                    ..Setting::stored(
                        File::Theme,
                        "theme.radii.md",
                        &["radii", "md"],
                        "Groups and menus",
                        radius(10.0, 24.0),
                    )
                }),
                Row::Setting(Setting {
                    synonyms: "corner radius",
                    ..Setting::stored(
                        File::Theme,
                        "theme.radii.window",
                        &["radii", "window"],
                        "Windows",
                        radius(17.0, 32.0),
                    )
                }),
            ],
            footnote: None,
        },
        Section {
            title: Some("Buttons"),
            rows: &[
                Row::Setting(Setting {
                    description: Some("How small a button gets while you press it."),
                    synonyms: "click shrink press",
                    ..Setting::stored(
                        File::Theme,
                        "theme.components.button.press_scale",
                        &["components", "button", "press_scale"],
                        "Pressed size",
                        slider(
                            0.95,
                            (0.85, 1.0, 0.01),
                            Unit::Fraction,
                            Some(("Smaller", "Unchanged")),
                            &[],
                        ),
                    )
                }),
                Row::Setting(Setting::stored(
                    File::Theme,
                    "theme.components.button.press_content",
                    &["components", "button", "press_content"],
                    "Shrink only the icon and words",
                    switch(false),
                )),
            ],
            footnote: None,
        },
    ],
};

/// How a running change meets a new one.
const CONTINUE: Pick = pick("continue", "Continue from where it is");
const FINISH: Pick = pick("finish", "Finish, then start");

/// A speed multiplier.
const SPEED: Kind = factor((0.25, 4.0), ("Slower", "Faster"));

/// A motion profile, with what it does.
const fn profile(value: &'static str, label: &'static str, description: &'static str) -> Pick {
    Pick {
        value: Lit::Text(value),
        label,
        description: Some(description),
    }
}

pub(super) const MOTION: Pane = Pane {
    id: "motion",
    label: "Motion",
    icon: "wind",
    group: Group::LookAndFeel,
    intro: Some("How windows, workspaces and menus move."),
    host_note: None,
    plan: None,
    sections: &[
        Section {
            title: None,
            rows: &[
                Row::Setting(Setting {
                    synonyms: "animation profile",
                    ..Setting::stored(
                        File::Motion,
                        "motion.profile",
                        &["profile"],
                        "Style",
                        segments(
                            "snappy",
                            &[
                                profile(
                                    "snappy",
                                    "Snappy",
                                    "Quick and direct. A window moves in 0.44 s.",
                                ),
                                profile("fluid", "Fluid", "Softer. A window moves in 0.62 s."),
                                profile(
                                    "calm",
                                    "Calm",
                                    "Slow and gentle. A window moves in 0.77 s.",
                                ),
                                profile("off", "Off", "Everything changes at once."),
                            ],
                        ),
                    )
                }),
                Row::Setting(Setting {
                    description: Some(
                        "Multiplies every style. In the command line, 0 makes every change instant.",
                    ),
                    synonyms: "animation speed duration",
                    ..Setting::stored(File::Motion, "motion.speed", &["speed"], "Speed", SPEED)
                }),
                link("motion.reduce_motion", "Reduce motion", "accessibility"),
            ],
            footnote: None,
        },
        Section {
            title: Some("When a change interrupts another"),
            rows: &[
                Row::Setting(Setting {
                    description: Some(
                        "Continue: a new move starts from what you see, at its speed. Nothing ever waits.",
                    ),
                    synonyms: "interrupt jump",
                    ..Setting::stored(
                        File::Motion,
                        "motion.interrupt",
                        &["interrupt"],
                        "Most changes",
                        menu("continue", &[CONTINUE, FINISH]),
                    )
                }),
                Row::Setting(Setting {
                    description: Some(
                        "Finish lands the running switch at once, so fast steps feel like jumps.",
                    ),
                    synonyms: "workspace jump",
                    ..Setting::stored(
                        File::Motion,
                        "motion.changes.workspace.interrupt",
                        &["changes", "workspace", "interrupt"],
                        "Switching workspaces",
                        menu("finish", &[FINISH, CONTINUE]),
                    )
                }),
            ],
            footnote: None,
        },
        Section {
            title: Some("Per place"),
            rows: &[
                Row::Setting(Setting {
                    description: Some("Opening, closing, moving, resizing and sending windows."),
                    ..Setting::stored(
                        File::Motion,
                        "motion.overrides.windows.speed",
                        &["overrides", "windows", "speed"],
                        "Windows",
                        SPEED,
                    )
                }),
                Row::Setting(Setting {
                    description: Some(
                        "The workspace switch, and the nudge of a key that can do nothing.",
                    ),
                    ..Setting::stored(
                        File::Motion,
                        "motion.overrides.workspaces.speed",
                        &["overrides", "workspaces", "speed"],
                        "Workspaces",
                        SPEED,
                    )
                }),
            ],
            footnote: None,
        },
    ],
};

pub(super) const ACCESSIBILITY: Pane = Pane {
    id: "accessibility",
    label: "Accessibility",
    icon: "accessibility",
    group: Group::LookAndFeel,
    intro: Some("Make the desktop calmer and easier to read."),
    host_note: None,
    plan: None,
    sections: &[Section {
        title: Some("Display"),
        rows: &[
            Row::Setting(Setting {
                description: Some(
                    "Things fade instead of moving. Windows are placed at once and workspaces crossfade.",
                ),
                synonyms: "animation vestibular",
                ..Setting::stored(
                    File::Motion,
                    "motion.reduce_motion",
                    &["reduce_motion"],
                    "Reduce motion",
                    switch(false),
                )
            }),
            Row::Setting(Setting {
                description: Some("Menus, the dock and notifications become opaque."),
                synonyms: "opaque blur glass",
                ..Setting::stored(
                    File::Theme,
                    "theme.reduce_transparency",
                    &["reduce_transparency"],
                    "Reduce transparency",
                    switch(false),
                )
            }),
            link("theme.density", "Larger text and rows", "appearance"),
        ],
        footnote: None,
    }],
};
