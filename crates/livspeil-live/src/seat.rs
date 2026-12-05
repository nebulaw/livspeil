// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Live on the seat: the settings of the screen it drives (spec slice T3).
//!
//! `seat.toml`, next to `rules.toml` in the desk's config folder, is read
//! once when the session starts:
//!
//! ```toml
//! scale = 1.5     # or "auto" (the default)
//! ```
//!
//! `livspeil-live --scale 1.5` wins over the file. Automatic, the scale
//! comes from the monitor's density ([`auto_scale`]).

use std::path::{Path, PathBuf};

/// The file's name, in the desk's config folder.
pub const SEAT_FILE: &str = "seat.toml";

/// The density one logical pixel is drawn at, in pixels per inch: a
/// 27-inch 1440p monitor (109) stays at 1.
const BASE_DPI: f64 = 110.0;

/// The smallest and largest scale [`auto_scale`] picks.
const RANGE: (f64, f64) = (1.0, 3.0);

/// The scale for a monitor of `size` pixels and `size_mm` millimetres:
/// its density over [`BASE_DPI`], to the nearest quarter, from 1 to 3.
/// 1 when the monitor does not say its size, or says one too small to be
/// a screen's (some TVs and projectors give their aspect ratio, 16 by 9).
#[must_use]
pub fn auto_scale(size: (u32, u32), size_mm: Option<(u32, u32)>) -> f32 {
    let Some((w_mm, h_mm)) = size_mm else {
        return 1.0;
    };
    if w_mm < 100 || h_mm < 60 || size.0 == 0 {
        return 1.0;
    }
    let dpi = f64::from(size.0) / (f64::from(w_mm) / 25.4);
    let scale = (dpi / BASE_DPI * 4.0).round() / 4.0;
    #[allow(clippy::cast_possible_truncation)]
    let scale = scale.clamp(RANGE.0, RANGE.1) as f32;
    scale
}

/// What `seat.toml` and the command line set.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SeatOptions {
    /// The scale, or automatic (`None`).
    pub scale: Option<f32>,
}

impl SeatOptions {
    /// The scale for a monitor: the one set, else [`auto_scale`].
    #[must_use]
    pub fn scale_for(&self, size: (u32, u32), size_mm: Option<(u32, u32)>) -> f32 {
        self.scale.unwrap_or_else(|| auto_scale(size, size_mm))
    }
}

/// A scale as written (`--scale`, or `scale` in the file): from 0.5 to 4.
///
/// # Errors
/// The message for a value that is not one.
pub fn parse_scale(value: &str) -> Result<Option<f32>, String> {
    if value == "auto" {
        return Ok(None);
    }
    match value.parse::<f32>() {
        Ok(s) if (0.5..=4.0).contains(&s) => Ok(Some(s)),
        _ => Err(format!(
            "scale {value:?}: \"auto\" or a number from 0.5 to 4"
        )),
    }
}

/// Read `seat.toml` from `text`.
///
/// # Errors
/// The message for a file that does not read; unknown keys are errors
/// too (a typo must not pass for a setting).
pub fn parse_seat(text: &str) -> Result<SeatOptions, String> {
    let table: toml::Table = text.parse().map_err(|e| format!("{e}"))?;
    let mut out = SeatOptions::default();
    for (key, value) in &table {
        match (key.as_str(), value) {
            ("scale", toml::Value::String(s)) => out.scale = parse_scale(s)?,
            ("scale", toml::Value::Float(f)) => out.scale = parse_scale(&f.to_string())?,
            ("scale", toml::Value::Integer(i)) => out.scale = parse_scale(&i.to_string())?,
            (other, _) => return Err(format!("unknown setting {other:?}")),
        }
    }
    Ok(out)
}

/// Where `seat.toml` is: `~/.config/livspeil/desk/seat.toml`.
#[must_use]
pub fn seat_path() -> Option<PathBuf> {
    crate::rules_path().map(|rules| rules.with_file_name(SEAT_FILE))
}

/// The options in the file at `path`; a missing file is the defaults.
///
/// # Errors
/// The message for a file that cannot be read or does not read.
pub fn load_seat(path: &Path) -> Result<SeatOptions, String> {
    match std::fs::read_to_string(path) {
        Ok(text) => parse_seat(&text).map_err(|e| format!("{}: {e}", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(SeatOptions::default()),
        Err(e) => Err(format!("{}: {e}", path.display())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_scale_follows_the_monitors_density() {
        // 27-inch 1440p (597 by 336 mm): 109 ppi.
        assert_eq!(auto_scale((2560, 1440), Some((597, 336))), 1.0);
        // 27-inch 4K: 163 ppi.
        assert_eq!(auto_scale((3840, 2160), Some((597, 336))), 1.5);
        // 24-inch 4K: 185 ppi.
        assert_eq!(auto_scale((3840, 2160), Some((527, 296))), 1.75);
        // 13-inch 2560x1600 laptop: 227 ppi.
        assert_eq!(auto_scale((2560, 1600), Some((286, 179))), 2.0);
        // 15.6-inch 1080p: 141 ppi.
        assert_eq!(auto_scale((1920, 1080), Some((344, 194))), 1.25);
        // A 65-inch 4K TV is below 1: 1.
        assert_eq!(auto_scale((3840, 2160), Some((1430, 800))), 1.0);
        // No size, or an aspect ratio for one.
        assert_eq!(auto_scale((3840, 2160), None), 1.0);
        assert_eq!(auto_scale((3840, 2160), Some((16, 9))), 1.0);
        assert_eq!(auto_scale((3840, 2160), Some((160, 90))), 3.0, "capped");
    }

    #[test]
    fn the_file_and_the_flag() {
        assert_eq!(parse_seat("").unwrap(), SeatOptions::default());
        assert_eq!(parse_seat("scale = 1.5").unwrap().scale, Some(1.5));
        assert_eq!(parse_seat("scale = 2").unwrap().scale, Some(2.0));
        assert_eq!(parse_seat("scale = \"auto\"").unwrap().scale, None);
        assert!(parse_seat("scale = 9").is_err());
        assert!(parse_seat("scael = 1.5").is_err(), "a typo is an error");
        assert_eq!(parse_scale("1.25"), Ok(Some(1.25)));
        assert!(parse_scale("big").is_err());
        let set = SeatOptions { scale: Some(1.25) };
        assert_eq!(set.scale_for((3840, 2160), Some((597, 336))), 1.25);
        assert_eq!(
            SeatOptions::default().scale_for((3840, 2160), Some((597, 336))),
            1.5
        );
    }
}
