// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: MPL-2.0

//! Component styles: the sizes that belong to one widget, not to a shared
//! scale.
//!
//! Each setting is written once, in the `component_styles!` table below:
//! its name, default, range and description. The style structs widgets read,
//! their tables in `theme.toml` and the list of settings
//! ([`Components::settings`]) all come from it.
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
    /// Its value unless changed; `None` when it follows something else.
    pub default: Option<f32>,
    /// The smallest value allowed.
    pub min: f32,
    /// The largest value allowed.
    pub max: f32,
}

/// What a setting can hold.
trait Value: Copy {
    /// What a value must be, for the mistake that names it.
    const KIND: &'static str = "";

    /// From a number of the file, already in range.
    fn from_number(x: f64) -> Option<Self>;

    /// As a number; `None` when unset.
    fn number(self) -> Option<f32>;
}

impl Value for f32 {
    #[allow(clippy::cast_possible_truncation)]
    fn from_number(x: f64) -> Option<Self> {
        Some(x as f32)
    }

    fn number(self) -> Option<f32> {
        Some(self)
    }
}

impl Value for Option<f32> {
    fn from_number(x: f64) -> Option<Self> {
        f32::from_number(x).map(Some)
    }

    fn number(self) -> Option<f32> {
        self
    }
}

impl Value for usize {
    const KIND: &'static str = "a whole number ";

    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    fn from_number(x: f64) -> Option<Self> {
        (x.fract() == 0.0 && x >= 0.0).then_some(x as usize)
    }

    #[allow(clippy::cast_precision_loss)]
    fn number(self) -> Option<f32> {
        Some(self as f32)
    }
}

/// The value of the setting `name`, between `min` and `max`.
fn read<V: Value>(
    name: &str,
    value: &Spanned<f64>,
    (min, max): (f64, f64),
    err: &ErrFn<'_>,
) -> Result<V, ConfigError> {
    let x = *value.get_ref();
    Some(x)
        .filter(|x| (min..=max).contains(x))
        .and_then(V::from_number)
        .ok_or_else(|| {
            let kind = V::KIND;
            err(
                value.span(),
                format!("`{name}` must be {kind}between {min} and {max}, got {x}"),
            )
        })
}

macro_rules! component_styles {
    ($(
        $(#[$meta:meta])*
        $style:ident, $raw:ident, $table:literal {
            $(
                #[doc = $about:literal]
                $field:ident: $ty:ty = $default:expr, $min:literal to $max:literal;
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
            $($field: Option<Spanned<f64>>,)*
            $($part: Option<$part_raw>,)*
        }

        impl $raw {
            fn apply(self, style: &mut $style, err: &ErrFn<'_>) -> Result<(), ConfigError> {
                $(if let Some(value) = &self.$field {
                    style.$field = read(stringify!($field), value, ($min, $max), err)?;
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
                    default: style.$field.number(),
                    min: $min,
                    max: $max,
                },)*];
                [own, $($part_style::settings(),)*].concat()
            }
        }
    )*};
}

component_styles! {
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
        icon_size: f32 = 28.0, 8.0 to 128.0;
        /// Space before the search icon, inside the panel's `pad_x`.
        pad_x: f32 = 0.0, 0.0 to 200.0;
        /// Space between the search icon and the query.
        gap: f32 = 12.0, 0.0 to 100.0;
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
        /// How dark the screen behind gets: 0 not at all, 1 black; unset, as `scrim`.
        dim: Option<f32> = None, 0.0 to 1.0;
    }

    /// Toasts: the notifications stacked at the bottom right.
    ToastStyle, RawToast, "components.toast" {
        /// Width of a toast, less in a narrow window.
        width: f32 = 340.0, 200.0 to 1000.0;
        /// Corner radius of a toast.
        radius: f32 = 12.0, 0.0 to 100.0;
        /// Space between a toast's edge and what it holds.
        padding: f32 = 12.0, 0.0 to 100.0;
        /// Size of the icon that says what a toast is about.
        icon_size: f32 = 20.0, 8.0 to 64.0;
        /// Space between two toasts.
        gap: f32 = 8.0, 0.0 to 100.0;
        /// Space between the toasts and the screen's right and bottom edges.
        margin: f32 = 16.0, 0.0 to 200.0;
    }
}

/// The style of every component that has one.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct Components {
    /// The rows of every picker.
    pub picker: PickerStyle,
    /// The launcher's panel.
    pub launcher: LauncherStyle,
    /// Toasts.
    pub toast: ToastStyle,
}

/// `[components]` in `theme.toml`.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RawComponents {
    picker: Option<RawPicker>,
    launcher: Option<RawLauncher>,
    toast: Option<RawToast>,
}

impl RawComponents {
    pub(crate) fn apply(self, styles: &mut Components, err: &ErrFn<'_>) -> Result<(), ConfigError> {
        if let Some(raw) = self.picker {
            raw.apply(&mut styles.picker, err)?;
        }
        if let Some(raw) = self.launcher {
            raw.apply(&mut styles.launcher, err)?;
        }
        if let Some(raw) = self.toast {
            raw.apply(&mut styles.toast, err)?;
        }
        Ok(())
    }
}

impl Components {
    /// Every component setting, table by table.
    #[must_use]
    pub fn settings() -> Vec<StyleSetting> {
        [
            PickerStyle::settings(),
            LauncherStyle::settings(),
            ToastStyle::settings(),
        ]
        .concat()
    }
}
