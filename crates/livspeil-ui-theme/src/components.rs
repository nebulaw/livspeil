// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: MPL-2.0

//! Component styles: the sizes that belong to one widget, not to a shared
//! scale.
//!
//! Each setting is written once, in the `component_styles!` table below:
//! its name, default, range and description. The style structs widgets read,
//! their tables in `theme.toml` and the list of settings
//! ([`Components::settings`]) all come from it, and each component is
//! named once in the `components!` list at the end.
//! Widgets read their style from the theme at every render and keep no copy,
//! so a changed theme reaches one that is open.

use serde::Deserialize;
use toml::Spanned;

use crate::error::ConfigError;
use crate::theme_file::ErrFn;

/// One component setting, described.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StyleSetting {
    /// The table it is in, such as `components.picker`.
    pub table: &'static str,
    /// Its name in that table.
    pub name: &'static str,
    /// What it sets.
    pub about: &'static str,
    /// What it holds, and unless changed.
    pub kind: SettingKind,
}

/// What a [`StyleSetting`] holds.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SettingKind {
    /// A number.
    Number {
        /// Its value unless changed; `None` when it follows something else.
        default: Option<f32>,
        /// The smallest value allowed.
        min: f64,
        /// The largest value allowed.
        max: f64,
    },
    /// On or off.
    Switch {
        /// Its value unless changed.
        default: bool,
    },
}

/// The smallest and the largest value allowed; `None` for a switch.
type Range = Option<(f64, f64)>;

/// What a setting can hold.
trait Value: Copy {
    /// As the file writes it.
    type Raw: Copy + std::fmt::Display;
    /// What a value must be, for the mistake that names it.
    const KIND: &'static str = "";

    /// From the file's value; `None` when it cannot be.
    fn from_raw(raw: Self::Raw, range: Range) -> Option<Self>;

    /// Described, with this value as its default.
    fn kind(self, range: Range) -> SettingKind;
}

fn within(x: f64, range: Range) -> bool {
    range.is_none_or(|(min, max)| (min..=max).contains(&x))
}

fn number(default: Option<f32>, range: Range) -> SettingKind {
    let (min, max) = range.unwrap_or((f64::MIN, f64::MAX));
    SettingKind::Number { default, min, max }
}

impl Value for f32 {
    type Raw = f64;

    #[allow(clippy::cast_possible_truncation)]
    fn from_raw(raw: f64, range: Range) -> Option<Self> {
        within(raw, range).then_some(raw as f32)
    }

    fn kind(self, range: Range) -> SettingKind {
        number(Some(self), range)
    }
}

impl Value for Option<f32> {
    type Raw = f64;

    fn from_raw(raw: f64, range: Range) -> Option<Self> {
        f32::from_raw(raw, range).map(Some)
    }

    fn kind(self, range: Range) -> SettingKind {
        number(self, range)
    }
}

impl Value for usize {
    type Raw = f64;
    const KIND: &'static str = "a whole number ";

    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    fn from_raw(raw: f64, range: Range) -> Option<Self> {
        (within(raw, range) && raw.fract() == 0.0 && raw >= 0.0).then_some(raw as usize)
    }

    #[allow(clippy::cast_precision_loss)]
    fn kind(self, range: Range) -> SettingKind {
        number(Some(self as f32), range)
    }
}

impl Value for bool {
    type Raw = bool;

    fn from_raw(raw: bool, _: Range) -> Option<Self> {
        Some(raw)
    }

    fn kind(self, _: Range) -> SettingKind {
        SettingKind::Switch { default: self }
    }
}

/// The value of the setting `name`, in `range`.
fn read<V: Value>(
    name: &str,
    value: &Spanned<V::Raw>,
    range: Range,
    err: &ErrFn<'_>,
) -> Result<V, ConfigError> {
    let raw = *value.get_ref();
    V::from_raw(raw, range).ok_or_else(|| {
        let kind = V::KIND;
        let (min, max) = range.unwrap_or_default();
        err(
            value.span(),
            format!("`{name}` must be {kind}between {min} and {max}, got {raw}"),
        )
    })
}

/// A setting's range as written in the table, if it has one.
macro_rules! range {
    () => {
        None
    };
    ($min:literal, $max:literal) => {
        Some(($min, $max))
    };
}

macro_rules! component_styles {
    ($(
        $(#[$meta:meta])*
        $style:ident, $raw:ident, $table:literal {
            $(
                #[doc = $about:literal]
                $field:ident: $ty:ty = $default:expr $(, $min:literal to $max:literal)?;
            )*
            $(
                + $part:ident: $part_style:ident, $part_raw:ident = $part_about:literal;
            )*
        }
    )*) => {$(
        $(#[$meta])*
        #[derive(Clone, Copy, Debug, PartialEq)]
        pub struct $style {
            $(
                #[doc = $about]
                pub $field: $ty,
            )*
            $(
                #[doc = $part_about]
                pub $part: $part_style,
            )*
        }

        impl Default for $style {
            fn default() -> Self {
                $style {
                    $($field: $default,)*
                    $($part: $part_style::default(),)*
                }
            }
        }

        /// The table as written: what is absent keeps its default.
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct $raw {
            $($field: Option<Spanned<<$ty as Value>::Raw>>,)*
            $($part: Option<$part_raw>,)*
        }

        impl $raw {
            fn apply(self, style: &mut $style, err: &ErrFn<'_>) -> Result<(), ConfigError> {
                $(if let Some(value) = &self.$field {
                    style.$field = read(stringify!($field), value, range!($($min, $max)?), err)?;
                })*
                $(if let Some(raw) = self.$part {
                    raw.apply(&mut style.$part, err)?;
                })*
                Ok(())
            }
        }

        impl $style {
            fn settings() -> Vec<StyleSetting> {
                let style = $style::default();
                let own = vec![$(StyleSetting {
                    table: $table,
                    name: stringify!($field),
                    about: $about.trim_ascii(),
                    kind: style.$field.kind(range!($($min, $max)?)),
                },)*];
                [own, $($part_style::settings(),)*].concat()
            }
        }
    )*};
}

component_styles! {
    /// Every button: with words, with an icon, and a window's.
    ButtonStyle, RawButton, "components.button" {
        /// How small a button gets while pressed; 1 does not change it.
        press_scale: f32 = 0.95, 0.5 to 1.0;
        /// Whether a press shrinks only the icon and the words in a button, not all of it.
        press_content: bool = false;
    }

    /// The rows of every picker: the launcher's and those in a dialog.
    PickerStyle, RawPicker, "components.picker" {
        /// Height of a row.
        row_height: f32 = 44.0, 16.0 to 200.0;
        /// Corner radius of a row's highlight.
        row_radius: f32 = 13.0, 0.0 to 100.0;
        /// Space between two rows.
        row_gap: f32 = 4.0, 0.0 to 100.0;
        /// Space between a row's sides and what it holds.
        row_inset: f32 = 10.0, 0.0 to 100.0;
        /// Side of a row's icon, never more than the row's height.
        icon_size: f32 = 24.0, 8.0 to 128.0;
        /// Space between a row's icon and its label.
        icon_gap: f32 = 12.0, 0.0 to 100.0;
        /// Space between the separator and the rows in a dialog; the launcher has `pad_y`.
        list_gap: f32 = 8.0, 0.0 to 100.0;
        /// Space above and below the note under the rows.
        note_gap: f32 = 8.0, 0.0 to 100.0;
        + search: PickerSearchStyle, RawPickerSearch = "The search row above the rows.";
    }

    /// The search row of every picker: its icon and the query.
    PickerSearchStyle, RawPickerSearch, "components.picker.search" {
        /// Height of the search row, never less than its text needs.
        height: f32 = 56.0, 16.0 to 200.0;
        /// Size of the query's text.
        text_size: f32 = 28.0, 8.0 to 100.0;
        /// Size of the search icon, never more than the row's height.
        icon_size: f32 = 32.0, 8.0 to 128.0;
        /// Space before the search icon, inside the panel's `pad_x`.
        pad_x: f32 = 0.0, 0.0 to 200.0;
        /// Space between the search icon and the query.
        gap: f32 = 6.0, 0.0 to 100.0;
        /// Width of the query's caret.
        caret_width: f32 = 2.0, 1.0 to 10.0;
    }

    /// The launcher: the panel of a picker that floats near the top.
    LauncherStyle, RawLauncher, "components.launcher" {
        /// Width of the panel, kept inside the screen.
        width: f32 = 680.0, 160.0 to 4000.0;
        /// Corner radius of the panel.
        radius: f32 = 22.0, 0.0 to 100.0;
        /// Space between the panel's sides and what it holds.
        pad_x: f32 = 15.0, 0.0 to 200.0;
        /// Space above and below the rows.
        pad_y: f32 = 11.0, 0.0 to 200.0;
        /// Where the panel starts, as a part of the screen's height.
        top: f32 = 0.24, 0.0 to 1.0;
        /// Rows shown at once; more scroll.
        rows: usize = 8, 1.0 to 50.0;
        /// The scale it opens from and closes to; 1 only fades.
        open_scale: f32 = 0.94, 0.5 to 1.0;
        /// How dark the screen behind gets: 0 not at all, 1 black.
        dim: f32 = 0.0, 0.0 to 1.0;
    }

    /// The dock, and the board it expands to.
    DockStyle, RawDock, "components.dock" {
        /// Side of an app's icon, less when the row would be wider than the screen.
        icon_size: f32 = 44.0, 16.0 to 128.0;
        /// Space between two icons.
        gap: f32 = 7.0, 0.0 to 64.0;
        /// Space between the icons and the dock's edges, where the mark of an open app is.
        pad: f32 = 7.0, 4.0 to 64.0;
        /// Corner radius of the dock.
        radius: f32 = 17.0, 0.0 to 100.0;
        /// Space between the dock and the edge of the screen.
        margin: f32 = 6.0, 0.0 to 100.0;
        /// Icons in a row of the board; the dock's are in rows of as many while it is expanded.
        columns: usize = 8, 3.0 to 24.0;
        /// Rows of the board; more apps scroll.
        rows: usize = 6, 1.0 to 24.0;
    }

    /// The tile an app's picture lies on (D124). Sizes are fractions of the
    /// icon's side, except the radius, which is of the tile's.
    TileStyle, RawTile, "components.tile" {
        /// Space between the icon's edge and its tile, where the tile's shadow falls.
        inset: f32 = 0.046875, 0.0 to 0.25;
        /// Corner radius of the tile.
        radius: f32 = 0.31, 0.0 to 0.5;
        /// How square its corners are: 1 is round, more is squarer.
        squareness: f32 = 1.45, 1.0 to 3.0;
        /// How far down the tile its face's color is, between the top's and the bottom's.
        face_stop: f32 = 0.6, 0.0 to 1.0;
        /// Height of the light along the tile's top edge.
        highlight: f32 = 0.018, 0.0 to 0.1;
        /// How far below the tile its shadow lies.
        shadow_y: f32 = 0.015, 0.0 to 0.1;
        /// Blur of the tile's shadow.
        shadow_blur: f32 = 0.047, 0.0 to 0.2;
        /// Side of an app's own picture on the tile.
        fit: f32 = 0.6, 0.25 to 1.0;
        /// Side of an app's own picture on a tile of `small` pixels or less.
        fit_small: f32 = 0.6, 0.25 to 1.0;
        /// The side in pixels at or below which a picture is `fit_small`.
        small: f32 = 48.0, 0.0 to 512.0;
        /// How far below an app's own picture its shadow lies.
        picture_shadow_y: f32 = 0.016, 0.0 to 0.1;
        /// Blur of the shadow of an app's own picture.
        picture_shadow_blur: f32 = 0.013, 0.0 to 0.1;
        /// Opacity of the (black) shadow of an app's own picture.
        picture_shadow_alpha: f32 = 0.16, 0.0 to 1.0;
    }

    /// Toasts: the notifications stacked at the bottom right.
    ToastStyle, RawToast, "components.toast" {
        /// Width of a toast, less in a narrow window.
        width: f32 = 340.0, 200.0 to 1000.0;
        /// Corner radius of a toast.
        radius: f32 = 12.0, 0.0 to 100.0;
        /// Space between a toast's sides and what it holds.
        pad_x: f32 = 12.0, 0.0 to 100.0;
        /// Space above and below what a toast holds.
        pad_y: f32 = 12.0, 0.0 to 100.0;
        /// Space between the icon, the words, a button beside them and the close button.
        content_gap: f32 = 8.0, 0.0 to 100.0;
        /// Whether a toast shows the icon that says what it is about.
        icon: bool = true;
        /// Size of that icon.
        icon_size: f32 = 20.0, 8.0 to 64.0;
        /// Size of the title; unset, the density's text size.
        title_size: Option<f32> = None, 8.0 to 40.0;
        /// Weight of the title: 400 regular, 600 semibold.
        title_weight: f32 = 600.0, 100.0 to 900.0;
        /// Space between the title and the description.
        title_gap: f32 = 0.0, 0.0 to 40.0;
        /// Size of the description; unset, the density's text size.
        description_size: Option<f32> = None, 8.0 to 40.0;
        /// Weight of the description.
        description_weight: f32 = 400.0, 100.0 to 900.0;
        /// Space above a row of buttons under the words.
        actions_gap: f32 = 6.0, 0.0 to 40.0;
        /// Size of the close button's icon.
        close_size: f32 = 16.0, 8.0 to 40.0;
        /// Space between two toasts.
        gap: f32 = 8.0, 0.0 to 100.0;
        /// Space between the toasts and the screen's right and bottom edges.
        margin: f32 = 16.0, 0.0 to 200.0;
    }

    /// Every slider: its track, thumb, tick marks, end labels and readout.
    SliderStyle, RawSlider, "components.slider" {
        /// Side of the thumb.
        thumb: f32 = 16.0, 8.0 to 48.0;
        /// Height of the track.
        track: f32 = 4.0, 1.0 to 16.0;
        /// Height of a tick mark under the track.
        tick: f32 = 4.0, 1.0 to 16.0;
        /// Space between the track and its tick marks.
        tick_gap: f32 = 2.0, 0.0 to 16.0;
        /// Space between the track and the labels at its ends.
        ends_gap: f32 = 4.0, 0.0 to 40.0;
        /// Size of the labels at the track's ends.
        ends_size: f32 = 10.5, 6.0 to 40.0;
        /// Width kept for the value beside the track, so the track does not move as it changes.
        readout_width: f32 = 42.0, 0.0 to 200.0;
    }

    /// Every stepper: a value between a minus and a plus button.
    StepperStyle, RawStepper, "components.stepper" {
        /// Width of the minus and the plus button.
        button_width: f32 = 26.0, 12.0 to 100.0;
        /// Height of the stepper.
        height: f32 = 24.0, 12.0 to 100.0;
        /// Width kept for the value between the buttons.
        value_width: f32 = 34.0, 0.0 to 200.0;
        /// Size of the minus and the plus.
        icon_size: f32 = 13.0, 8.0 to 64.0;
    }

    /// Every row of colour swatches.
    SwatchStyle, RawSwatch, "components.swatches" {
        /// Side of a swatch.
        size: f32 = 22.0, 8.0 to 64.0;
        /// Space between two swatches.
        gap: f32 = 8.0, 0.0 to 64.0;
        /// Width of the ring around the chosen swatch.
        ring: f32 = 2.0, 1.0 to 8.0;
        /// Space between the chosen swatch and its ring.
        ring_gap: f32 = 4.0, 0.0 to 16.0;
    }

    /// Every key recorder: the keycap that shows a shortcut and records a new one.
    KeyRecorderStyle, RawKeyRecorder, "components.key_recorder" {
        /// Height of the keycap.
        height: f32 = 24.0, 12.0 to 100.0;
        /// Space between the keycap's sides and its keys.
        pad_x: f32 = 8.0, 0.0 to 100.0;
        /// Size of the keys' labels.
        text_size: f32 = 12.0, 6.0 to 40.0;
    }

    /// Every navigation list: the sidebar of panes.
    NavListStyle, RawNavList, "components.nav_list" {
        /// Height of a row.
        row_height: f32 = 30.0, 16.0 to 100.0;
        /// Space between a row's sides and what it holds.
        row_inset: f32 = 8.0, 0.0 to 100.0;
        /// Side of a row's tile.
        icon_size: f32 = 22.0, 8.0 to 64.0;
        /// Space between a row's tile and its label.
        icon_gap: f32 = 9.0, 0.0 to 100.0;
        /// Space between two groups of rows.
        group_gap: f32 = 10.0, 0.0 to 100.0;
        /// Size of the icon at a row's end.
        trailing_size: f32 = 13.0, 8.0 to 64.0;
    }

    /// The Settings app: its window, sidebar, toolbar, panes and rows.
    SettingsStyle, RawSettings, "components.settings" {
        /// Width the window opens at, frame included.
        window_width: f32 = 940.0, 400.0 to 4000.0;
        /// Height the window opens at, frame included.
        window_height: f32 = 680.0, 300.0 to 4000.0;
        /// Width of the sidebar.
        sidebar_width: f32 = 232.0, 120.0 to 600.0;
        /// Height of the band at the window's top, where Live's buttons are (44 lines up with them).
        toolbar_height: f32 = 44.0, 24.0 to 120.0;
        /// The widest a pane's column gets, padding included.
        column_width: f32 = 660.0, 300.0 to 2000.0;
        /// Side of a pane's heading tile.
        head_tile: f32 = 56.0, 16.0 to 200.0;
        /// Side of a search result group's tile.
        result_tile: f32 = 18.0, 8.0 to 64.0;
        /// How far a pane scrolls before the toolbar says its name.
        titled_after: f32 = 56.0, 0.0 to 400.0;
        /// How far a row's text starts in from its group's edge.
        row_inset: f32 = 14.0, 0.0 to 100.0;
        /// Width of a sheet (a window rule's).
        sheet_width: f32 = 440.0, 200.0 to 1200.0;
        /// Width of the labels before a sheet's fields.
        sheet_label_width: f32 = 110.0, 0.0 to 400.0;
        /// Width of About's list of exports to import.
        import_width: f32 = 300.0, 160.0 to 1200.0;
    }
}

/// `Components`, its table as written and its list of settings, from one
/// list of the components that have a style.
macro_rules! components {
    ($($(#[doc = $about:literal])* $field:ident: $style:ident, $raw:ident;)*) => {
        /// The style of every component that has one.
        #[derive(Clone, Copy, Debug, PartialEq, Default)]
        pub struct Components {
            $($(#[doc = $about])* pub $field: $style,)*
        }

        /// `[components]` in `theme.toml`.
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        pub(crate) struct RawComponents {
            $($field: Option<$raw>,)*
        }

        impl RawComponents {
            pub(crate) fn apply(
                self,
                styles: &mut Components,
                err: &ErrFn<'_>,
            ) -> Result<(), ConfigError> {
                $(if let Some(raw) = self.$field {
                    raw.apply(&mut styles.$field, err)?;
                })*
                Ok(())
            }
        }

        impl Components {
            /// Every component setting, table by table.
            #[must_use]
            pub fn settings() -> Vec<StyleSetting> {
                [$($style::settings(),)*].concat()
            }
        }
    };
}

components! {
    /// Every button.
    button: ButtonStyle, RawButton;
    /// The rows of every picker.
    picker: PickerStyle, RawPicker;
    /// The launcher's panel.
    launcher: LauncherStyle, RawLauncher;
    /// The dock.
    dock: DockStyle, RawDock;
    /// The tile under an app's picture.
    tile: TileStyle, RawTile;
    /// Toasts.
    toast: ToastStyle, RawToast;
    /// Sliders.
    slider: SliderStyle, RawSlider;
    /// Steppers.
    stepper: StepperStyle, RawStepper;
    /// Colour swatches.
    swatches: SwatchStyle, RawSwatch;
    /// Key recorders.
    key_recorder: KeyRecorderStyle, RawKeyRecorder;
    /// Navigation lists.
    nav_list: NavListStyle, RawNavList;
    /// The Settings app.
    settings: SettingsStyle, RawSettings;
}
