// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: MPL-2.0

//! Motion profiles and `motion.toml`.

use std::collections::BTreeMap;
use std::time::Duration;

use serde::Deserialize;
use toml::Spanned;

use super::interrupt::{ChangeKind, Interrupt};
use super::style::{Easing, MotionSpec, SpringSpec, Style};
use crate::error::ConfigError;

/// File name used in error messages.
pub const MOTION_FILE: &str = "motion.toml";

/// The three motion classes of a profile.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum MotionClass {
    /// Hover, press, toggle.
    Micro,
    /// Menus, popovers, selection.
    Standard,
    /// Panels, window tokens, camera moves. At most two run at once.
    Large,
    /// The desktop's windows and workspaces.
    Window,
}

/// What an animated property does visually; decides the Reduce Motion path.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PropertyKind {
    /// Position, scale, rotation: replaced by an instant change under Reduce Motion.
    Movement,
    /// Color and opacity: kept, but without overshoot, under Reduce Motion.
    Appearance,
}

/// Styles for the three motion classes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MotionProfile {
    /// Hover, press, toggle.
    pub micro: Style,
    /// Menus, popovers, selection.
    pub standard: Style,
    /// Panels, window tokens, camera moves.
    pub large: Style,
    /// The desktop's windows and workspaces.
    pub window: Style,
}

impl MotionProfile {
    /// The style for `class`.
    #[must_use]
    pub fn style(&self, class: MotionClass) -> Style {
        match class {
            MotionClass::Micro => self.micro,
            MotionClass::Standard => self.standard,
            MotionClass::Large => self.large,
            MotionClass::Window => self.window,
        }
    }

    /// The default curve shape: fast to respond, with no overshoot.
    const DEFAULT_EASING: Easing = Easing::CubicBezier(0.2, 0.8, 0.2, 1.0);

    /// The default profile: short, bounded curves for Livspeil's own UI.
    pub const SNAPPY: MotionProfile = MotionProfile {
        micro: Style::Curve {
            duration: 0.10,
            easing: Self::DEFAULT_EASING,
        },
        standard: Style::Curve {
            duration: 0.16,
            easing: Self::DEFAULT_EASING,
        },
        large: Style::Curve {
            duration: 0.24,
            easing: Self::DEFAULT_EASING,
        },
        window: Style::Curve {
            duration: 0.44,
            easing: Easing::Settle,
        },
    };
    /// A slower bounded curve profile.
    pub const FLUID: MotionProfile = MotionProfile {
        micro: Style::Curve {
            duration: 0.14,
            easing: Self::DEFAULT_EASING,
        },
        standard: Style::Curve {
            duration: 0.22,
            easing: Self::DEFAULT_EASING,
        },
        large: Style::Curve {
            duration: 0.34,
            easing: Self::DEFAULT_EASING,
        },
        window: Style::Curve {
            duration: 0.62,
            easing: Easing::Settle,
        },
    };
    /// A slow bounded curve profile for Reduce Motion appearance fades.
    pub const CALM: MotionProfile = MotionProfile {
        micro: Style::Curve {
            duration: 0.18,
            easing: Self::DEFAULT_EASING,
        },
        standard: Style::Curve {
            duration: 0.28,
            easing: Self::DEFAULT_EASING,
        },
        large: Style::Curve {
            duration: 0.42,
            easing: Self::DEFAULT_EASING,
        },
        window: Style::Curve {
            duration: 0.77,
            easing: Easing::Settle,
        },
    };
    /// Everything instant.
    pub const OFF: MotionProfile = MotionProfile {
        micro: Style::Curve {
            duration: 0.0,
            easing: Easing::Linear,
        },
        standard: Style::Curve {
            duration: 0.0,
            easing: Easing::Linear,
        },
        large: Style::Curve {
            duration: 0.0,
            easing: Easing::Linear,
        },
        window: Style::Curve {
            duration: 0.0,
            easing: Easing::Linear,
        },
    };

    /// The built-in profile called `name`, if any.
    #[must_use]
    pub fn builtin(name: &str) -> Option<MotionProfile> {
        match name {
            "snappy" => Some(Self::SNAPPY),
            "fluid" => Some(Self::FLUID),
            "calm" => Some(Self::CALM),
            "off" => Some(Self::OFF),
            _ => None,
        }
    }
}

/// Per-scope adjustments (`[overrides.<scope>]`).
#[derive(Clone, Debug, PartialEq, Default)]
pub struct ScopeOverride {
    /// Use another profile in this scope.
    pub profile: Option<String>,
    /// Multiplies the global speed in this scope.
    pub speed: Option<f32>,
    /// Replaces the global `reduce_motion` in this scope.
    pub reduce_motion: Option<bool>,
}

/// The parsed `motion.toml`, merged over the built-in defaults.
#[derive(Clone, Debug, PartialEq)]
pub struct MotionConfig {
    /// Active profile name.
    pub profile: String,
    /// Global speed multiplier; 0 = instant.
    pub speed: f32,
    /// Replace movement with fades.
    pub reduce_motion: bool,
    /// All profiles: built-ins (possibly overridden) and custom ones.
    pub profiles: BTreeMap<String, MotionProfile>,
    /// Per-scope overrides.
    pub overrides: BTreeMap<String, ScopeOverride>,
    /// The person's `interrupt` for every kind of change, if set.
    pub interrupt: Option<Interrupt>,
    /// The person's `interrupt` for single kinds (`[changes.<kind>]`).
    pub change_interrupt: BTreeMap<ChangeKind, Interrupt>,
    /// The person's `speed` for single kinds (`[changes.<kind>]`).
    pub change_speed: BTreeMap<ChangeKind, f32>,
}

impl Default for MotionConfig {
    fn default() -> Self {
        let profiles = ["snappy", "fluid", "calm", "off"]
            .into_iter()
            .filter_map(|n| MotionProfile::builtin(n).map(|p| (n.to_owned(), p)))
            .collect();
        MotionConfig {
            profile: "snappy".to_owned(),
            speed: 1.0,
            reduce_motion: false,
            profiles,
            overrides: BTreeMap::new(),
            interrupt: None,
            change_interrupt: BTreeMap::new(),
            change_speed: BTreeMap::new(),
        }
    }
}

impl MotionConfig {
    /// The active profile (falls back to Snappy if the name is unknown,
    /// which parsing never allows).
    #[must_use]
    pub fn active_profile(&self) -> MotionProfile {
        self.profile_named(&self.profile)
    }

    fn profile_named(&self, name: &str) -> MotionProfile {
        self.profiles
            .get(name)
            .copied()
            .or_else(|| MotionProfile::builtin(name))
            .unwrap_or(MotionProfile::SNAPPY)
    }

    /// Effective speed in `scope` (global speed times the scope's override).
    #[must_use]
    pub fn speed(&self, scope: Option<&str>) -> f32 {
        let factor = scope
            .and_then(|s| self.overrides.get(s))
            .and_then(|o| o.speed)
            .unwrap_or(1.0);
        self.speed * factor
    }

    /// Whether Reduce Motion is on in `scope`.
    #[must_use]
    pub fn reduce_motion(&self, scope: Option<&str>) -> bool {
        scope
            .and_then(|s| self.overrides.get(s))
            .and_then(|o| o.reduce_motion)
            .unwrap_or(self.reduce_motion)
    }

    /// Resolve how a property of `kind` in motion `class` animates in `scope`.
    ///
    /// - speed 0 (global or scoped) or the `off` profile: instant;
    /// - Reduce Motion: movement is instant; appearance uses the Calm
    ///   profile's style for `class`, without overshoot;
    /// - otherwise the profile's style with its time scaled by `speed`.
    #[must_use]
    pub fn resolve(
        &self,
        scope: Option<&str>,
        class: MotionClass,
        kind: PropertyKind,
    ) -> MotionSpec {
        let over = scope.and_then(|s| self.overrides.get(s));
        let profile_name = over
            .and_then(|o| o.profile.as_deref())
            .unwrap_or(&self.profile);
        let speed = self.speed(scope);
        if speed <= 0.0 || !speed.is_finite() {
            return MotionSpec::Instant;
        }
        let style = if self.reduce_motion(scope) {
            if kind == PropertyKind::Movement {
                return MotionSpec::Instant;
            }
            // What would move fades instead. A window's length is for a way
            // to go; a fade that long is only slow.
            let class = match class {
                MotionClass::Window => MotionClass::Standard,
                other => other,
            };
            self.profile_named("calm").style(class).without_overshoot()
        } else {
            self.profile_named(profile_name).style(class)
        };
        if style.is_instant() {
            MotionSpec::Instant
        } else {
            MotionSpec::Run(style.at_speed(speed))
        }
    }

    /// Resolve a motion that must not pass its target.
    ///
    /// This is the policy boundary for key, button, menu and workspace
    /// changes. An explicit release path can use [`Self::resolve`] to retain
    /// a configured spring's damping and release velocity.
    #[must_use]
    pub fn resolve_settled(
        &self,
        scope: Option<&str>,
        class: MotionClass,
        kind: PropertyKind,
    ) -> MotionSpec {
        self.resolve(scope, class, kind).without_overshoot()
    }

    /// The spec a tween of `duration` under `easing` resolves to: that
    /// curve sped up for `scope`, or instant when the scope's motion is off
    /// or reduced (a tween of [`PropertyKind::Movement` always is under
    /// Reduce Motion). One rule for every tween, in the element tree and in
    /// widgets alike.
    #[must_use]
    pub fn tween(
        &self,
        scope: Option<&str>,
        duration: Duration,
        easing: Easing,
        kind: PropertyKind,
    ) -> MotionSpec {
        match self.resolve(scope, MotionClass::Micro, kind) {
            MotionSpec::Instant => MotionSpec::Instant,
            MotionSpec::Run(_) => {
                let speed = self.speed(scope).max(1e-3);
                MotionSpec::Run(Style::curve(duration, easing).at_speed(speed))
            }
        }
    }

    /// How a property of a window or a workspace moves in a change of `kind`:
    /// the style of the kind's class in its scope ([`Self::resolve`]), as
    /// many times faster as the kind's own `speed` says. This keeps a
    /// spring's damping; what no pointer let go is settled with
    /// [`MotionSpec::without_overshoot`].
    #[must_use]
    pub fn resolve_change(&self, kind: ChangeKind, property: PropertyKind) -> MotionSpec {
        let speed = self
            .change_speed
            .get(&kind)
            .copied()
            .unwrap_or_else(|| kind.builtin_speed());
        match self.resolve(Some(kind.scope()), kind.class(), property) {
            MotionSpec::Run(style) if speed > 0.0 => {
                let style = match kind {
                    ChangeKind::Nudge => style.out_and_back(),
                    _ => style,
                };
                MotionSpec::Run(style.at_speed(speed))
            }
            _ => MotionSpec::Instant,
        }
    }

    /// What a new change of `kind` does to a running motion (D106). The
    /// person's setting for the kind wins over their setting for all kinds,
    /// which wins over the built-in default for the kind, which wins over
    /// the built-in default for all (`continue`). A grab by finger or
    /// pointer never asks: it always continues.
    #[must_use]
    pub fn resolve_interrupt(&self, kind: ChangeKind) -> Interrupt {
        self.change_interrupt
            .get(&kind)
            .copied()
            .or(self.interrupt)
            .unwrap_or_else(|| kind.builtin_interrupt())
    }

    /// Parse `motion.toml` source, merging it over the defaults.
    ///
    /// Parsing is strict: unknown keys, wrong types, unknown profile names
    /// and out-of-range numbers are errors with a line and column.
    ///
    /// # Errors
    /// Returns a [`ConfigError`] located at the offending value.
    pub fn parse(source: &str) -> Result<MotionConfig, ConfigError> {
        let raw: RawMotion =
            toml::from_str(source).map_err(|e| ConfigError::from_toml(MOTION_FILE, source, &e))?;
        let err = |span: std::ops::Range<usize>, msg: String| {
            ConfigError::at(MOTION_FILE, source, Some(span), msg)
        };
        let mut config = MotionConfig::default();

        for (name, raw_profile) in raw.profiles {
            let span = raw_profile.span();
            let raw_profile = raw_profile.into_inner();
            let base = MotionProfile::builtin(&name);
            let pick = |field: Option<Spanned<RawSpring>>,
                        fallback: Option<Style>,
                        class: &str|
             -> Result<Style, ConfigError> {
                match field {
                    Some(s) => spring_from_raw(s, &err).map(Style::Spring),
                    None => fallback.ok_or_else(|| {
                        err(
                            span.clone(),
                            format!("custom profile `{name}` must define `{class}`"),
                        )
                    }),
                }
            };
            let micro = pick(raw_profile.micro, base.map(|b| b.micro), "micro")?;
            let standard = pick(raw_profile.standard, base.map(|b| b.standard), "standard")?;
            let names_large = raw_profile.large.is_some();
            let large = pick(raw_profile.large, base.map(|b| b.large), "large")?;
            let profile = MotionProfile {
                micro,
                standard,
                large,
                // Without one, windows move as the large things the profile
                // names, or as the built-in one has them.
                window: pick(
                    raw_profile.window,
                    if names_large {
                        Some(large)
                    } else {
                        base.map(|b| b.window)
                    },
                    "window",
                )?,
            };
            config.profiles.insert(name, profile);
        }

        if let Some(profile) = raw.profile {
            let span = profile.span();
            let name = profile.into_inner();
            if !config.profiles.contains_key(&name) {
                return Err(err(span, unknown_profile(&name, &config)));
            }
            config.profile = name;
        }
        if let Some(speed) = raw.speed {
            config.speed = speed_from_raw(speed, &err)?;
        }
        if let Some(reduce) = raw.reduce_motion {
            config.reduce_motion = reduce;
        }
        if let Some(all) = raw.interrupt {
            config.interrupt = Some(interrupt_from_raw(all, &err)?);
        }
        for (name, raw_change) in raw.changes {
            let span = raw_change.span();
            let Some(kind) = ChangeKind::from_name(&name) else {
                return Err(err(span, unknown_change(&name)));
            };
            let raw_change = raw_change.into_inner();
            if let Some(speed) = raw_change.speed {
                config
                    .change_speed
                    .insert(kind, speed_from_raw(speed, &err)?);
            }
            if let Some(value) = raw_change.interrupt {
                config
                    .change_interrupt
                    .insert(kind, interrupt_from_raw(value, &err)?);
            }
        }
        for (scope, raw_over) in raw.overrides {
            let raw_over = raw_over.into_inner();
            let mut over = ScopeOverride {
                reduce_motion: raw_over.reduce_motion,
                ..ScopeOverride::default()
            };
            if let Some(profile) = raw_over.profile {
                let span = profile.span();
                let name = profile.into_inner();
                if !config.profiles.contains_key(&name) {
                    return Err(err(span, unknown_profile(&name, &config)));
                }
                over.profile = Some(name);
            }
            if let Some(speed) = raw_over.speed {
                over.speed = Some(speed_from_raw(speed, &err)?);
            }
            config.overrides.insert(scope, over);
        }
        Ok(config)
    }
}

fn unknown_profile(name: &str, config: &MotionConfig) -> String {
    let known: Vec<&str> = config.profiles.keys().map(String::as_str).collect();
    format!("unknown profile `{name}` (known: {})", known.join(", "))
}

fn unknown_change(name: &str) -> String {
    let known: Vec<&str> = ChangeKind::ALL.into_iter().map(ChangeKind::name).collect();
    format!(
        "unknown kind of change `{name}` (known: {})",
        known.join(", ")
    )
}

fn interrupt_from_raw(value: Spanned<String>, err: &ErrFn<'_>) -> Result<Interrupt, ConfigError> {
    Interrupt::from_name(value.get_ref()).ok_or_else(|| {
        err(
            value.span(),
            format!(
                "interrupt must be `continue` or `finish`, got `{}`",
                value.get_ref()
            ),
        )
    })
}

type ErrFn<'a> = dyn Fn(std::ops::Range<usize>, String) -> ConfigError + 'a;

fn speed_from_raw(speed: Spanned<f64>, err: &ErrFn<'_>) -> Result<f32, ConfigError> {
    let span = speed.span();
    let v = *speed.get_ref();
    if !v.is_finite() || !(0.0..=100.0).contains(&v) {
        return Err(err(
            span,
            format!("speed must be between 0 and 100, got {v}"),
        ));
    }
    #[allow(clippy::cast_possible_truncation)]
    Ok(v as f32)
}

fn spring_from_raw(raw: Spanned<RawSpring>, err: &ErrFn<'_>) -> Result<SpringSpec, ConfigError> {
    let raw = raw.into_inner();
    let (rs, r) = (raw.response.span(), *raw.response.get_ref());
    if !r.is_finite() || !(0.0..=10.0).contains(&r) {
        return Err(err(
            rs,
            format!("response must be between 0 and 10 seconds, got {r}"),
        ));
    }
    let (ds, d) = (raw.damping.span(), *raw.damping.get_ref());
    if !d.is_finite() || d <= 0.0 || d > 10.0 {
        return Err(err(ds, format!("damping must be in (0, 10], got {d}")));
    }
    #[allow(clippy::cast_possible_truncation)]
    Ok(SpringSpec::new(r as f32, d as f32))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawMotion {
    profile: Option<Spanned<String>>,
    speed: Option<Spanned<f64>>,
    reduce_motion: Option<bool>,
    interrupt: Option<Spanned<String>>,
    #[serde(default)]
    changes: BTreeMap<String, Spanned<RawChange>>,
    #[serde(default)]
    profiles: BTreeMap<String, Spanned<RawProfile>>,
    #[serde(default)]
    overrides: BTreeMap<String, Spanned<RawOverride>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawProfile {
    micro: Option<Spanned<RawSpring>>,
    standard: Option<Spanned<RawSpring>>,
    large: Option<Spanned<RawSpring>>,
    window: Option<Spanned<RawSpring>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawSpring {
    response: Spanned<f64>,
    damping: Spanned<f64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawOverride {
    profile: Option<Spanned<String>>,
    speed: Option<Spanned<f64>>,
    reduce_motion: Option<bool>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawChange {
    speed: Option<Spanned<f64>>,
    interrupt: Option<Spanned<String>>,
}
