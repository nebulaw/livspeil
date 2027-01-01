// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! What a setting is: its key, where it is stored, what it holds, its words
//! and where it applies. Every type here is constant data.

use crate::value::Value;

/// A settings file (D100), the store of the settings it holds until D113's
/// store exists.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum File {
    /// `desk/seat.toml`: the screen and the pointing devices, on the seat.
    Seat,
    /// `desk/rules.toml`: where windows open, and window rules.
    Rules,
    /// `ui/theme.toml`: colours, sizes and component styles.
    Theme,
    /// `ui/motion.toml`: how things move.
    Motion,
    /// `ui/keymap.toml`: keys bound to actions.
    Keymap,
}

impl File {
    /// Every file.
    pub const ALL: [File; 5] = [
        File::Seat,
        File::Rules,
        File::Theme,
        File::Motion,
        File::Keymap,
    ];

    /// The file's name.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            File::Seat => "seat.toml",
            File::Rules => "rules.toml",
            File::Theme => "theme.toml",
            File::Motion => "motion.toml",
            File::Keymap => "keymap.toml",
        }
    }

    /// Where the file is in Livspeil's settings folder (`desk/seat.toml`):
    /// how an export names it.
    #[must_use]
    pub const fn path(self) -> &'static str {
        match self {
            File::Seat => "desk/seat.toml",
            File::Rules => "desk/rules.toml",
            File::Theme => "ui/theme.toml",
            File::Motion => "ui/motion.toml",
            File::Keymap => "ui/keymap.toml",
        }
    }

    /// The file at `path` in the settings folder ([`File::path`]).
    #[must_use]
    pub fn at(path: &str) -> Option<File> {
        File::ALL.into_iter().find(|file| file.path() == path)
    }
}

/// A way Livspeil runs, as Live's `HostMode` names it (this crate cannot
/// depend on Live; Live converts its mode into this).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Host {
    /// A window on another desktop, with a built-in sample client (the demo).
    Augmented,
    /// A Wayland compositor inside a window.
    Nested,
    /// The whole screen of a Linux seat.
    Session,
}

/// The hosts that apply a setting: a set of [`Host`]s.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Hosts(u8);

impl Hosts {
    /// No host: what is not built yet.
    pub const NONE: Hosts = Hosts(0);
    /// Only the seat: `seat.toml`, the machine's services.
    pub const SESSION: Hosts = Hosts(Hosts::bit(Host::Session));
    /// Every host: the files applied in every host (D100).
    pub const ALL: Hosts =
        Hosts(Hosts::bit(Host::Augmented) | Hosts::bit(Host::Nested) | Hosts::bit(Host::Session));

    const fn bit(host: Host) -> u8 {
        match host {
            Host::Augmented => 1,
            Host::Nested => 2,
            Host::Session => 4,
        }
    }

    /// Whether `host` is in the set.
    #[must_use]
    pub const fn contains(self, host: Host) -> bool {
        self.0 & Hosts::bit(host) != 0
    }
}

/// One of a choice's values, as its file writes it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Lit {
    /// A string (`"auto"`).
    Text(&'static str),
    /// A number (`1.5`).
    Number(f64),
}

impl Lit {
    /// The same value, owned.
    #[must_use]
    pub fn value(self) -> Value {
        match self {
            Lit::Text(text) => Value::Text(text.to_owned()),
            Lit::Number(n) => Value::Number(n),
        }
    }
}

/// One option of a choice.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pick {
    /// What the file holds.
    pub value: Lit,
    /// What a person reads.
    pub label: &'static str,
    /// What this option does, when the setting's own description does not
    /// say it.
    pub description: Option<&'static str>,
}

/// How a choice is shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChoiceStyle {
    /// A pop-up menu.
    Menu,
    /// A row of segments.
    Segments,
    /// The dark and light pictures of the colour scheme.
    Scheme,
}

/// How a number's slider maps its track to values.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scale {
    /// Even steps.
    Linear,
    /// Each part of the track multiplies by the same amount (speeds).
    Log,
}

/// What a number counts, for its label.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unit {
    /// A plain number.
    Plain,
    /// A number around 0, shown with its sign (`+0.25`).
    Signed,
    /// Logical pixels (`44 px`).
    Px,
    /// A factor (`1.5×`).
    Times,
    /// Seconds (`0.7 s`).
    Seconds,
    /// A part of 1, shown as a percentage (`0.95` is `95%`).
    Fraction,
    /// A percentage already (`60` is `60%`).
    Percent,
}

/// The control a number is changed with.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Control {
    /// A slider.
    Slider {
        /// The words at its two ends, if any.
        ends: Option<(&'static str, &'static str)>,
        /// Values marked on its track.
        ticks: &'static [f64],
    },
    /// A stepper: minus, the value, plus.
    Stepper,
}

/// What a list's entries are in its file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ListOf {
    /// The tables of an array (`[[rule]]`), in order: its value is a
    /// [`Value::List`] of [`Value::Table`]s.
    Tables,
    /// The keys of one table (`[bindings]`), each an entry: its value is a
    /// [`Value::Table`].
    Keys,
}

/// What a setting holds, its default, and how it is changed.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    /// On or off.
    Switch {
        /// Unless changed.
        default: bool,
    },
    /// One of a few values (the scheme, the scale with "auto", a profile).
    Choice {
        /// Unless changed: one of the options' values.
        default: Lit,
        /// The values offered, in order.
        options: &'static [Pick],
        /// How they are shown.
        style: ChoiceStyle,
    },
    /// A number. `min` and `max` are the control's range, which may be
    /// narrower than what the file accepts and is always inside it.
    Number {
        /// Unless changed.
        default: f64,
        /// The smallest value offered.
        min: f64,
        /// The largest value offered.
        max: f64,
        /// The step between values offered; `None` for any value.
        step: Option<f64>,
        /// How the control maps to values.
        scale: Scale,
        /// What the number counts.
        unit: Unit,
        /// The control.
        control: Control,
    },
    /// The accent: neutral (no colour set), or one colour for both schemes.
    Accent,
    /// A font family: Livspeil's (none set), or one of those installed,
    /// each shown in itself; `monospaced` offers only fixed-pitch ones.
    Family {
        /// Only monospaced families are offered.
        monospaced: bool,
    },
    /// A list, each entry changed on its own (window rules, shortcuts).
    List(ListOf),
    /// A fact to read, not to change.
    Info,
    /// A button that starts something.
    Action {
        /// The button's words.
        label: &'static str,
    },
}

/// One setting: its key, where it is stored, what it holds, its words and
/// where it applies.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Setting {
    /// The dotted key people and commands use (`display.vrr`); unique.
    pub key: &'static str,
    /// The file that stores it; `None` when no file does (not built, or a
    /// fact to read).
    pub file: Option<File>,
    /// Where it is in its file (`["radii", "sm"]`).
    pub path: &'static [&'static str],
    /// Other places in the file written with the same value and removed
    /// with it (the accent of the light scheme beside the dark one's).
    pub mirrors: &'static [&'static [&'static str]],
    /// What it holds.
    pub kind: Kind,
    /// Its name in a pane.
    pub label: &'static str,
    /// What it does (what "on" does), if its label does not say it all.
    pub description: Option<&'static str>,
    /// Other words people use for it, for search, separated by spaces.
    pub synonyms: &'static str,
    /// The hosts that apply it.
    pub hosts: Hosts,
    /// The plan's deliverable that builds it, while it is not built
    /// (`F14.3`).
    pub plan: Option<&'static str>,
}

impl Setting {
    /// A setting stored at `path` in `file`, with no description or other
    /// words: applied in every host, or for `seat.toml` on the seat only.
    #[must_use]
    pub const fn stored(
        file: File,
        key: &'static str,
        path: &'static [&'static str],
        label: &'static str,
        kind: Kind,
    ) -> Setting {
        Setting {
            key,
            file: Some(file),
            path,
            mirrors: &[],
            kind,
            label,
            description: None,
            synonyms: "",
            hosts: match file {
                File::Seat => Hosts::SESSION,
                _ => Hosts::ALL,
            },
            plan: None,
        }
    }

    /// A fact of a built part, to read in every host; no file stores it.
    #[must_use]
    pub const fn fact(key: &'static str, label: &'static str) -> Setting {
        Setting {
            key,
            file: None,
            path: &[],
            mirrors: &[],
            kind: Kind::Info,
            label,
            description: None,
            synonyms: "",
            hosts: Hosts::ALL,
            plan: None,
        }
    }

    /// A setting that `plan` builds: designed, stored nowhere yet and
    /// applied by no host.
    #[must_use]
    pub const fn planned(
        plan: &'static str,
        key: &'static str,
        label: &'static str,
        kind: Kind,
    ) -> Setting {
        Setting {
            key,
            file: None,
            path: &[],
            mirrors: &[],
            kind,
            label,
            description: None,
            synonyms: "",
            hosts: Hosts::NONE,
            plan: Some(plan),
        }
    }

    /// Whether the host Livspeil runs as applies this setting: a setting
    /// it does not apply is shown, dimmed, and does not change.
    #[must_use]
    pub fn applies_in(&self, host: impl Into<Host>) -> bool {
        self.hosts.contains(host.into())
    }

    /// Its value unless changed: an empty list for a list; `None` for a
    /// fact or an action.
    #[must_use]
    pub fn default_value(&self) -> Option<Value> {
        match self.kind {
            Kind::Switch { default } => Some(Value::Bool(default)),
            Kind::Choice { default, .. } => Some(default.value()),
            Kind::Number { default, .. } => Some(Value::Number(default)),
            Kind::Accent | Kind::Family { .. } => Some(Value::Name(None)),
            Kind::List(ListOf::Tables) => Some(Value::List(Vec::new())),
            Kind::List(ListOf::Keys) => Some(Value::Table(Vec::new())),
            Kind::Info | Kind::Action { .. } => None,
        }
    }
}

/// The groups of the sidebar, in order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Group {
    /// Displays, mouse and trackpad, keyboard.
    Devices,
    /// Appearance, motion, accessibility.
    LookAndFeel,
    /// Windows, the dock and launcher, notifications.
    Desktop,
    /// The machine's services and its accounts.
    Services,
    /// About.
    About,
}

/// A row of a section.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Row {
    /// A setting, which this row holds: every setting is in one row.
    Setting(Setting),
    /// A row that leads to a setting kept in another pane.
    Link {
        /// The setting's key.
        key: &'static str,
        /// The row's words.
        label: &'static str,
        /// The pane that holds the setting.
        pane: &'static str,
    },
}

/// A group of rows in a pane.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Section {
    /// Its heading, if it has one.
    pub title: Option<&'static str>,
    /// Its rows, in order.
    pub rows: &'static [Row],
    /// A line under the rows.
    pub footnote: Option<&'static str>,
}

/// A pane of the Settings app.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pane {
    /// Its id (`displays`).
    pub id: &'static str,
    /// Its name in the sidebar and its heading.
    pub label: &'static str,
    /// Its Boxicon's name.
    pub icon: &'static str,
    /// Its group in the sidebar.
    pub group: Group,
    /// One line of what it is for.
    pub intro: Option<&'static str>,
    /// Why its settings do not apply in a window, for a pane that applies
    /// on the seat only.
    pub host_note: Option<&'static str>,
    /// The deliverable that builds the pane, while it is not built.
    pub plan: Option<&'static str>,
    /// Its sections, in order.
    pub sections: &'static [Section],
}

impl Pane {
    /// The settings this pane holds, in order (not the ones it links to).
    pub fn settings(&self) -> impl Iterator<Item = &'static Setting> + use<> {
        let sections = self.sections;
        sections
            .iter()
            .flat_map(|section| section.rows.iter())
            .filter_map(|row| match row {
                Row::Setting(setting) => Some(setting),
                Row::Link { .. } => None,
            })
    }
}
