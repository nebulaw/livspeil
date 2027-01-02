// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: MPL-2.0

//! Livspeil UI theme: what everything looks like and how it moves, as data.
//! No drawing, no windowing, no GPU: other UI crates read it.
//!
//! # How the parts fit
//!
//! - [`Theme`] is what a view reads: the [`Tokens`] (spacing, [`Radii`],
//!   [`TypeScale`], [`IconSizes`], shadows per [`Elevation`] for each
//!   [`Scheme`]) plus the person's choices (scheme, material
//!   [`Tier`], colors). [`Theme::colors`] gives the [`ColorRoles`] of the
//!   active scheme (surfaces, text, accent, edges, row highlight...),
//!   [`Theme::shadow`] the [`Shadow`] of an elevation in that scheme,
//!   [`Theme::material`] the [`MaterialRecipe`] of a [`Material`] at the
//!   active tier (T0 no blur, T1 reduced, T2 full), [`Theme::metrics`] the
//!   [`Metrics`] (body sizes, row height).
//! - [`Typography`] (in the tokens) names the family of each [`FontRole`]
//!   (sans, display, mono) with its [`FaceProfile`]: what Livspeil knows
//!   about a family as data ([`Tracking`], [`Weights`], [`OpticalSize`], axes,
//!   [`FontFeature`]s), D128. The text engine draws from profiles only.
//! - [`Color`] is OKLab with straight alpha, written in config as OKLCH.
//! - [`MotionConfig`] says how things move: three classes ([`MotionClass`]:
//!   micro, standard, large), each a [`Style`] in the active
//!   [`MotionProfile`] (calm, fluid, snappy, off), scaled by speed and
//!   adjusted per scope (`[overrides.<scope>]`, [`ScopeOverride`]; Live uses
//!   `windows` and `workspaces`). Built-in profiles are bounded timed curves;
//!   custom profile entries may still use [`SpringSpec`] values. The
//!   [`MotionConfig::resolve`] path preserves that configured style, while
//!   [`MotionConfig::resolve_settled`] applies the no-overshoot policy for
//!   ordinary key, button, menu and workspace changes. Under Reduce Motion,
//!   [`PropertyKind::Movement`] becomes instant and [`PropertyKind::Appearance`]
//!   (color, opacity) keeps the Calm style without overshoot.
//! - A [`MotionSpec`] runs a [`Style`]: a spring or a timed curve
//!   ([`Easing`]). [`Motion`] is the one evaluator for both: value and
//!   velocity as a pure function of the time passed in, continuing from the
//!   speed it starts with.
//! - Config files live in `~/.config/livspeil/ui/` ([`config_dir`]):
//!   `motion.toml` ([`MotionConfig::parse`]) and `theme.toml`
//!   ([`Theme::parse`]), merged over the defaults. [`ConfigWatcher`] polls
//!   them (and any file an app adds, [`ConfigKind::Raw`]) and yields typed
//!   [`ConfigEvent`]s for hot reload. Formats: `docs/configuration.md`.
//!
//! # Rules it keeps
//!
//! - Defaults are neutral (D84): surfaces, the accent, the focus ring,
//!   edges and highlights have chroma 0; only danger, warning and success
//!   carry a hue. `DESIGN.md` has the why.
//! - Config is strict: an unknown key, a bad value or a value out of range
//!   is a [`ConfigError`] with line and column ([`line_col`]). The watcher
//!   reports it as [`ConfigEvent::Error`] and sends no new config, so an
//!   app keeps the last good one. Nothing here panics on a config file.
//! - The accent stays readable: [`Theme::accent`] pushes its lightness away
//!   from the surface ([`clamp_contrast`]).

mod color;
mod components;
mod error;
mod motion;
mod theme_file;
mod tokens;
mod typography;
mod typography_file;
mod watch;

pub use color::{Color, ColorParseError};
pub use components::{
    ButtonStyle, Components, DockStyle, KeyRecorderStyle, LauncherStyle, NavListStyle,
    PickerSearchStyle, PickerStyle, SettingKind, SettingsStyle, SliderStyle, StepperStyle,
    StyleSetting, SwatchStyle, TileStyle, ToastStyle,
};
pub use error::{ConfigError, line_col};
pub use motion::config::{
    MOTION_FILE, MotionClass, MotionConfig, MotionProfile, PropertyKind, ScopeOverride,
};
pub use motion::eval::{MAX_MOTION_SECONDS, Motion, Rest, Sample, spring_step};
pub use motion::interrupt::{ChangeKind, Interrupt};
pub use motion::style::{Easing, MotionSpec, SpringSpec, Style};
pub use theme_file::THEME_FILE;
pub use tokens::{
    COLOR_ROLE_NAMES, ColorRoles, Elevation, IconSizes, Material, MaterialRecipe, Metrics, Radii,
    Scheme, Shadow, ShadowLayer, Spacing, Theme, Tier, Tokens, TypeScale, clamp_contrast,
    material_recipe,
};
pub use typography::{
    FALLBACKS, FaceProfile, Fallbacks, FontAxis, FontFeature, FontRole, OpticalSize,
    SHIPPED_FAMILIES, Tracking, Typography, Weights,
};
pub use watch::{
    Clock, ConfigEvent, ConfigFs, ConfigKind, ConfigWatcher, StdFs, SystemClock, config_dir,
};
