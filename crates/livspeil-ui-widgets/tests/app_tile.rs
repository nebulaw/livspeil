// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: MPL-2.0

//! The app tile (D124): the theme's raised tile, drawn in code, with an
//! app's picture on it.

mod common;

use common::host_sized;
use livspeil_ui_core::{CornerShape, Fill, ImageData, PaintCmd, Quad, Scene, div, text};
use livspeil_ui_layout::{Rect, Size};
use livspeil_ui_theme::Theme;
use livspeil_ui_widgets::{NO_PICTURE, app_tile, flat_tile, glyph_tile};

const SIDE: f32 = 96.0;

/// The scene of an app tile `SIDE` wide at (10, 10) in `theme`.
fn drawn(picture: Option<ImageData>, theme: Theme) -> Scene {
    let (mut h, _) = host_sized(Size::new(120.0, 120.0), move |app, _| {
        app.set_theme(theme);
        Box::new(move |cx| {
            let theme = cx.theme().clone();
            div()
                .p(10.0)
                .child(app_tile(picture.as_ref(), SIDE, &theme))
        })
    });
    h.run_until_idle(10);
    h.scene().expect("a frame").clone()
}

/// The quads of the tile's shape, in the order they are painted.
fn layers(scene: &Scene) -> Vec<Quad> {
    let quads = scene.commands.iter().filter_map(|c| match c {
        PaintCmd::Quad(q) if matches!(q.corners, CornerShape::Superellipse { .. }) => Some(*q),
        _ => None,
    });
    quads.collect()
}

fn near(a: f32, b: f32) -> bool {
    (a - b).abs() < 1e-3
}

#[test]
fn the_tile_is_lit_from_above_in_four_layers_of_its_shape() {
    let theme = Theme::default();
    let colors = theme.colors();
    let [face, light, lower, edge] = layers(&drawn(None, theme.clone()))[..] else {
        panic!("four layers");
    };
    // 4.6875% of the side around it, in whole pixels, corners of CSS
    // superellipse(1.45).
    let tile = Rect::new(15.0, 15.0, 86.0, 86.0);
    for q in [face, light, edge] {
        assert!(
            near(q.rect.x, tile.x) && near(q.rect.width, tile.width),
            "{q:?}"
        );
        assert!(near(q.radii.top_left, 0.31 * 86.0), "{q:?}");
        let CornerShape::Superellipse { exponent } = q.corners else {
            unreachable!()
        };
        assert!(near(exponent, 1.45f32.exp2()), "{exponent}");
    }
    // The face: top, face at 60%, bottom, over its own shadow.
    let Some(Fill::LinearGradient { stops, .. }) = face.fill else {
        panic!("{face:?}")
    };
    let wanted = [
        (0.0, colors.tile_top),
        (0.6, colors.tile_face),
        (1.0, colors.tile_bottom),
    ];
    assert_eq!(stops.as_slice(), &wanted);
    let shadow = face.shadow.expect("a shadow");
    assert_eq!(shadow.elevation, None);
    let key = shadow.layers.key;
    assert!(
        near(key.y, 0.015 * SIDE) && near(key.blur, 0.047 * SIDE),
        "{key:?}"
    );
    assert_eq!(key.alpha, colors.tile_shadow.alpha);
    // The light along the top: the face again, 2 px lower, over light, its
    // gradient running on up to the tile's top.
    assert_eq!(light.fill, Some(Fill::Solid(colors.top_highlight)));
    assert!(near(lower.rect.y, tile.y + 2.0) && near(lower.rect.bottom(), tile.bottom()));
    let Some(Fill::LinearGradient {
        start, stops: same, ..
    }) = lower.fill
    else {
        panic!("{lower:?}")
    };
    assert!(near(start.y, tile.y) && same == stops, "{start:?}");
    // The hairline inside its edge, over all of it.
    assert_eq!(edge.fill, None);
    let border = edge.border.expect("a hairline");
    assert_eq!((border.width, border.color), (1.0, colors.tile_edge));
}

#[test]
fn a_picture_lies_on_the_whole_icon_and_without_one_a_window_does() {
    let picture = ImageData::new(4, 4, vec![255; 64]).expect("pixels");
    let scene = drawn(Some(picture), Theme::default());
    let images = scene.commands.iter().filter_map(|c| match c {
        PaintCmd::Image(i) => Some(i.rect),
        _ => None,
    });
    let images: Vec<Rect> = images.collect();
    assert_eq!(images, [Rect::new(10.0, 10.0, SIDE, SIDE)]);
    let scene = drawn(None, Theme::default());
    let window = scene.commands.iter().any(|c| match c {
        PaintCmd::Icon(i) => i.name.as_ref() == NO_PICTURE,
        _ => false,
    });
    assert!(window, "no window on the tile");
}

#[test]
fn a_theme_restyles_every_tile() {
    let theme = Theme::parse(
        "[components.tile]\nsquareness = 2\nradius = 0.2\nhighlight = 0.05\n\
         [colors.dark]\n\"tile.face\" = \"#202020\"\n",
    )
    .expect("a theme");
    let face_color = theme.colors().tile_face;
    let [face, _, lower, _] = layers(&drawn(None, theme))[..] else {
        panic!("four layers");
    };
    assert_eq!(face.corners, CornerShape::Superellipse { exponent: 4.0 });
    assert!(near(face.radii.top_left, 0.2 * 86.0));
    assert!(near(lower.rect.y - face.rect.y, (0.05 * SIDE).round()));
    let Some(Fill::LinearGradient { stops, .. }) = face.fill else {
        panic!("{face:?}")
    };
    assert_eq!(stops.as_slice()[1].1, face_color);
}

/// Every tile is as wide as it is painted, in a row with less room than
/// its content wants.
#[test]
fn a_tile_never_shrinks_below_its_side() {
    let (h, _) = host_sized(Size::new(120.0, 120.0), |_, _| {
        Box::new(|cx| {
            let theme = cx.theme().clone();
            let words = "words that want far more room than the row has";
            let row = |name: &str, tile| {
                div()
                    .name(name.to_owned())
                    .flex_row()
                    .w(100.0)
                    .child(tile)
                    .child(text(words).nowrap())
            };
            div()
                .flex_col()
                .child(row("app", app_tile(None, 48.0, &theme)))
                .child(row("glyph", glyph_tile(div(), 48.0, &theme)))
                .child(row(
                    "flat",
                    flat_tile(div(), 48.0, theme.colors().accent, &theme),
                ))
        })
    });
    for row in ["app", "glyph", "flat"] {
        let icon = h.app.find(row).expect("the row").child("icon");
        let at = h.app.bounds(icon).expect("laid out");
        assert_eq!((at.width, at.height), (48.0, 48.0), "{row}");
    }
}
