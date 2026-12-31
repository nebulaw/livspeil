// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: MPL-2.0

//! The embedded set: complete, parseable and visible at every size.

use std::collections::BTreeSet;
use std::path::Path;

use livspeil_ui_icons::{Command, IconId, IconRasterizer, VIEW_BOX, parse_svg};

#[test]
fn registry_matches_the_vendored_directory() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/icons");
    let on_disk: BTreeSet<String> = std::fs::read_dir(root.join("livspeil"))
        .unwrap()
        .filter_map(|e| {
            let name = e.unwrap().file_name().into_string().unwrap();
            name.strip_suffix(".svg").map(str::to_owned)
        })
        .collect();
    let names: Vec<&str> = IconId::all().map(IconId::name).collect();
    assert_eq!(names.len(), 105);
    // Sorted (name lookup is a binary search).
    assert!(names.windows(2).all(|w| w[0] < w[1]));
    // Every one of Livspeil's own is embedded; of the Boxicons set, the
    // names chosen, each a file there.
    let (core, rest): (Vec<&str>, Vec<&str>) = names.iter().partition(|n| n.contains('/'));
    assert_eq!(on_disk, rest.iter().map(|n| (*n).to_owned()).collect());
    for name in core {
        assert!(
            root.join(format!("boxicons-core/{name}.svg")).is_file(),
            "{name}"
        );
    }
    for id in IconId::all() {
        assert_eq!(IconId::from_name(id.name()), Some(id));
    }
    assert_eq!(IconId::from_name("bx-trash"), None);
    assert_eq!(IconId::from_name(""), None);
}

#[test]
fn every_icon_parses_inside_its_view_box() {
    for id in IconId::all() {
        let shapes = parse_svg(id.svg()).unwrap_or_else(|e| panic!("{}: {e}", id.name()));
        for command in shapes.iter().flatten() {
            let end = match command {
                Command::MoveTo(p) | Command::LineTo(p) => *p,
                Command::QuadTo(_, p) | Command::CurveTo(_, _, p) => *p,
                Command::Close => continue,
            };
            // A wrong relative or smooth command flies off the canvas.
            assert!(
                (-0.5..=VIEW_BOX + 0.5).contains(&end.x)
                    && (-0.5..=VIEW_BOX + 0.5).contains(&end.y),
                "{}: point {end:?} outside the view box",
                id.name()
            );
        }
    }
}

#[test]
fn every_icon_rasterizes_at_every_size_and_scale() {
    let mut r = IconRasterizer::new();
    for id in IconId::all() {
        for size in [14.0, 16.0, 20.0, 24.0] {
            for scale in [1.0, 2.0] {
                let px: f32 = size * scale;
                let mask = r.rasterize(id, px).unwrap();
                assert_eq!(mask.side, px as u32);
                assert_eq!(mask.data.len(), (mask.side * mask.side) as usize);
                let ink: u32 = mask.data.iter().map(|&a| u32::from(a)).sum();
                let covered = ink as f32 / (255.0 * px * px);
                // The least is an arrow, a thin line in its square.
                assert!(
                    (0.045..0.95).contains(&covered),
                    "{} at {px}px covers {covered}",
                    id.name()
                );
                // Solid somewhere; a lone line two units thick (a minus)
                // falls between two rows of pixels and is half ink in each.
                assert!(mask.data.iter().any(|&a| a > 120), "{}", id.name());
            }
        }
    }
}

#[test]
fn odd_sizes_are_rounded_up_and_clamped() {
    let mut r = IconRasterizer::new();
    let id = IconId::from_name("filled/bx-copy").unwrap();
    assert_eq!(r.rasterize(id, 17.5).unwrap().side, 18);
    assert_eq!(r.rasterize(id, 0.0).unwrap().side, 1);
    assert_eq!(r.rasterize(id, f32::NAN).unwrap().side, 1);
    assert_eq!(r.rasterize(id, 1e9).unwrap().side, 512);
}

#[test]
fn rect_and_path_are_both_drawn() {
    // filled/bx-copy is a rounded rect (8..22 x 2..16) and a path below and left.
    let mask = IconRasterizer::new()
        .rasterize(IconId::from_name("filled/bx-copy").unwrap(), 24.0)
        .unwrap();
    let at = |x: u32, y: u32| mask.data[(y * mask.side + x) as usize];
    assert_eq!(at(15, 9), 255, "inside the rect");
    assert_eq!(at(4, 15), 255, "inside the path");
    assert_eq!(at(3, 3), 0, "empty top left");
    assert_eq!(at(21, 21), 0, "empty bottom right");
    assert!(at(8, 2) < 128, "the rect's corner is rounded");
}

/// The two vendored icons the SVG subset cannot draw: they need the
/// even-odd fill rule.
const UNDRAWABLE: [&str; 2] = ["brands/bx-github", "brands/bx-whatsapp"];

/// Every icon of the full Boxicons core set parses, so any of them can be
/// registered without touching the parser; the exceptions are known.
#[test]
fn the_whole_core_set_parses_but_the_known_exceptions() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/icons/boxicons-core");
    let mut failed = Vec::new();
    let mut count = 0;
    for style in ["basic", "filled", "brands"] {
        for entry in std::fs::read_dir(root.join(style)).unwrap() {
            let path = entry.unwrap().path();
            let source = std::fs::read_to_string(&path).unwrap();
            count += 1;
            if let Err(e) = parse_svg(&source) {
                let stem = path.file_stem().unwrap().to_string_lossy();
                failed.push(format!("{style}/{stem}: {e}"));
            }
        }
    }
    assert_eq!(count, 4063);
    failed.sort();
    let names: Vec<&str> = failed
        .iter()
        .map(|f| f.split(':').next().unwrap())
        .collect();
    assert_eq!(names, UNDRAWABLE, "{failed:#?}");
}
