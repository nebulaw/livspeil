// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: MPL-2.0

//! Text styles and their translation to Parley style properties.

use std::borrow::Cow;
use std::ops::Range;
use std::sync::{Arc, LazyLock};

pub use livspeil_ui_theme::FontFeature;
use livspeil_ui_theme::{FALLBACKS, FaceProfile, FontRole, OpticalSize, Typography};
use parley::{
    FontFamily, FontFamilyName, FontFeatures, FontStyle, FontVariation, FontVariations, FontWeight,
    GenericFamily, RangedBuilder, StyleProperty,
};

/// Which font family to use. Fallback for scripts the family does not
/// cover (Georgian, Arabic, CJK, ...) is automatic.
#[derive(Clone, Debug, PartialEq)]
pub enum FamilySpec {
    /// A role's family, set by its profile (D128); where the family is not
    /// installed or cannot be read, the role's default draws with its own
    /// profile.
    Face(FontRole, Arc<FaceProfile>),
    /// A family by name (e.g. "Noto Sans Georgian"), then Livspeil's sans.
    Named(String),
    SansSerif,
    Serif,
    Monospace,
}

impl Default for FamilySpec {
    /// Livspeil's sans.
    fn default() -> Self {
        FamilySpec::role(Typography::livspeil(), FontRole::Sans)
    }
}

/// How a family without a profile is set: as a family Livspeil does not
/// describe.
static PLAIN: LazyLock<Arc<FaceProfile>> = LazyLock::new(|| Arc::new(FaceProfile::new("")));

impl FamilySpec {
    /// The family `typography` gives `role`.
    #[must_use]
    pub fn role(typography: &Typography, role: FontRole) -> Self {
        FamilySpec::Face(role, Arc::clone(typography.get(role)))
    }

    /// The profile text in this family is set by, before the collection is
    /// asked whether the family is there.
    pub(crate) fn profile(&self) -> &Arc<FaceProfile> {
        match self {
            FamilySpec::Face(_, profile) => profile,
            _ => &PLAIN,
        }
    }

    /// The family list Parley is given, once `profile` is the face that
    /// draws (the role's default where its family is missing).
    fn to_parley(&self, profile: &FaceProfile) -> FontFamily<'static> {
        // No generic sans-serif at the end of a stack: a system sans that
        // covers more scripts (e.g. DejaVu Sans) would then win over the
        // bundled script fallbacks. The fallback face is named for the
        // symbols no script fallback reaches.
        let named = |name: &str| FontFamilyName::Named(Cow::Owned(name.to_owned()));
        let names = match self {
            FamilySpec::Face(..) => vec![named(&profile.family), named(FALLBACKS.symbols)],
            FamilySpec::Named(name) => vec![
                named(name),
                named(&Typography::livspeil().sans.family),
                named(FALLBACKS.symbols),
            ],
            FamilySpec::SansSerif => vec![FontFamilyName::Generic(GenericFamily::SansSerif)],
            FamilySpec::Serif => vec![FontFamilyName::Generic(GenericFamily::Serif)],
            FamilySpec::Monospace => vec![FontFamilyName::Generic(GenericFamily::Monospace)],
        };
        FontFamily::List(Cow::Owned(names))
    }
}

/// The axes `profile` sets at `size`: the optical size following the size
/// where it says so (CSS `font-optical-sizing: auto`; a face without the
/// axis ignores it), then the axes it holds.
fn variations(profile: &FaceProfile, size: f32) -> StyleProperty<'static, ColorRole> {
    let opsz = (profile.optical_size == OpticalSize::Auto)
        .then(|| FontVariation::new(parley::setting::Tag::new(b"opsz"), size));
    let held = profile
        .axes
        .iter()
        .map(|a| FontVariation::new(parley::setting::Tag::new(&a.tag), a.value));
    StyleProperty::FontVariations(FontVariations::List(Cow::Owned(
        opsz.into_iter().chain(held).collect(),
    )))
}

fn feature_to_parley(f: FontFeature) -> parley::FontFeature {
    parley::FontFeature::new(parley::setting::Tag::new(&f.tag), f.value)
}

/// `profile`'s features, then `features`.
fn features_to_parley(profile: &FaceProfile, features: &[FontFeature]) -> FontFeatures<'static> {
    let all = FontFeature::merged(&profile.features, features);
    FontFeatures::List(Cow::Owned(all.into_iter().map(feature_to_parley).collect()))
}

/// Line height.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum LineHeight {
    /// Use the font's ascent + descent + line gap, times this factor.
    Metrics(f32),
    /// A multiple of the font size (CSS unitless `line-height`).
    FontSize(f32),
    /// Absolute height in logical pixels.
    Absolute(f32),
}

impl Default for LineHeight {
    fn default() -> Self {
        LineHeight::Metrics(1.0)
    }
}

impl LineHeight {
    fn to_parley(self) -> parley::LineHeight {
        match self {
            LineHeight::Metrics(f) => parley::LineHeight::MetricsRelative(f),
            LineHeight::FontSize(f) => parley::LineHeight::FontSizeRelative(f),
            LineHeight::Absolute(px) => parley::LineHeight::Absolute(px),
        }
    }
}

/// Semantic color of a span. Placeholder for the theme's color roles
/// (UI spec §7); resolved to actual colors by the renderer/theme. It is the
/// Parley "brush", so it is carried through layout per glyph run.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ColorRole {
    #[default]
    TextPrimary,
    TextSecondary,
    TextTertiary,
    Accent,
    Danger,
    Warning,
    Success,
    /// Not themed: straight sRGB `0xRRGGBBAA`.
    Srgba(u32),
}

/// The base style of a text.
#[derive(Clone, Debug, PartialEq)]
pub struct TextStyle {
    pub family: FamilySpec,
    /// Font size in logical pixels.
    pub size: f32,
    /// CSS weight, 1..=1000. The family's profile says what a named weight
    /// draws at; a variable face clamps it to its axis (IBM Plex Sans spans
    /// 100..=700), a family of static faces draws its nearest.
    pub weight: f32,
    pub italic: bool,
    pub features: Vec<FontFeature>,
    pub line_height: LineHeight,
    /// Extra advance after each character, in logical pixels, added to
    /// the family profile's tracking.
    pub letter_spacing: f32,
    pub color: ColorRole,
    pub underline: bool,
}

impl Default for TextStyle {
    fn default() -> Self {
        Self {
            family: FamilySpec::default(),
            size: 13.0,
            weight: 400.0,
            italic: false,
            features: Vec::new(),
            line_height: LineHeight::default(),
            letter_spacing: 0.0,
            color: ColorRole::TextPrimary,
            underline: false,
        }
    }
}

impl TextStyle {
    #[must_use]
    pub fn sized(size: f32) -> Self {
        Self {
            size,
            ..Self::default()
        }
    }

    #[must_use]
    pub fn with_weight(mut self, weight: f32) -> Self {
        self.weight = weight;
        self
    }

    #[must_use]
    pub fn with_feature(mut self, feature: FontFeature) -> Self {
        self.features.push(feature);
        self
    }

    /// Letter spacing in em (a fraction of the size): `-0.02` tightens
    /// by 2% of the size after each character.
    #[must_use]
    pub fn with_tracking(mut self, em: f32) -> Self {
        self.letter_spacing = em * self.size;
        self
    }

    #[must_use]
    pub fn with_color(mut self, color: ColorRole) -> Self {
        self.color = color;
        self
    }

    /// Push the base style, set by `face`, the profile of the face that
    /// draws (see [`FontSystem::face`](crate::FontSystem::face)).
    pub(crate) fn push_defaults(&self, face: &FaceProfile, b: &mut RangedBuilder<'_, ColorRole>) {
        b.push_default(StyleProperty::FontFamily(self.family.to_parley(face)));
        b.push_default(StyleProperty::FontSize(self.size));
        b.push_default(variations(face, self.size));
        b.push_default(StyleProperty::FontWeight(FontWeight::new(
            face.weights.resolve(self.weight),
        )));
        b.push_default(StyleProperty::FontStyle(if self.italic {
            FontStyle::Italic
        } else {
            FontStyle::Normal
        }));
        b.push_default(StyleProperty::FontFeatures(features_to_parley(
            face,
            &self.features,
        )));
        b.push_default(StyleProperty::LineHeight(self.line_height.to_parley()));
        b.push_default(StyleProperty::LetterSpacing(
            self.letter_spacing + face.letter_spacing(self.size, 0.0),
        ));
        b.push_default(StyleProperty::Brush(self.color));
        b.push_default(StyleProperty::Underline(self.underline));
    }
}

/// A rich-text override applied to a byte range of the text. Unset fields
/// inherit from the base [`TextStyle`].
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StyleSpan {
    pub range: Range<usize>,
    pub family: Option<FamilySpec>,
    pub size: Option<f32>,
    pub weight: Option<f32>,
    pub italic: Option<bool>,
    /// Replaces (does not merge with) the base features.
    pub features: Option<Vec<FontFeature>>,
    pub letter_spacing: Option<f32>,
    pub color: Option<ColorRole>,
    pub underline: Option<bool>,
}

impl StyleSpan {
    #[must_use]
    pub fn new(range: Range<usize>) -> Self {
        Self {
            range,
            ..Self::default()
        }
    }

    #[must_use]
    pub fn weight(mut self, weight: f32) -> Self {
        self.weight = Some(weight);
        self
    }

    #[must_use]
    pub fn italic(mut self, italic: bool) -> Self {
        self.italic = Some(italic);
        self
    }

    #[must_use]
    pub fn size(mut self, size: f32) -> Self {
        self.size = Some(size);
        self
    }

    #[must_use]
    pub fn color(mut self, color: ColorRole) -> Self {
        self.color = Some(color);
        self
    }

    #[must_use]
    pub fn underline(mut self, underline: bool) -> Self {
        self.underline = Some(underline);
        self
    }

    #[must_use]
    pub fn features(mut self, features: Vec<FontFeature>) -> Self {
        self.features = Some(features);
        self
    }

    #[must_use]
    pub fn family(mut self, family: FamilySpec) -> Self {
        self.family = Some(family);
        self
    }

    /// Push the span over `range` of text in `base`. `face` is the profile
    /// of the face that draws the span, `base_face` the base's: what the
    /// span does not set follows the span's face where it changes it.
    pub(crate) fn push(
        &self,
        b: &mut RangedBuilder<'_, ColorRole>,
        range: Range<usize>,
        base: &TextStyle,
        faces: (&FaceProfile, &FaceProfile),
    ) {
        let (face, base_face) = faces;
        let other_face = face != base_face;
        let size = self.size.unwrap_or(base.size);
        if let Some(family) = &self.family {
            b.push(
                StyleProperty::FontFamily(family.to_parley(face)),
                range.clone(),
            );
        }
        if self.size.is_some() || other_face {
            b.push(variations(face, size), range.clone());
        }
        if let Some(size) = self.size {
            b.push(StyleProperty::FontSize(size), range.clone());
        }
        if self.weight.is_some() || other_face {
            let weight = face.weights.resolve(self.weight.unwrap_or(base.weight));
            b.push(
                StyleProperty::FontWeight(FontWeight::new(weight)),
                range.clone(),
            );
        }
        if let Some(italic) = self.italic {
            let style = if italic {
                FontStyle::Italic
            } else {
                FontStyle::Normal
            };
            b.push(StyleProperty::FontStyle(style), range.clone());
        }
        if self.features.is_some() || other_face {
            let features = self.features.as_deref().unwrap_or(&base.features);
            b.push(
                StyleProperty::FontFeatures(features_to_parley(face, features)),
                range.clone(),
            );
        }
        if self.letter_spacing.is_some() || other_face {
            let own = self.letter_spacing.unwrap_or(base.letter_spacing);
            b.push(
                StyleProperty::LetterSpacing(own + face.letter_spacing(size, 0.0)),
                range.clone(),
            );
        }
        if let Some(color) = self.color {
            b.push(StyleProperty::Brush(color), range.clone());
        }
        if let Some(underline) = self.underline {
            b.push(StyleProperty::Underline(underline), range);
        }
    }
}
