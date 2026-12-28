// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: MPL-2.0

//! Livspeil's own icons are what `assets/icons/catalogue.toml` says (D124):
//! every file under `brand/` and `apps/` is listed and every listed file is
//! there, each drawing reads on its own and draws something, and each app's
//! picture is the size its name says and lies on the tile the shell draws.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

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
    tile: Tile,
}

/// The raised tile every app icon stands on (D124).
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
#[allow(dead_code)] // the shell's to read; here it has to be whole, and gives the tile's shape
struct Tile {
    from: String,
    inset: f32,
    radius: f32,
    superellipse: f32,
    radius_round: f32,
    face_stop: f32,
    highlight: f32,
    shadow_y: f32,
    shadow_blur: f32,
    fit: f32,
    fit_small: f32,
    art_shadow: ArtShadow,
    light: TileColours,
    dark: TileColours,
}

impl Tile {
    /// Whether the centre of pixel (`x`, `y`) of a `side` px icon lies outside
    /// the tile grown by `grow` px: the superellipse of `assets/icons`'
    /// `[tile]`, `|u|^n + |v|^n <= 1` in each corner's square.
    fn outside(&self, side: u32, x: u32, y: u32, grow: f32) -> bool {
        let side = side as f32;
        let (lo, hi) = (side * self.inset - grow, side * (1.0 - self.inset) + grow);
        let r = self.radius * side * (1.0 - 2.0 * self.inset) + grow;
        let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
        if px < lo || px > hi || py < lo || py > hi {
            return true;
        }
        let n = 2f32.powf(self.superellipse);
        let corner = |c: f32| ((lo + r - c).max(c - (hi - r)).max(0.0)) / r;
        corner(px).powf(n) + corner(py).powf(n) > 1.0
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
#[allow(dead_code)]
struct ArtShadow {
    y: f32,
    blur: f32,
    color: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
#[allow(dead_code)]
struct TileColours {
    top: String,
    face: String,
    bottom: String,
    edge: String,
    highlight: String,
    shadow: String,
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
    let t = &c.tile;
    for (what, v) in [
        ("inset", t.inset),
        ("radius", t.radius),
        ("fit", t.fit),
        ("fit_small", t.fit_small),
    ] {
        assert!(
            v > 0.0 && v < 1.0,
            "tile: {what} is a fraction of the side, not {v}"
        );
    }
    for (mark, m) in &c.marks {
        assert!(
            id(mark) && !m.from.is_empty() && !m.files.is_empty(),
            "mark {mark}"
        );
        assert!(m.variants.iter().all(|v| id(v)), "{mark}: variants");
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
                p[3] == 0 || !c.tile.outside(size, x, y, 1.0),
                "{file}: pixel ({x}, {y}) lies beyond the tile"
            );
        }
    }
}
