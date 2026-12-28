// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: MPL-2.0

//! What an element asks of its box reaches the quad it paints: gradients
//! with their stops, the shape of its corners, a shadow of its own.

use livspeil_ui_core::{
    App, CornerShape, Element, Fill, GradientStops, PaintCmd, Quad, Render, TestHost, ViewContext,
    div,
};
use livspeil_ui_layout::{Size, Vec2};
use livspeil_ui_theme::{Color, Elevation, Shadow, ShadowLayer};

struct One(fn() -> Element);

impl Render for One {
    fn render(&mut self, _: &mut ViewContext<'_, Self>) -> Element {
        div().p(10.0).child((self.0)().name("it"))
    }
}

/// The quad `make()` paints, and the scene's dump.
fn painted(make: fn() -> Element) -> (Quad, String) {
    let mut app = App::new();
    let root = app.new_view(One(make));
    app.set_root(root);
    let mut host = TestHost::new(app, Size::new(200.0, 200.0));
    host.run_until_idle(10);
    let id = host.app.find("it").expect("painted");
    let scene = host.scene().expect("a scene").clone();
    let quad = scene
        .commands
        .iter()
        .find_map(|c| match c {
            PaintCmd::Quad(q) if q.element == id => Some(*q),
            _ => None,
        })
        .expect("a quad");
    (quad, host.app.dump_scene(&scene))
}

fn grey(l: f32) -> Color {
    Color::oklch(l, 0.0, 0.0, 1.0)
}

#[test]
fn gradient_stops_are_one_to_four_in_order_within_the_gradient() {
    let (a, b, c) = (grey(0.2), grey(0.5), grey(0.8));
    let three = GradientStops::new(&[(0.0, a), (0.6, b), (1.0, c)]).expect("three stops");
    assert_eq!(three.as_slice(), &[(0.0, a), (0.6, b), (1.0, c)]);
    assert_eq!(GradientStops::two(a, c).as_slice(), &[(0.0, a), (1.0, c)]);
    assert!(GradientStops::new(&[]).is_none(), "none");
    assert!(
        GradientStops::new(&[(0.0, a); 5]).is_none(),
        "more than four"
    );
    assert!(
        GradientStops::new(&[(0.6, a), (0.2, b)]).is_none(),
        "out of order"
    );
    assert!(
        GradientStops::new(&[(0.0, a), (1.5, b)]).is_none(),
        "past the end"
    );
    assert!(
        GradientStops::new(&[(f32::NAN, a)]).is_none(),
        "not a number"
    );
}

#[test]
fn a_gradient_s_points_are_fractions_of_the_box_and_may_lie_beyond_it() {
    let (quad, dump) = painted(|| {
        let stops = GradientStops::new(&[(0.0, grey(0.98)), (0.6, grey(0.95)), (1.0, grey(0.89))]);
        div().size(40.0, 80.0).gradient(
            Vec2::new(0.0, -0.25),
            Vec2::new(0.0, 1.0),
            stops.expect("stops"),
        )
    });
    let r = quad.rect;
    match quad.fill {
        Some(Fill::LinearGradient { start, end, stops }) => {
            let above = Vec2::new(r.x, r.y - 0.25 * r.height);
            assert_eq!((start, end), (above, Vec2::new(r.x, r.y + r.height)));
            assert_eq!(stops.as_slice().len(), 3);
            assert_eq!(stops.as_slice()[1].0, 0.6);
        }
        other => panic!("not a gradient: {other:?}"),
    }
    assert_eq!(
        dump.matches("..").count(),
        2,
        "three colours in the dump: {dump}"
    );
}

#[test]
fn corner_shape_and_an_own_shadow_reach_the_quad() {
    let (quad, dump) = painted(|| {
        let layer = ShadowLayer {
            x: 0.0,
            y: 1.5,
            blur: 4.7,
            spread: 0.0,
            alpha: 0.5,
        };
        div()
            .size(100.0, 100.0)
            .bg(grey(0.19))
            .rounded(31.0)
            .corner_shape(CornerShape::Superellipse { exponent: 2.75 })
            // Its own shadow takes the place of its elevation's.
            .elevation(Elevation::E3)
            .shadow(Shadow {
                key: layer,
                contact: None,
            })
    });
    assert_eq!(quad.corners, CornerShape::Superellipse { exponent: 2.75 });
    let shadow = quad.shadow.expect("a shadow");
    assert_eq!(shadow.elevation, None);
    assert_eq!((shadow.layers.key.y, shadow.layers.contact), (1.5, None));
    assert!(dump.contains("corners=superellipse(2.75)"), "{dump}");
    assert!(dump.contains("shadow=own"), "{dump}");
}

#[test]
fn an_element_without_them_keeps_continuous_corners_and_its_elevation() {
    let (quad, dump) = painted(|| {
        div()
            .size(50.0, 50.0)
            .bg(grey(0.3))
            .rounded(8.0)
            .elevation(Elevation::E2)
    });
    assert_eq!(quad.corners, CornerShape::Continuous);
    assert_eq!(quad.shadow.map(|s| s.elevation), Some(Some(Elevation::E2)));
    assert!(!dump.contains("corners="), "{dump}");
    assert!(dump.contains("shadow=E2"), "{dump}");
}
