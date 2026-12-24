// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: MPL-2.0

//! Component styles: the sizes that belong to one widget, not to a shared
//! scale.
//!
//! Each setting is written once, in the `component_styles!` table below:
//! its name, default, range and description. The style structs widgets read
//! and the list of settings ([`Components::settings`]) both come from it.
//! Widgets read their style from the theme at every render and keep no copy,
//! so a changed theme reaches one that is open.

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
    /// As a number; `None` when unset.
    fn number(self) -> Option<f32>;
}

impl Value for f32 {
    fn number(self) -> Option<f32> {
        Some(self)
    }
}

impl Value for usize {
    #[allow(clippy::cast_precision_loss)]
    fn number(self) -> Option<f32> {
        Some(self as f32)
    }
}

macro_rules! component_styles {
    ($(
        $(#[$meta:meta])*
        $style:ident, $table:literal {
            $(
                #[doc = $about:literal]
                $field:ident: $ty:ty = $default:expr, $min:literal to $max:literal;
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
        }

        impl Default for $style {
            fn default() -> Self {
                $style { $($field: $default,)* }
            }
        }

        impl $style {
            fn settings() -> Vec<StyleSetting> {
                let style = $style::default();
                vec![$(StyleSetting {
                    table: $table,
                    name: stringify!($field),
                    about: $about.trim_ascii(),
                    default: style.$field.number(),
                    min: $min,
                    max: $max,
                },)*]
            }
        }
    )*};
}

component_styles! {
    /// The rows of every picker: the spotlight's and those in a dialog.
    PickerStyle, "components.picker" {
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
        /// Space above and below the note under the rows.
        note_gap: f32 = 8.0, 0.0 to 100.0;
    }

    /// The spotlight: the panel of a picker that floats near the top.
    SpotlightStyle, "components.spotlight" {
        /// Width of the panel, kept inside the screen.
        width: f32 = 680.0, 160.0 to 4000.0;
        /// Corner radius of the panel.
        radius: f32 = 18.0, 0.0 to 100.0;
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
    }
}

/// The style of every component that has one.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct Components {
    /// The rows of every picker.
    pub picker: PickerStyle,
    /// The spotlight's panel.
    pub spotlight: SpotlightStyle,
}

impl Components {
    /// Every component setting, table by table.
    #[must_use]
    pub fn settings() -> Vec<StyleSetting> {
        [PickerStyle::settings(), SpotlightStyle::settings()].concat()
    }
}
