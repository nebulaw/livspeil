// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: MPL-2.0

//! The Settings app's controls (A129) in the dark and the light theme, at
//! 1x and 2x: a slider with ticks, end labels and its value, a stepper in
//! the middle and at its end, colour swatches with a custom one, key
//! recorders showing a shortcut, none and recording, and a sidebar of panes
//! with one selected and one locked.

use livspeil_ui_core::{
    App, Element, KeyLabels, Keystroke, Render, TestHost, View, ViewContext, div, text,
};
use livspeil_ui_layout::Size;
use livspeil_ui_paint::{FontSystem, PaintBridge};
use livspeil_ui_render::Color;
use livspeil_ui_theme::{Color as ThemeColor, Scheme, Theme};
use livspeil_ui_widgets::{
    KeyRecorder, NavGroup, NavItem, NavList, Slider, Stepper, Swatch, Swatches,
};

use crate::ShotError;
use crate::gallery::widen_text_runs;
use crate::scenes::{Scene, Shot};
use crate::ui::finish;

const WIDTH: u32 = 640;
const HEIGHT: u32 = 360;

struct Sheet {
    sliders: [View<Slider>; 2],
    steppers: [View<Stepper>; 2],
    recorders: [View<KeyRecorder>; 3],
}

impl Sheet {
    fn new(app: &mut App) -> Sheet {
        let speed = app.new_model(1.0_f32);
        let size = app.new_model(0.4_f32);
        let sliders = [
            app.new_view(
                Slider::new(speed, 0.25, 4.0, 0.05)
                    .logarithmic()
                    .width(200.0)
                    .ticks([0.25, 0.5, 1.0, 2.0, 4.0])
                    .ends("Slow", "Fast")
                    .format_with(|v| format!("{v:.2}\u{d7}"))
                    .show_value(),
            ),
            app.new_view(Slider::new(size, 0.0, 1.0, 0.1).width(200.0).show_value()),
        ];
        let middle = app.new_model(8.0_f64);
        let end = app.new_model(3.0_f64);
        let steppers = [
            app.new_view(Stepper::new(middle, 3.0, 24.0, 1.0)),
            app.new_view(Stepper::new(end, 3.0, 24.0, 1.0)),
        ];
        let set = app.new_model(Keystroke::parse("alt-shift-space").ok());
        let none = app.new_model(None);
        let recording = app.new_model(Keystroke::parse("ctrl-k").ok());
        let recorders = [
            app.new_view(KeyRecorder::new(set)),
            app.new_view(KeyRecorder::new(none)),
            app.new_view(KeyRecorder::new(recording)),
        ];
        Sheet {
            sliders,
            steppers,
            recorders,
        }
    }
}

fn panes() -> Vec<NavGroup> {
    vec![
        NavGroup::new([
            NavItem::new("displays", "Displays", "filled/bx-windows")
                .trailing("basic/bx-lock")
                .dimmed(true),
            NavItem::new("keyboard", "Keyboard", "filled/bx-keyboard"),
        ]),
        NavGroup::new([
            NavItem::new("appearance", "Appearance", "filled/bx-brush-sparkles"),
            NavItem::new("motion", "Motion", "filled/bx-meteor"),
        ]),
        NavGroup::new([NavItem::new("about", "About", "filled/bx-info-circle")]),
    ]
}

impl Render for Sheet {
    fn render(&mut self, cx: &mut ViewContext<'_, Self>) -> Element {
        let theme = cx.theme().clone();
        let c = theme.colors();
        let line = |label: &str, controls: Vec<Element>| {
            div()
                .flex_row()
                .items_center()
                .gap(14.0)
                .child(
                    div().w(70.0).child(
                        text(label.to_owned())
                            .font_size(12.0)
                            .text_color(c.text_secondary),
                    ),
                )
                .children(controls)
        };
        let swatches = Swatches::new(
            [
                Swatch::new(ThemeColor::oklch(0.9, 0.0, 0.0, 1.0), "Neutral"),
                Swatch::new(ThemeColor::oklch(0.62, 0.16, 300.0, 1.0), "Your colour"),
                Swatch::new(ThemeColor::oklch(0.7, 0.13, 200.0, 1.0), "Another colour"),
            ],
            Some(1),
        )
        .custom("Choose a colour", |_| {})
        .render(&theme);
        let controls = div()
            .flex_col()
            .gap(18.0)
            .child(line("Slider", vec![Element::view(&self.sliders[0])]))
            .child(line("Linear", vec![Element::view(&self.sliders[1])]))
            .child(line(
                "Stepper",
                self.steppers.iter().map(Element::view).collect(),
            ))
            .child(line("Swatches", vec![swatches]))
            .child(line(
                "Keys",
                self.recorders
                    .iter()
                    .enumerate()
                    .map(|(i, r)| div().name(format!("cap-{i}")).child(Element::view(r)))
                    .collect(),
            ));
        let sidebar = div().w(200.0).child(
            NavList::new(panes())
                .selected(Some("appearance"))
                .render(&theme),
        );
        div()
            .w_full()
            .h_full()
            .flex_row()
            .gap(24.0)
            .p(20.0)
            .bg(c.surface[0])
            .child(sidebar)
            .child(controls)
    }
}

fn sheet(scheme: Scheme, scale: f32) -> Result<Shot, ShotError> {
    let bridge = PaintBridge::new(FontSystem::test());
    let mut app = App::new();
    app.set_text_measurer(bridge.text.measurer());
    app.set_key_labels(KeyLabels::Words);
    app.set_theme(Theme {
        scheme,
        ..Theme::default()
    });
    let sheet = Sheet::new(&mut app);
    let view = app.new_view(sheet);
    app.set_root(view);
    #[allow(clippy::cast_precision_loss)]
    let mut host = TestHost::new(app, Size::new(WIDTH as f32, HEIGHT as f32));
    host.run_until_idle(100);
    // The last keycap records.
    let cap = host
        .app
        .find("cap-2")
        .and_then(|id| host.app.bounds(id))
        .ok_or_else(|| ShotError::Scene("no keycap".into()))?
        .center();
    host.click(cap.x, cap.y);
    host.run_until_idle(300);
    let mut scene = host
        .scene()
        .cloned()
        .ok_or_else(|| ShotError::Scene("the view drew no frame".into()))?;
    widen_text_runs(&mut scene);
    finish(bridge, &scene, scale, |_, _| Ok(()))
}

fn dark(scale: f32) -> Result<Shot, ShotError> {
    sheet(Scheme::Dark, scale)
}

fn light(scale: f32) -> Result<Shot, ShotError> {
    sheet(Scheme::Light, scale)
}

type Named = (&'static str, f32, fn(f32) -> Result<Shot, ShotError>);

/// `settings-controls-<scheme>-<scale>`.
pub fn scenes() -> Vec<Scene> {
    let all: [Named; 4] = [
        ("settings-controls-dark-1x", 1.0, dark),
        ("settings-controls-dark-2x", 2.0, dark),
        ("settings-controls-light-1x", 1.0, light),
        ("settings-controls-light-2x", 2.0, light),
    ];
    all.map(|(name, scale, build)| Scene {
        name,
        description: "the Settings app's controls: slider, stepper, swatches, key recorders, sidebar",
        width: WIDTH,
        height: HEIGHT,
        scale,
        build,
        // The sheet paints its own background.
        clear: || Color::BLACK,
    })
    .to_vec()
}
