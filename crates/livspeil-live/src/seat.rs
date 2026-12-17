// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Live on the seat: the settings of the screen it drives (spec slice T3).
//!
//! `seat.toml`, next to `rules.toml` in the desk's config folder, is
//! applied as it is saved, while the session runs (D100; the session
//! host's `settings`):
//!
//! ```toml
//! scale = 1.5              # or "auto" (the default)
//! vrr = "auto"             # or "fullscreen", or "off"
//! scanout = "auto"         # or "on", or "off"
//!
//! [mouse]                  # mice, trackballs, trackpoints
//! natural_scroll = false   # content follows the fingers
//! acceleration = "adaptive" # or "flat"
//! speed = 0.0              # -1 (slowest) to 1
//! scroll_speed = 1.0       # 0.1 to 10 times as far
//!
//! [touchpad]               # the same, and:
//! tap_to_click = true
//! ```
//!
//! Every setting may be left out (the defaults above). A key it does not
//! know, or a value out of range, is an error, so a typo never passes for
//! a setting: the settings stay as they were, and a notice says why. `livspeil-live --scale 1.5` wins over the file. Automatic,
//! the scale comes from the monitor's density ([`auto_scale`]). Variable
//! refresh is for an app that is the whole screen and draws steadily, a
//! game or a video (`auto`, D94 as amended by A38); `fullscreen` asks for
//! it whenever an app is the whole screen, `off` never. Direct scanout,
//! an app's buffer shown as it is with nothing composed, is for a game or
//! a video that is the whole screen (`auto`, D105, as Hyprland does);
//! `on` for any app that is, `off` never.

use std::path::PathBuf;

#[cfg(target_os = "linux")]
use livspeil_floor::server::ContentKind;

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

/// How the pointer speeds up with the hand.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Acceleration {
    /// Faster moves go further.
    #[default]
    Adaptive,
    /// As far as the hand at any speed.
    Flat,
}

/// How one kind of pointing device behaves (`[mouse]`, `[touchpad]`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pointer {
    /// Content follows the fingers: scrolling down moves it up.
    pub natural_scroll: bool,
    /// How the pointer speeds up.
    pub acceleration: Acceleration,
    /// Pointer speed, -1 to 1 (0: the device's own).
    pub speed: f64,
    /// Scrolls go this many times as far, 0.1 to 10.
    pub scroll_speed: f64,
    /// A tap clicks (touchpads only).
    pub tap_to_click: bool,
}

impl Pointer {
    /// A mouse's defaults.
    pub const MOUSE: Pointer = Pointer {
        natural_scroll: false,
        acceleration: Acceleration::Adaptive,
        speed: 0.0,
        scroll_speed: 1.0,
        tap_to_click: false,
    };

    /// A touchpad's defaults: a mouse's, and tapping clicks.
    pub const TOUCHPAD: Pointer = Pointer {
        tap_to_click: true,
        ..Pointer::MOUSE
    };
}

/// When the screen's refresh follows the app's frames.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Vrr {
    /// While an app is the whole screen and draws steadily: a game or a
    /// video, not a still picture (D94, amended by A38).
    #[default]
    Auto,
    /// While any app is the whole screen (D94 as first written).
    Fullscreen,
    /// Never.
    Off,
}

/// When an app that is the whole screen is shown as it is (direct
/// scanout), with nothing composed (D105).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Scanout {
    /// For a game or a video (its content type says so); anything else is
    /// composed. Hyprland's default composes all; its `auto` takes games.
    #[default]
    Auto,
    /// For any app.
    On,
    /// Never: always composed.
    Off,
}

#[cfg(target_os = "linux")]
impl Scanout {
    /// Whether a covering app of content type `kind` may be shown as it is.
    #[must_use]
    pub fn allows(self, kind: ContentKind) -> bool {
        match self {
            Scanout::Auto => matches!(kind, ContentKind::Game | ContentKind::Video),
            Scanout::On => true,
            Scanout::Off => false,
        }
    }
}

/// What `seat.toml` and the command line set.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SeatOptions {
    /// The scale, or automatic (`None`).
    pub scale: Option<f32>,
    /// Variable refresh rate.
    pub vrr: Vrr,
    /// Direct scanout.
    pub scanout: Scanout,
    /// Mice and every pointing device but touchpads.
    pub mouse: Pointer,
    /// Touchpads.
    pub touchpad: Pointer,
}

impl Default for SeatOptions {
    fn default() -> Self {
        SeatOptions {
            scale: None,
            vrr: Vrr::default(),
            scanout: Scanout::default(),
            mouse: Pointer::MOUSE,
            touchpad: Pointer::TOUCHPAD,
        }
    }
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

/// The keys `seat.toml` takes at its top: nothing else is accepted.
pub const KEYS: &[&str] = &["scale", "vrr", "scanout", "mouse", "touchpad"];
/// The keys of `[mouse]`.
pub const MOUSE_KEYS: &[&str] = &["natural_scroll", "acceleration", "speed", "scroll_speed"];
/// The keys of `[touchpad]`: a mouse's, and tapping.
pub const TOUCHPAD_KEYS: &[&str] = &[
    "natural_scroll",
    "acceleration",
    "speed",
    "scroll_speed",
    "tap_to_click",
];

/// `key` is one of `known`, else the mistake, naming the known ones (as
/// the other settings files do; the reference page's test reads it).
fn known(section: Option<&str>, key: &str, known: &[&str]) -> Result<(), String> {
    if known.contains(&key) {
        return Ok(());
    }
    let key = section.map_or_else(|| key.to_owned(), |s| format!("{s}.{key}"));
    let known: Vec<String> = known.iter().map(|k| format!("`{k}`")).collect();
    Err(format!(
        "unknown setting `{key}` (known: {})",
        known.join(", ")
    ))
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
        known(None, key, KEYS)?;
        match (key.as_str(), value) {
            ("scale", toml::Value::String(s)) => out.scale = parse_scale(s)?,
            ("scale", toml::Value::Float(f)) => out.scale = parse_scale(&f.to_string())?,
            ("scale", toml::Value::Integer(i)) => out.scale = parse_scale(&i.to_string())?,
            ("vrr", toml::Value::String(s)) => {
                out.vrr = match s.as_str() {
                    "auto" => Vrr::Auto,
                    "fullscreen" => Vrr::Fullscreen,
                    "off" => Vrr::Off,
                    _ => return Err(format!("vrr {s:?}: \"auto\", \"fullscreen\" or \"off\"")),
                }
            }
            ("scanout", toml::Value::String(s)) => {
                out.scanout = match s.as_str() {
                    "auto" => Scanout::Auto,
                    "on" => Scanout::On,
                    "off" => Scanout::Off,
                    _ => return Err(format!("scanout {s:?}: \"auto\", \"on\" or \"off\"")),
                };
            }
            ("mouse", toml::Value::Table(t)) => {
                out.mouse = parse_pointer("mouse", t, Pointer::MOUSE)?
            }
            ("touchpad", toml::Value::Table(t)) => {
                out.touchpad = parse_pointer("touchpad", t, Pointer::TOUCHPAD)?;
            }
            (other, v) => return Err(format!("{other}: not a {}", v.type_str())),
        }
    }
    Ok(out)
}

/// One `[mouse]` or `[touchpad]` table (`section`) over `defaults`.
fn parse_pointer(section: &str, table: &toml::Table, defaults: Pointer) -> Result<Pointer, String> {
    let mut out = defaults;
    let number = |key: &str, v: &toml::Value, range: std::ops::RangeInclusive<f64>| {
        let n = match v {
            toml::Value::Float(f) => *f,
            #[allow(clippy::cast_precision_loss)]
            toml::Value::Integer(i) => *i as f64,
            _ => f64::NAN,
        };
        if range.contains(&n) {
            Ok(n)
        } else {
            Err(format!(
                "{section}.{key}: a number from {} to {}",
                range.start(),
                range.end()
            ))
        }
    };
    let flag = |key: &str, v: &toml::Value| {
        v.as_bool()
            .ok_or_else(|| format!("{section}.{key}: true or false"))
    };
    let keys = if section == "touchpad" {
        TOUCHPAD_KEYS
    } else {
        MOUSE_KEYS
    };
    for (key, value) in table {
        known(Some(section), key, keys)?;
        match key.as_str() {
            "natural_scroll" => out.natural_scroll = flag(key, value)?,
            "acceleration" => {
                out.acceleration = match value.as_str() {
                    Some("adaptive") => Acceleration::Adaptive,
                    Some("flat") => Acceleration::Flat,
                    _ => {
                        return Err(format!("{section}.acceleration: \"adaptive\" or \"flat\""));
                    }
                }
            }
            "speed" => out.speed = number(key, value, -1.0..=1.0)?,
            "scroll_speed" => out.scroll_speed = number(key, value, 0.1..=10.0)?,
            // Only `[touchpad]` lists it.
            "tap_to_click" => out.tap_to_click = flag(key, value)?,
            other => return Err(format!("{section}.{other}: listed but not read")),
        }
    }
    Ok(out)
}

/// Where `seat.toml` is: `~/.config/livspeil/desk/seat.toml`.
#[must_use]
pub fn seat_path() -> Option<PathBuf> {
    crate::rules_path().map(|rules| rules.with_file_name(SEAT_FILE))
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
        let set = SeatOptions {
            scale: Some(1.25),
            ..SeatOptions::default()
        };
        assert_eq!(set.scale_for((3840, 2160), Some((597, 336))), 1.25);
        assert_eq!(
            SeatOptions::default().scale_for((3840, 2160), Some((597, 336))),
            1.5
        );
    }

    #[test]
    fn pointers_and_vrr_from_the_file() {
        let seat = parse_seat(
            "vrr = \"off\"\n\
             [mouse]\nnatural_scroll = true\nacceleration = \"flat\"\nspeed = -0.5\nscroll_speed = 2\n\
             [touchpad]\ntap_to_click = false\nscroll_speed = 0.5\n",
        )
        .unwrap();
        assert_eq!(seat.vrr, Vrr::Off);
        assert_eq!(
            seat.mouse,
            Pointer {
                natural_scroll: true,
                acceleration: Acceleration::Flat,
                speed: -0.5,
                scroll_speed: 2.0,
                tap_to_click: false,
            }
        );
        assert_eq!(
            seat.touchpad,
            Pointer {
                tap_to_click: false,
                scroll_speed: 0.5,
                ..Pointer::TOUCHPAD
            }
        );
        // Left out: the defaults.
        let plain = parse_seat("").unwrap();
        assert_eq!(
            (plain.vrr, plain.mouse, plain.touchpad),
            (Vrr::Auto, Pointer::MOUSE, Pointer::TOUCHPAD)
        );
        for (text, vrr) in [("auto", Vrr::Auto), ("fullscreen", Vrr::Fullscreen)] {
            let seat = parse_seat(&format!("vrr = {text:?}")).unwrap();
            assert_eq!(seat.vrr, vrr);
        }
        // Typos, wrong types and values out of range are errors that say
        // where.
        for (text, scanout) in [
            ("auto", Scanout::Auto),
            ("on", Scanout::On),
            ("off", Scanout::Off),
        ] {
            assert_eq!(
                parse_seat(&format!("scanout = {text:?}")).unwrap().scanout,
                scanout
            );
        }
        assert_eq!(plain.scanout, Scanout::Auto);
        for bad in [
            "scanout = \"always\"",
            "scanout = true",
            "vrr = \"always\"",
            "vrr = true",
            "mouse = 1",
            "[mouse]\nnatural = true",
            "[mouse]\ntap_to_click = true",
            "[mouse]\nspeed = 2",
            "[mouse]\nspeed = \"fast\"",
            "[touchpad]\nscroll_speed = 0",
            "[touchpad]\nnatural_scroll = \"yes\"",
            "[touchpad]\nacceleration = \"linear\"",
        ] {
            let err = parse_seat(bad).expect_err(bad);
            assert!(!err.is_empty(), "{bad}");
        }
        assert_eq!(
            parse_seat("[mouse]\nspeed = 2").unwrap_err(),
            "mouse.speed: a number from -1 to 1"
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn auto_scanout_is_for_games_and_videos_only() {
        use ContentKind::{Game, None, Photo, Video};
        let allowed = |s: Scanout| [None, Photo, Video, Game].map(|k| s.allows(k));
        assert_eq!(allowed(Scanout::Auto), [false, false, true, true]);
        assert_eq!(allowed(Scanout::On), [true; 4]);
        assert_eq!(allowed(Scanout::Off), [false; 4]);
    }
}
