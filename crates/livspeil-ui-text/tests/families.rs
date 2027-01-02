// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: MPL-2.0

//! The type families of D99, through shaping: which face draws what, with
//! the bundled fonts only.

use std::path::Path;

use livspeil_ui_text::{
    FamilySpec, FontSystem, GlyphRun, LayoutOptions, StyleSpan, TextLayout, TextStyle,
};
use livspeil_ui_theme::{FALLBACKS, FontRole, SHIPPED_FAMILIES, Typography};

const FALLBACK: &str = FALLBACKS.symbols;
const UI_FAMILY: &str = "Inter Variable";
const MONO_FAMILY: &str = "Geist Mono";
const SERIF_FAMILY: &str = FALLBACKS.serif;
const HANDWRITING_FAMILY: &str = FALLBACKS.handwriting;

fn role(role: FontRole) -> FamilySpec {
    FamilySpec::role(Typography::livspeil(), role)
}

fn style(family: FamilySpec, size: f32) -> TextStyle {
    TextStyle {
        family,
        ..TextStyle::sized(size)
    }
}

fn runs(fs: &mut FontSystem, text: &str, style: &TextStyle) -> Vec<GlyphRun> {
    let layout = TextLayout::new(fs, text, style, LayoutOptions::default());
    let runs = layout.glyph_runs().to_vec();
    assert!(
        runs.iter().all(|r| r.glyphs.iter().all(|g| g.id != 0)),
        "{text:?} has missing glyphs"
    );
    runs
}

/// The families that drew `text`, in order, without repeats.
fn faces(text: &str, family: FamilySpec) -> Vec<String> {
    let mut names: Vec<String> = runs(&mut FontSystem::test(), text, &style(family, 13.0))
        .iter()
        .map(GlyphRun::font_family)
        .collect();
    names.dedup();
    names
}

#[test]
fn ui_text_is_inter() {
    assert_eq!(Typography::livspeil().sans.family, UI_FAMILY);
    assert_eq!(
        faces("Livspeil 0123 éàœ", role(FontRole::Sans)),
        [UI_FAMILY]
    );
    assert_eq!(faces("Settings", FamilySpec::SansSerif), [UI_FAMILY]);
}

/// Inter covers Latin, Cyrillic, Greek and the key symbols; the other
/// scripts come from the bundled faces that have them.
#[test]
fn what_inter_lacks_falls_back() {
    for family in [role(FontRole::Sans), role(FontRole::Display)] {
        for word in ["Привет", "λόγος", "ξένη", "πόλη", "α\u{301}"] {
            assert_eq!(faces(word, family.clone()), [UI_FAMILY], "{word}");
        }
        assert_eq!(faces("თბილისი", family.clone()), ["Noto Sans Georgian"]);
        assert_eq!(faces("مرحبا", family.clone()), ["Noto Sans Arabic"]);
        for symbol in ["⌘", "⇧", "⌥", "⌃", "⏎", "⌫"] {
            assert_eq!(
                faces(&format!("a {symbol}"), family.clone())
                    .last()
                    .unwrap(),
                FALLBACK,
                "{symbol}"
            );
        }
    }
}

/// A family without a script still falls back for it.
#[test]
fn other_families_fall_back_too() {
    let mono = faces("a ⌘ თ", FamilySpec::Monospace);
    assert_eq!(mono.first().unwrap(), MONO_FAMILY);
    assert!(mono.iter().any(|f| f == FALLBACK), "{mono:?}");
    assert_eq!(mono.last().unwrap(), "Noto Sans Georgian");
}

/// Headings keep their role and are drawn in the UI face (D127).
#[test]
fn headings_are_the_ui_face() {
    assert_eq!(Typography::livspeil().display.family, UI_FAMILY);
    assert_eq!(faces("Settings", role(FontRole::Display)), [UI_FAMILY]);
}

fn fraunces() -> FontSystem {
    let fonts = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/fonts");
    let mut fs = FontSystem::test();
    fs.load_font_file(&fonts.join("fraunces/Fraunces[SOFT,WONK,opsz,wght].ttf"))
        .unwrap();
    fs
}

/// A face with an optical size axis takes the cut of the text size (Inter,
/// Fraunces); Geist Mono, without one, draws every size from the same
/// outlines.
#[test]
fn the_optical_size_follows_the_text_size() {
    let mut fs = fraunces();
    let coords = |fs: &mut FontSystem, family: FamilySpec, size| {
        runs(fs, "Settings", &style(family, size))[0].coords.clone()
    };
    assert_ne!(
        coords(&mut fs, FamilySpec::Serif, 15.0),
        coords(&mut fs, FamilySpec::Serif, 28.0)
    );
    assert_ne!(
        coords(&mut fs, role(FontRole::Display), 15.0),
        coords(&mut fs, role(FontRole::Display), 28.0)
    );
    assert_eq!(
        coords(&mut fs, role(FontRole::Mono), 15.0),
        coords(&mut fs, role(FontRole::Mono), 28.0)
    );
}

/// A span with its own size takes that size's optical cut.
#[test]
fn a_span_size_sets_its_optical_size() {
    let mut fs = fraunces();
    let base = style(FamilySpec::Serif, 13.0);
    let layout = TextLayout::rich(
        &mut fs,
        "ab",
        &base,
        &[StyleSpan::new(1..2).size(28.0)],
        LayoutOptions::default(),
    )
    .unwrap();
    let alone = runs(&mut fs, "b", &style(FamilySpec::Serif, 28.0));
    assert_eq!(layout.glyph_runs()[1].coords, alone[0].coords);
}

#[test]
fn italic_ui_text_uses_the_drawn_italic() {
    let mut fs = FontSystem::test();
    let upright = style(role(FontRole::Sans), 13.0);
    let italic = TextStyle {
        italic: true,
        ..upright.clone()
    };
    let a = runs(&mut fs, "a", &upright);
    let b = runs(&mut fs, "a", &italic);
    assert_eq!(b[0].font_family(), UI_FAMILY);
    assert!(!a[0].italic && b[0].italic);
    assert_ne!(a[0].font_data().0, b[0].font_data().0, "the italic file");
}

/// The serif and the handwriting face are files, not compiled in: they are
/// the generic defaults once installed.
#[test]
fn installed_families_become_the_generic_defaults() {
    let fonts = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/fonts");
    let mut fs = FontSystem::test();
    assert!(!fs.family_names().iter().any(|f| f == SERIF_FAMILY));
    assert!(!fs.family_names().iter().any(|f| f == HANDWRITING_FAMILY));
    fs.load_font_file(&fonts.join("fraunces/Fraunces[SOFT,WONK,opsz,wght].ttf"))
        .unwrap();
    let serif = runs(&mut fs, "Room", &style(FamilySpec::Serif, 13.0));
    assert_eq!(serif[0].font_family(), SERIF_FAMILY);
    fs.load_font_file(&fonts.join("caveat/Caveat[wght].ttf"))
        .unwrap();
    let named = style(FamilySpec::Named(HANDWRITING_FAMILY.into()), 13.0);
    assert_eq!(
        runs(&mut fs, "Room", &named)[0].font_family(),
        HANDWRITING_FAMILY
    );
}

/// Every vendored family answers to the name people choose it by.
#[test]
fn every_vendored_family_loads_under_its_name() {
    let fonts = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/fonts");
    let mut fs = FontSystem::empty(false);
    for dir in std::fs::read_dir(&fonts).unwrap().map(Result::unwrap) {
        let Ok(files) = std::fs::read_dir(dir.path()) else {
            continue;
        };
        for file in files.map(Result::unwrap) {
            if file.path().extension().is_some_and(|e| e == "ttf") {
                fs.load_font_file(&file.path()).unwrap();
            }
        }
    }
    let names = fs.family_names();
    let type_ = Typography::livspeil();
    let roles = [
        &type_.sans.family,
        &type_.display.family,
        &type_.mono.family,
    ];
    for family in roles
        .into_iter()
        .map(String::as_str)
        .chain(SHIPPED_FAMILIES.iter().copied())
    {
        assert!(names.iter().any(|n| n == family), "{family} in {names:?}");
    }
}

/// A collection with a bundled mono standing in for a family a person
/// installed, under a name no machine has.
fn with_chosen() -> FontSystem {
    let fonts = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/fonts");
    let mut fs = FontSystem::test();
    let data = std::fs::read(fonts.join("geist-mono/GeistMono[wght].ttf")).unwrap();
    fs.register_font_data_as(data, "Test Chosen").unwrap();
    fs
}

fn width(fs: &mut FontSystem, family: FamilySpec) -> f32 {
    TextLayout::new(
        fs,
        "Illuminate",
        &style(family, 13.0),
        LayoutOptions::default(),
    )
    .width()
}

/// A role set to a family draws in it; a family that is not there draws
/// in Livspeil's default for the role, set by that one's profile.
#[test]
fn a_chosen_family_draws_and_a_missing_one_falls_back() {
    let mut fs = with_chosen();
    let default = width(&mut fs, role(FontRole::Sans));
    let chosen = std::sync::Arc::new(livspeil_ui_theme::FaceProfile::of("Test Chosen"));
    let drawn = width(&mut fs, FamilySpec::Face(FontRole::Sans, chosen));
    assert!(
        drawn > default + 10.0,
        "mono is wider: {drawn} vs {default}"
    );

    let missing = std::sync::Arc::new(livspeil_ui_theme::FaceProfile {
        tracking: livspeil_ui_theme::Tracking::constant(0.2),
        ..livspeil_ui_theme::FaceProfile::of("No Such Family")
    });
    assert_eq!(
        fs.family_problem("No Such Family"),
        Some(livspeil_ui_text::FamilyProblem::NotInstalled)
    );
    assert_eq!(fs.family_problem("Test Chosen"), None);
    let fell_back = width(&mut fs, FamilySpec::Face(FontRole::Sans, missing));
    assert_eq!(
        fell_back, default,
        "the default, without the missing one's tracking"
    );
}

/// A profile's tracking and weights change what is drawn.
#[test]
fn a_profile_sets_tracking_and_weights() {
    let mut fs = FontSystem::test();
    let plain = width(&mut fs, role(FontRole::Sans));
    let tracked = std::sync::Arc::new(livspeil_ui_theme::FaceProfile {
        tracking: livspeil_ui_theme::Tracking::constant(0.1),
        ..(*Typography::livspeil().sans).clone()
    });
    let wide = width(&mut fs, FamilySpec::Face(FontRole::Sans, tracked));
    assert!((wide - plain - 10.0 * 1.3).abs() < 0.5, "{wide} vs {plain}");

    let heavy = std::sync::Arc::new(livspeil_ui_theme::FaceProfile {
        weights: livspeil_ui_theme::Weights {
            regular: 700.0,
            ..livspeil_ui_theme::Weights::CSS
        },
        ..(*Typography::livspeil().sans).clone()
    });
    let bold = width(&mut fs, FamilySpec::Face(FontRole::Sans, heavy));
    assert!(bold > plain, "regular draws at 700: {bold} vs {plain}");
}

/// The list to choose from is found on the first ask, not before, and
/// says which families are monospaced.
#[test]
fn installed_families_are_found_on_the_first_ask() {
    let mut fs = with_chosen();
    let _ = width(&mut fs, role(FontRole::Sans));
    assert!(!fs.has_discovered(), "drawing text does not list families");
    let found = fs.installed_families().to_vec();
    assert!(fs.has_discovered());
    let mono = |name: &str| found.iter().find(|f| f.name == name).map(|f| f.monospaced);
    assert_eq!(mono(UI_FAMILY), Some(false));
    assert_eq!(mono(MONO_FAMILY), Some(true));
    assert_eq!(mono("Test Chosen"), Some(true));
    let names: Vec<_> = found.iter().map(|f| f.name.to_lowercase()).collect();
    assert!(names.windows(2).all(|w| w[0] <= w[1]), "{names:?}");
}
