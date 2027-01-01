// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: MPL-2.0

//! The type families of D99, through shaping: which face draws what, with
//! the bundled fonts only.

use std::path::Path;

use livspeil_ui_text::{
    FamilySpec, FontSystem, GlyphRun, HANDWRITING_FAMILY, HEADING_FAMILY, LayoutOptions,
    MONO_FAMILY, SERIF_FAMILY, StyleSpan, TextLayout, TextStyle, UI_FAMILY,
};

const FALLBACK: &str = "Inter Variable";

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
fn ui_text_is_ibm_plex_sans() {
    assert_eq!(UI_FAMILY, "IBM Plex Sans Var");
    assert_eq!(faces("Livspeil 0123 éàœ", FamilySpec::Ui), [UI_FAMILY]);
    assert_eq!(faces("Settings", FamilySpec::SansSerif), [UI_FAMILY]);
}

/// Plex covers Latin, Cyrillic and Greek; the other scripts and the key
/// symbols it lacks come from the bundled faces that have them.
#[test]
fn what_plex_lacks_falls_back() {
    for family in [FamilySpec::Ui, FamilySpec::Heading] {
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
    assert_eq!(HEADING_FAMILY, UI_FAMILY);
    assert_eq!(faces("Settings", FamilySpec::Heading), [UI_FAMILY]);
}

fn fraunces() -> FontSystem {
    let fonts = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/fonts");
    let mut fs = FontSystem::test();
    fs.load_font_file(&fonts.join("fraunces/Fraunces[SOFT,WONK,opsz,wght].ttf"))
        .unwrap();
    fs
}

/// A face with an optical size axis takes the cut of the text size; Plex,
/// without one, draws every size from the same outlines.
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
    assert_eq!(
        coords(&mut fs, FamilySpec::Heading, 15.0),
        coords(&mut fs, FamilySpec::Heading, 28.0)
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
    let upright = style(FamilySpec::Ui, 13.0);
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
    for family in [
        UI_FAMILY,
        HEADING_FAMILY,
        MONO_FAMILY,
        "SUSE Mono",
        "Space Mono",
        "PT Mono",
        SERIF_FAMILY,
        HANDWRITING_FAMILY,
    ] {
        assert!(names.iter().any(|n| n == family), "{family} in {names:?}");
    }
}
