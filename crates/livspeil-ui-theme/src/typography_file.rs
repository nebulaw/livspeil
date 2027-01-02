// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: MPL-2.0

//! `[fonts]` in `theme.toml`: the family of each role and the values of its
//! profile that the person changes (D128).
//!
//! ```toml
//! [fonts.sans]                # also fonts.display (headings), fonts.mono
//! family = "Inter"            # left out: Livspeil's for the role
//! tracking = -0.01            # em added at every size, or by size:
//! # tracking = { em = -0.0223, scale = 0.185, decay = 0.1745 }
//! optical_size = "auto"       # auto | off
//! weights = { semibold = 650 } # what 400, 500, 600, 700 draw at
//! axes = { wdth = 90 }        # axes held at one value
//! features = ["ss01", "cv11=2"]
//! ```
//!
//! A key left out keeps the value of the family's profile: Livspeil's for
//! the families it ships, else no tracking, its own weights, the optical
//! size following the size and no axes or features.

use std::collections::BTreeMap;
use std::sync::Arc;

use serde::Deserialize;
use toml::Spanned;

use crate::error::ConfigError;
use crate::theme_file::ErrFn;
use crate::typography::{
    FaceProfile, FontAxis, FontFeature, FontRole, OpticalSize, Tracking, Typography,
};

/// The tracking accepted at any size, in em.
const TRACKING: std::ops::RangeInclusive<f64> = -0.2..=0.5;
/// How fast a tracking by size may fade, per pixel.
const DECAY: std::ops::RangeInclusive<f64> = 0.0..=1.0;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RawFonts {
    sans: Option<RawFace>,
    display: Option<RawFace>,
    mono: Option<RawFace>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawFace {
    family: Option<Spanned<String>>,
    tracking: Option<Spanned<RawTracking>>,
    optical_size: Option<Spanned<String>>,
    weights: Option<RawWeights>,
    axes: Option<BTreeMap<Spanned<String>, Spanned<f64>>>,
    features: Option<Vec<Spanned<String>>>,
}

/// `-0.01`, or `{ em, scale, decay }` for `em + scale * e^(-decay * size)`.
#[derive(Deserialize)]
#[serde(untagged)]
enum RawTracking {
    Em(f64),
    BySize {
        #[serde(default)]
        em: f64,
        scale: f64,
        decay: f64,
    },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawWeights {
    regular: Option<Spanned<f64>>,
    medium: Option<Spanned<f64>>,
    semibold: Option<Spanned<f64>>,
    bold: Option<Spanned<f64>>,
}

impl RawFonts {
    /// Apply each role's table over Livspeil's type.
    pub(crate) fn apply(self, type_: &mut Typography, err: &ErrFn<'_>) -> Result<(), ConfigError> {
        for (role, face) in [
            (FontRole::Sans, self.sans),
            (FontRole::Display, self.display),
            (FontRole::Mono, self.mono),
        ] {
            if let Some(face) = face {
                let profile = face.profile(type_.get(role), err)?;
                *type_.get_mut(role) = Arc::new(profile);
            }
        }
        Ok(())
    }
}

impl RawFace {
    /// The profile of the role: its family's, then what the table changes.
    fn profile(self, default: &FaceProfile, err: &ErrFn<'_>) -> Result<FaceProfile, ConfigError> {
        let mut p = match &self.family {
            Some(family) if family.get_ref().trim().is_empty() => {
                return Err(err(family.span(), "a family needs a name".to_owned()));
            }
            Some(family) => FaceProfile::of(family.get_ref().trim()),
            None => default.clone(),
        };
        if let Some(t) = self.tracking {
            p.tracking = tracking(&t, err)?;
        }
        if let Some(o) = self.optical_size {
            p.optical_size = match o.get_ref().as_str() {
                "auto" => OpticalSize::Auto,
                "off" => OpticalSize::Off,
                other => {
                    return Err(err(
                        o.span(),
                        format!("unknown optical_size `{other}` (auto, off)"),
                    ));
                }
            };
        }
        if let Some(w) = self.weights {
            for (slot, value) in [
                (&mut p.weights.regular, w.regular),
                (&mut p.weights.medium, w.medium),
                (&mut p.weights.semibold, w.semibold),
                (&mut p.weights.bold, w.bold),
            ] {
                if let Some(v) = value {
                    *slot = weight(&v, err)?;
                }
            }
        }
        if let Some(axes) = self.axes {
            p.axes = axes
                .into_iter()
                .map(|(tag, value)| {
                    let v = *value.get_ref();
                    if !v.is_finite() {
                        return Err(err(value.span(), "an axis value is a number".to_owned()));
                    }
                    Ok(FontAxis {
                        tag: font_tag(&tag, err)?,
                        value: v as f32,
                    })
                })
                .collect::<Result<_, _>>()?;
        }
        if let Some(features) = self.features {
            p.features = features
                .iter()
                .map(|f| feature(f, err))
                .collect::<Result<_, _>>()?;
        }
        Ok(p)
    }
}

/// A tracking whose value at every size, from zero (`em + scale`) to the
/// largest (`em`), is in [`TRACKING`].
fn tracking(t: &Spanned<RawTracking>, err: &ErrFn<'_>) -> Result<Tracking, ConfigError> {
    let (em, scale, decay) = match *t.get_ref() {
        RawTracking::Em(em) => (em, 0.0, 0.0),
        RawTracking::BySize { em, scale, decay } => (em, scale, decay),
    };
    if !TRACKING.contains(&em) || !TRACKING.contains(&(em + scale)) {
        return Err(err(
            t.span(),
            format!(
                "tracking is in em, between {} and {} at every size",
                TRACKING.start(),
                TRACKING.end()
            ),
        ));
    }
    if !DECAY.contains(&decay) {
        return Err(err(
            t.span(),
            format!(
                "a tracking's decay is between {} and {} per pixel, got {decay}",
                DECAY.start(),
                DECAY.end()
            ),
        ));
    }
    Ok(Tracking {
        em: em as f32,
        scale: scale as f32,
        decay: decay as f32,
    })
}

/// A CSS weight, 1 to 1000.
fn weight(v: &Spanned<f64>, err: &ErrFn<'_>) -> Result<f32, ConfigError> {
    let x = *v.get_ref();
    if !(1.0..=1000.0).contains(&x) {
        return Err(err(
            v.span(),
            format!("a weight is between 1 and 1000, got {x}"),
        ));
    }
    Ok(x as f32)
}

/// A four-letter OpenType tag.
fn font_tag(tag: &Spanned<String>, err: &ErrFn<'_>) -> Result<[u8; 4], ConfigError> {
    let bytes = tag.get_ref().as_bytes();
    match <[u8; 4]>::try_from(bytes) {
        Ok(t) if t.iter().all(|b| b.is_ascii_graphic()) => Ok(t),
        _ => Err(err(
            tag.span(),
            format!("`{}` is not a four-letter OpenType tag", tag.get_ref()),
        )),
    }
}

/// `"tag"` (on) or `"tag=value"`.
fn feature(f: &Spanned<String>, err: &ErrFn<'_>) -> Result<FontFeature, ConfigError> {
    let (tag, value) = match f.get_ref().split_once('=') {
        Some((tag, value)) => (tag, Some(value)),
        None => (f.get_ref().as_str(), None),
    };
    let tag = font_tag(&Spanned::new(f.span(), tag.trim().to_owned()), err)?;
    let value = match value {
        None => 1,
        Some(v) => v.trim().parse::<u16>().map_err(|_| {
            err(
                f.span(),
                format!("feature `{}`: the value is a whole number", f.get_ref()),
            )
        })?,
    };
    Ok(FontFeature { tag, value })
}

#[cfg(test)]
mod tests {
    use crate::{FontFeature, FontRole, OpticalSize, Theme, Tracking, Typography};

    #[test]
    fn a_role_names_its_family_and_keeps_the_rest() {
        let theme = Theme::parse("[fonts.sans]\nfamily = \"Test Sans\"\n").unwrap();
        let type_ = &theme.tokens.typography;
        assert_eq!(type_.sans.family, "Test Sans");
        assert_eq!(type_.sans.tracking, Tracking::NONE);
        assert_eq!(type_.display, Typography::livspeil().display);
        assert_eq!(type_.mono, Typography::livspeil().mono);
    }

    #[test]
    fn a_profile_value_changes_the_default_family() {
        let source = r#"
[fonts.mono]
tracking = 0.02
optical_size = "off"
weights = { semibold = 650 }
axes = { wdth = 90 }
features = ["zero", "cv11=2"]

[fonts.display]
tracking = { em = -0.0223, scale = 0.185, decay = 0.1745 }
"#;
        let theme = Theme::parse(source).unwrap();
        let mono = theme.tokens.typography.get(FontRole::Mono);
        assert_eq!(mono.family, "Geist Mono");
        assert_eq!(mono.tracking, Tracking::constant(0.02));
        let display = theme.tokens.typography.get(FontRole::Display);
        assert!((display.tracking.at(32.0) + 0.0216).abs() < 1e-4);
        assert_eq!(mono.optical_size, OpticalSize::Off);
        assert_eq!(mono.weights.resolve(600.0), 650.0);
        assert_eq!(mono.weights.resolve(400.0), 400.0);
        assert_eq!(mono.axes[0].tag, *b"wdth");
        assert_eq!(
            mono.features,
            [
                FontFeature::ZERO,
                FontFeature {
                    tag: *b"cv11",
                    value: 2
                }
            ]
        );
    }

    #[test]
    fn mistakes_name_their_key() {
        for (source, words) in [
            ("[fonts.sans]\nfamily = \"\"\n", "needs a name"),
            ("[fonts.sans]\ntracking = 2\n", "tracking is in em"),
            ("[fonts.sans]\noptical_size = \"on\"\n", "auto, off"),
            (
                "[fonts.sans]\nweights = { bold = 0 }\n",
                "between 1 and 1000",
            ),
            ("[fonts.sans]\naxes = { width = 90 }\n", "four-letter"),
            ("[fonts.sans]\nfeatures = [\"ss01=x\"]\n", "whole number"),
            ("[fonts.serif]\nfamily = \"X\"\n", "serif"),
        ] {
            let e = Theme::parse(source).unwrap_err().to_string();
            assert!(e.contains(words), "{source:?}: {e}");
        }
    }
}
