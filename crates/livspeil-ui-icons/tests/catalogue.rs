// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: MPL-2.0

//! Livspeil's own icons are what `assets/icons/catalogue.toml` says (D124):
//! every file under `brand/` and `apps/` is listed and every listed file is
//! there, each drawing reads on its own and draws something, and each app's
//! picture is the size its name says and lies on the theme's tile, which
//! the shell draws.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use livspeil_ui_icons::{Appearance, PictureStyle, PicturedApp};
use livspeil_ui_theme::TileStyle;
use resvg::tiny_skia::{Pixmap, Transform};
use resvg::usvg;
use serde::Deserialize;

/// The side of a mark's drawing, in units.
const MARK_UNITS: f32 = 128.0;
const APPEARANCES: [&str; 2] = ["light", "dark"];

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Catalogue {
    source: String,
    revision: String,
    marks: BTreeMap<String, Mark>,
    apps: BTreeMap<String, App>,
    styles: BTreeMap<String, Style>,
}

/// Whether the centre of pixel (`x`, `y`) of a `side` px icon lies outside
/// the theme's tile (D124) grown by `grow` px: `|u|^n + |v|^n <= 1` in each
/// corner's square, with `n = 2^squareness`.
fn outside_the_tile(side: u32, x: u32, y: u32, grow: f32) -> bool {
    let tile = TileStyle::default();
    let side = side as f32;
    let (lo, hi) = (side * tile.inset - grow, side * (1.0 - tile.inset) + grow);
    let r = tile.radius * side * (1.0 - 2.0 * tile.inset) + grow;
    let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
    if px < lo || px > hi || py < lo || py > hi {
        return true;
    }
    let n = 2f32.powf(tile.squareness);
    let corner = |c: f32| ((lo + r - c).max(c - (hi - r)).max(0.0)) / r;
    corner(px).powf(n) + corner(py).powf(n) > 1.0
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Mark {
    from: String,
    #[serde(default)]
    variants: Vec<String>,
    files: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct App {
    label: String,
    names: Vec<String>,
    categories: Vec<Vec<String>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Style {
    label: String,
    from: String,
    sizes: Vec<u32>,
    apps: Vec<String>,
}

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets/icons")
}

fn catalogue() -> Catalogue {
    let text = fs::read_to_string(root().join("catalogue.toml")).unwrap();
    toml::from_str(&text).unwrap_or_else(|e| panic!("catalogue.toml: {e}"))
}

/// Every mark's drawing, as a path under `assets/icons`.
fn mark_files(c: &Catalogue) -> Vec<String> {
    let mut out = Vec::new();
    for (mark, m) in &c.marks {
        let folders: Vec<String> = if m.variants.is_empty() {
            vec![format!("brand/{mark}")]
        } else {
            m.variants
                .iter()
                .map(|v| format!("brand/{mark}/{v}"))
                .collect()
        };
        for folder in folders {
            out.extend(m.files.iter().map(|f| format!("{folder}/{f}.svg")));
        }
    }
    out
}

/// Every app icon with the size it must be, as a path under `assets/icons`.
fn app_files(c: &Catalogue) -> Vec<(String, u32)> {
    let mut out = Vec::new();
    for (style, s) in &c.styles {
        for look in APPEARANCES {
            for app in &s.apps {
                for (i, &size) in s.sizes.iter().enumerate() {
                    let name = if i == 0 {
                        app.clone()
                    } else {
                        format!("{app}-{size}")
                    };
                    out.push((format!("apps/{style}/{look}/{name}.png"), size));
                }
            }
        }
    }
    out
}

fn files_under(dir: &Path, base: &Path, out: &mut BTreeSet<String>) {
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            files_under(&path, base, out);
        } else {
            let rel = path.strip_prefix(base).unwrap().to_str().unwrap();
            out.insert(rel.replace('\\', "/"));
        }
    }
}

#[test]
fn every_file_is_listed_and_every_listed_file_is_there() {
    let c = catalogue();
    let mut listed: BTreeSet<String> = mark_files(&c).into_iter().collect();
    listed.extend(app_files(&c).into_iter().map(|(path, _)| path));
    let mut found = BTreeSet::new();
    for dir in ["brand", "apps"] {
        files_under(&root().join(dir), &root(), &mut found);
    }
    let missing: Vec<_> = listed.difference(&found).collect();
    let unlisted: Vec<_> = found.difference(&listed).collect();
    assert!(missing.is_empty(), "listed but not there: {missing:?}");
    assert!(unlisted.is_empty(), "there but not listed: {unlisted:?}");
}

#[test]
fn the_catalogue_says_where_each_icon_comes_from_and_what_it_answers_to() {
    let c = catalogue();
    assert!(c.source.starts_with("https://"), "source: {}", c.source);
    assert!(
        c.revision.len() == 40 && c.revision.bytes().all(|b| b.is_ascii_hexdigit()),
        "revision is a full commit: {}",
        c.revision
    );
    let id = |s: &str| {
        !s.is_empty()
            && s.bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
    };
    let mut names = BTreeSet::new();
    for (app, a) in &c.apps {
        assert!(id(app), "app id {app}");
        assert!(!a.label.is_empty(), "{app} has a label");
        for name in &a.names {
            assert!(id(name), "{app}: freedesktop name {name}");
            assert!(names.insert(name.clone()), "{name} answers for two apps");
        }
        let category = |c: &String| !c.is_empty() && c.bytes().all(|b| b.is_ascii_alphanumeric());
        assert!(
            a.categories
                .iter()
                .all(|set| !set.is_empty() && set.iter().all(category)),
            "{app}: categories"
        );
    }
    for (style, s) in &c.styles {
        assert!(
            id(style) && !s.label.is_empty() && !s.from.is_empty(),
            "style {style}"
        );
        assert_eq!(s.sizes.first(), Some(&512), "{style}: the master is 512 px");
        assert!(
            s.sizes.windows(2).all(|w| w[0] > w[1]),
            "{style}: sizes go down"
        );
        for app in &s.apps {
            assert!(c.apps.contains_key(app), "{style}: {app} is not in [apps]");
        }
    }
    for (mark, m) in &c.marks {
        assert!(
            id(mark) && !m.from.is_empty() && !m.files.is_empty(),
            "mark {mark}"
        );
        assert!(m.variants.iter().all(|v| id(v)), "{mark}: variants");
    }
}

/// The pictures `livspeil-ui-icons` embeds are the catalogue's: its apps,
/// what each answers to, and its sizes, byte for byte.
#[test]
fn the_embedded_pictures_are_the_catalogue_s() {
    let c = catalogue();
    let style = &c.styles["smoked-glass"];
    let embedded: Vec<&str> = PicturedApp::all().map(PicturedApp::name).collect();
    assert_eq!(embedded, style.apps, "the apps, in the catalogue's order");
    for app in PicturedApp::all() {
        let listed = &c.apps[app.name()];
        assert_eq!(app.icon_names(), listed.names, "{}: names", app.name());
        let categories: Vec<Vec<&str>> = app.categories().iter().map(|s| s.to_vec()).collect();
        assert_eq!(categories, listed.categories, "{}: categories", app.name());
        for (look, appearance) in APPEARANCES
            .into_iter()
            .zip([Appearance::Light, Appearance::Dark])
        {
            let sizes = app.sizes(PictureStyle::SmokedGlass, appearance);
            let sides: Vec<u32> = sizes.iter().map(|(side, _)| *side).collect();
            assert_eq!(sides, style.sizes, "{}: sizes", app.name());
            for (i, (side, png)) in sizes.iter().enumerate() {
                let name = if i == 0 {
                    app.name().to_owned()
                } else {
                    format!("{}-{side}", app.name())
                };
                let file = root().join(format!("apps/smoked-glass/{look}/{name}.png"));
                assert!(
                    fs::read(&file).is_ok_and(|bytes| bytes == *png),
                    "{}",
                    file.display()
                );
            }
        }
    }
}

#[test]
fn every_mark_is_a_drawing_of_its_own_that_draws_something() {
    let c = catalogue();
    for file in mark_files(&c) {
        let bytes = fs::read(root().join(&file)).unwrap();
        let text = std::str::from_utf8(&bytes).unwrap_or_else(|_| panic!("{file}: not UTF-8"));
        // Nothing outside the file: no other files, pictures, scripts or fonts.
        for refused in [
            "<image", "<script", "<text", "@import", "url(http", "url(file",
        ] {
            assert!(!text.contains(refused), "{file}: holds {refused}");
        }
        for (at, _) in text.match_indices("href=\"") {
            assert!(
                text[at + 6..].starts_with('#'),
                "{file}: names something outside itself"
            );
        }
        let tree = usvg::Tree::from_data(
            &bytes,
            &usvg::Options::default(),
            &usvg::Resolvers::default(),
        )
        .unwrap_or_else(|e| panic!("{file}: {e}"));
        let size = tree.size();
        assert_eq!(
            (size.width(), size.height()),
            (MARK_UNITS, MARK_UNITS),
            "{file}"
        );
        let mut pixmap = Pixmap::new(64, 64).unwrap();
        resvg::render(&tree, Transform::from_scale(0.5, 0.5), &mut pixmap.as_mut());
        let drawn = pixmap.pixels().iter().filter(|p| p.alpha() > 0).count();
        assert!(drawn > 64, "{file}: draws almost nothing ({drawn} pixels)");
    }
}

#[test]
fn every_app_picture_is_its_size_in_8_bit_rgba_and_lies_on_the_tile() {
    let c = catalogue();
    for (file, size) in app_files(&c) {
        let bytes = fs::read(root().join(&file)).unwrap();
        let mut reader = png::Decoder::new(std::io::Cursor::new(bytes))
            .read_info()
            .unwrap_or_else(|e| panic!("{file}: {e}"));
        let mut buf = vec![0; reader.output_buffer_size().unwrap()];
        let info = reader.next_frame(&mut buf).unwrap();
        assert_eq!((info.width, info.height), (size, size), "{file}");
        assert_eq!(
            (info.color_type, info.bit_depth),
            (png::ColorType::Rgba, png::BitDepth::Eight),
            "{file}"
        );
        let pixels = &buf[..info.buffer_size()];
        let drawn = pixels.chunks(4).filter(|p| p[3] > 0).count();
        assert!(
            drawn * 50 > (size * size) as usize,
            "{file}: draws almost nothing"
        );
        // The shell draws the tile; the picture is only what lies on it. One
        // pixel of grace for the edge's anti-aliasing.
        for (i, p) in pixels.chunks(4).enumerate() {
            let (x, y) = (i as u32 % size, i as u32 / size);
            assert!(
                p[3] == 0 || !outside_the_tile(size, x, y, 1.0),
                "{file}: pixel ({x}, {y}) lies beyond the tile"
            );
        }
    }
}
