// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: MPL-2.0

//! The type as data (D128): which family draws each role, and what
//! Livspeil knows about a family, its [`FaceProfile`] (tracking, the weights
//! its named weights draw at, the axes and features it is set with).
//!
//! The text engine reads profiles and nothing else: no family's behaviour
//! is code. Livspeil's own families are described by the profiles of
//! [`FaceProfile::shipped`]; [`Typography::livspeil`] is the default type,
//! IBM Plex Sans for the interface and headings and Geist Mono for mono
//! (D99, D127).

use std::fmt;
use std::hash::{Hash, Hasher};
use std::sync::{Arc, LazyLock};

/// The interface and body family by default: IBM Plex Sans (D127), by the
/// name in its variable file, which keeps it apart from an installed
/// static "IBM Plex Sans".
const PLEX: &str = "IBM Plex Sans Var";
/// The mono by default (D99).
const GEIST_MONO: &str = "Geist Mono";

/// What a run of text is: the role picks the family from the theme.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum FontRole {
    /// Interface and body text.
    #[default]
    Sans,
    /// Headings and display.
    Display,
    /// Monospaced text: code, figures in the Debug modes.
    Mono,
}

impl FontRole {
    /// Every role, in the order Settings shows them.
    pub const ALL: [FontRole; 3] = [FontRole::Sans, FontRole::Display, FontRole::Mono];

    /// The role's table in `theme.toml` (`[fonts.sans]`).
    #[must_use]
    pub const fn key(self) -> &'static str {
        match self {
            FontRole::Sans => "sans",
            FontRole::Display => "display",
            FontRole::Mono => "mono",
        }
    }
}

/// An OpenType feature setting, e.g. `tnum=1` (tabular figures).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct FontFeature {
    /// The four-byte feature tag.
    pub tag: [u8; 4],
    /// Its value (0 off, 1 on, or an alternate index).
    pub value: u16,
}

impl FontFeature {
    /// Tabular figures (numbers in parameter fields line up).
    pub const TNUM: FontFeature = FontFeature::on(*b"tnum");
    /// Stylistic set 1; what it changes is the face's own.
    pub const SS01: FontFeature = FontFeature::on(*b"ss01");
    /// Slashed zero.
    pub const ZERO: FontFeature = FontFeature::on(*b"zero");

    /// `tag` turned on.
    #[must_use]
    pub const fn on(tag: [u8; 4]) -> Self {
        FontFeature { tag, value: 1 }
    }

    /// `tag` turned off.
    #[must_use]
    pub const fn off(tag: [u8; 4]) -> Self {
        FontFeature { tag, value: 0 }
    }

    /// `features` after `defaults`, a later setting of a tag replacing an
    /// earlier one.
    #[must_use]
    pub fn merged(defaults: &[FontFeature], features: &[FontFeature]) -> Vec<FontFeature> {
        let mut all: Vec<FontFeature> = defaults
            .iter()
            .filter(|d| !features.iter().any(|f| f.tag == d.tag))
            .copied()
            .collect();
        all.extend_from_slice(features);
        all
    }
}

impl fmt::Display for FontFeature {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}={}", String::from_utf8_lossy(&self.tag), self.value)
    }
}

/// A variation axis held at one value (`wdth=90`).
#[derive(Clone, Copy, Debug)]
pub struct FontAxis {
    /// The four-byte axis tag.
    pub tag: [u8; 4],
    /// Its value, in the axis's own units.
    pub value: f32,
}

/// The CSS weights the four named weights draw at in one family.
#[derive(Clone, Copy, Debug)]
pub struct Weights {
    /// What 400 draws at.
    pub regular: f32,
    /// What 500 draws at.
    pub medium: f32,
    /// What 600 draws at.
    pub semibold: f32,
    /// What 700 draws at.
    pub bold: f32,
}

impl Weights {
    /// Each named weight at its CSS value.
    pub const CSS: Weights = Weights {
        regular: 400.0,
        medium: 500.0,
        semibold: 600.0,
        bold: 700.0,
    };

    /// The weight `css` draws at: a named weight (400, 500, 600, 700) at
    /// its value here, any other as asked. The family's faces then give the
    /// nearest they have, by CSS font matching; nothing is synthesized.
    #[must_use]
    pub fn resolve(&self, css: f32) -> f32 {
        [
            (Weights::CSS.regular, self.regular),
            (Weights::CSS.medium, self.medium),
            (Weights::CSS.semibold, self.semibold),
            (Weights::CSS.bold, self.bold),
        ]
        .into_iter()
        .find(|(named, _)| named.to_bits() == css.to_bits())
        .map_or(css, |(_, drawn)| drawn)
    }

    fn bits(&self) -> [u32; 4] {
        [self.regular, self.medium, self.semibold, self.bold].map(f32::to_bits)
    }
}

/// Whether the optical size axis follows the text size.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum OpticalSize {
    /// It follows the text size, as CSS `font-optical-sizing: auto`; a face
    /// without the axis ignores it.
    #[default]
    Auto,
    /// The face's default optical size at every size.
    Off,
}

/// What Livspeil knows about a family: how text in it is set.
#[derive(Clone, Debug)]
pub struct FaceProfile {
    /// The family, as its fonts name it.
    pub family: String,
    /// What people call the family, where it is shown or chosen: the
    /// family's name unless its fonts name it otherwise ("IBM Plex Sans"
    /// for the file's "IBM Plex Sans Var"). It does not change what is
    /// drawn.
    pub name: String,
    /// Letter spacing added at every size, in em.
    pub tracking: f32,
    /// The weights the named weights draw at.
    pub weights: Weights,
    /// Whether the optical size follows the text size.
    pub optical_size: OpticalSize,
    /// Axes held at one value.
    pub axes: Vec<FontAxis>,
    /// Features on in all text of the family, before the text's own.
    pub features: Vec<FontFeature>,
}

impl FaceProfile {
    /// The profile of a family Livspeil does not describe: its own spacing,
    /// its own weights, the optical size following the text size, no axes
    /// or features set.
    #[must_use]
    pub fn new(family: impl Into<String>) -> Self {
        let family = family.into();
        FaceProfile {
            name: family.clone(),
            family,
            tracking: 0.0,
            weights: Weights::CSS,
            optical_size: OpticalSize::Auto,
            axes: Vec::new(),
            features: Vec::new(),
        }
    }

    /// Livspeil's profile of `family`, for the families it ships: the
    /// defaults (Plex, Geist Mono), the serif and handwriting faces, the
    /// other monos and the fallbacks. Each is set at its own spacing and
    /// weights (D127: Plex takes no tracking at any size), the optical size
    /// following the text size where the face has the axis (Fraunces,
    /// Inter).
    #[must_use]
    pub fn shipped(family: &str) -> Option<FaceProfile> {
        let shipped = SHIPPED_FAMILIES
            .iter()
            .find(|f| f.eq_ignore_ascii_case(family))?;
        let name = SHIPPED_NAMES
            .iter()
            .find(|(f, _)| f == shipped)
            .map_or(family, |(_, name)| name);
        Some(FaceProfile {
            name: name.to_owned(),
            ..FaceProfile::new(family)
        })
    }

    /// Livspeil's profile of `family` if it ships one, else
    /// [`FaceProfile::new`]'s.
    #[must_use]
    pub fn of(family: &str) -> FaceProfile {
        FaceProfile::shipped(family).unwrap_or_else(|| FaceProfile::new(family))
    }

    /// The letter spacing in pixels of text at `size` with `extra` em of its
    /// own.
    #[must_use]
    pub fn letter_spacing(&self, size: f32, extra: f32) -> f32 {
        (self.tracking + extra) * size
    }

    fn key(&self) -> impl PartialEq + Hash + '_ {
        (
            &self.family,
            self.tracking.to_bits(),
            self.weights.bits(),
            self.optical_size,
            self.axes
                .iter()
                .map(|a| (a.tag, a.value.to_bits()))
                .collect::<Vec<_>>(),
            &self.features,
        )
    }
}

impl PartialEq for FaceProfile {
    fn eq(&self, other: &Self) -> bool {
        self.key() == other.key()
    }
}

impl Eq for FaceProfile {}

impl Hash for FaceProfile {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.key().hash(state);
    }
}

/// What people call the shipped families whose files name them otherwise.
const SHIPPED_NAMES: &[(&str, &str)] = &[(PLEX, "IBM Plex Sans"), ("Inter Variable", "Inter")];

/// The families Livspeil ships (D99, D127), each set by the profile of
/// [`FaceProfile::shipped`].
pub const SHIPPED_FAMILIES: &[&str] = &[
    PLEX,
    GEIST_MONO,
    "SUSE Mono",
    "Space Mono",
    "PT Mono",
    "Fraunces",
    "Caveat",
    "Inter Variable",
    "Noto Sans Georgian",
    "Noto Sans Arabic",
];

/// The families behind every role: what draws the symbols and scripts a
/// role's family lacks, and the serif and handwriting generics.
#[derive(Clone, Copy, Debug)]
pub struct Fallbacks {
    /// Named after every role's family: the key symbols and the mono's
    /// Greek. Its name table says "Inter Variable", which keeps it apart
    /// from an installed static "Inter".
    pub symbols: &'static str,
    /// Tried before any system fallback: (ISO 15924 script, family).
    pub scripts: &'static [([u8; 4], &'static str)],
    /// The serif generic's first family, where it is installed.
    pub serif: &'static str,
    /// The cursive generic's first family, where it is installed.
    pub handwriting: &'static str,
}

/// Livspeil's fallbacks (D99, D127).
pub const FALLBACKS: Fallbacks = Fallbacks {
    symbols: "Inter Variable",
    scripts: &[
        (*b"Cyrl", "Inter Variable"),
        (*b"Grek", "Inter Variable"),
        (*b"Geor", "Noto Sans Georgian"),
        (*b"Arab", "Noto Sans Arabic"),
    ],
    serif: "Fraunces",
    handwriting: "Caveat",
};

/// The family of each role, with its profile.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Typography {
    /// Interface and body text.
    pub sans: Arc<FaceProfile>,
    /// Headings and display.
    pub display: Arc<FaceProfile>,
    /// Monospaced text.
    pub mono: Arc<FaceProfile>,
}

static LIVSPEIL: LazyLock<Typography> = LazyLock::new(|| {
    let plex = Arc::new(FaceProfile::of(PLEX));
    Typography {
        sans: Arc::clone(&plex),
        display: plex,
        mono: Arc::new(FaceProfile::of(GEIST_MONO)),
    }
});

impl Typography {
    /// Livspeil's type, compiled in: IBM Plex Sans for the interface and
    /// headings (D127), Geist Mono for mono (D99).
    #[must_use]
    pub fn livspeil() -> &'static Typography {
        &LIVSPEIL
    }

    /// The profile of `role`.
    #[must_use]
    pub fn get(&self, role: FontRole) -> &Arc<FaceProfile> {
        match role {
            FontRole::Sans => &self.sans,
            FontRole::Display => &self.display,
            FontRole::Mono => &self.mono,
        }
    }

    /// The profile of `role`, to change.
    pub fn get_mut(&mut self, role: FontRole) -> &mut Arc<FaceProfile> {
        match role {
            FontRole::Sans => &mut self.sans,
            FontRole::Display => &mut self.display,
            FontRole::Mono => &mut self.mono,
        }
    }
}

impl Default for Typography {
    fn default() -> Self {
        Typography::livspeil().clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_default_is_plex_and_geist_mono() {
        let t = Typography::livspeil();
        assert_eq!(t.sans.family, "IBM Plex Sans Var");
        assert_eq!(t.sans.name, "IBM Plex Sans", "its name, not its file's");
        assert_eq!(FaceProfile::of("Some Family").name, "Some Family");
        assert_eq!(t.display, t.sans, "headings draw in the same face (D127)");
        assert_eq!(t.mono.family, "Geist Mono");
        assert_eq!(t.sans.tracking, 0.0, "no tracking at any size (D127)");
    }

    #[test]
    fn named_weights_map_and_others_pass() {
        let w = Weights {
            semibold: 700.0,
            ..Weights::CSS
        };
        assert_eq!(w.resolve(600.0), 700.0);
        assert_eq!(w.resolve(400.0), 400.0);
        assert_eq!(w.resolve(450.0), 450.0);
    }

    #[test]
    fn a_text_feature_replaces_the_family_one() {
        let merged = FontFeature::merged(
            &[FontFeature::off(*b"tnum"), FontFeature::SS01],
            &[FontFeature::TNUM],
        );
        assert_eq!(merged, [FontFeature::SS01, FontFeature::TNUM]);
    }

    #[test]
    fn profiles_compare_by_value() {
        let mut a = FaceProfile::of("Fraunces");
        assert_eq!(a, FaceProfile::new("Fraunces"));
        a.tracking = 0.01;
        assert_ne!(a, FaceProfile::new("Fraunces"));
    }
}
