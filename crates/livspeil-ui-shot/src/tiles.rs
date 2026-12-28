// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: MPL-2.0

//! The app tile (D124) in the dark and the light theme, at 1x and 2x: at 96,
//! 48 and 24 px, two apps with Livspeil's Smoked Glass pictures, an app
//! without a picture, and a flat tile of its shape (the dock's Find).

use livspeil_ui_core::{App, Element, ImageData, Render, TestHost, ViewContext, div, icon};
use livspeil_ui_layout::Size;
use livspeil_ui_paint::{FontSystem, PaintBridge};
use livspeil_ui_render::Color;
use livspeil_ui_theme::{Scheme, Theme};
use livspeil_ui_widgets::{app_tile, flat_tile};

use crate::ShotError;
use crate::scenes::{Scene, Shot};
use crate::ui::finish;

const SIDES: [f32; 3] = [96.0, 48.0, 24.0];
const GAP: f32 = 16.0;
const WIDTH: u32 = 16 + 4 * (96 + 16);
const HEIGHT: u32 = 16 + (96 + 16) + (48 + 16) + (24 + 16);

/// A Smoked Glass picture: the app, the scheme, and its sizes in pixels.
type Picture = (&'static str, Scheme, u32, &'static [u8]);

/// A picture of `assets/icons/apps/smoked-glass`.
macro_rules! glass {
    ($file:literal) => {
        include_bytes!(concat!(
            "../../../assets/icons/apps/smoked-glass/",
            $file,
            ".png"
        ))
    };
}

const PICTURES: [Picture; 16] = [
    ("terminal", Scheme::Dark, 512, glass!("dark/terminal")),
    ("terminal", Scheme::Dark, 96, glass!("dark/terminal-96")),
    ("terminal", Scheme::Dark, 48, glass!("dark/terminal-48")),
    ("terminal", Scheme::Dark, 24, glass!("dark/terminal-24")),
    ("terminal", Scheme::Light, 512, glass!("light/terminal")),
    ("terminal", Scheme::Light, 96, glass!("light/terminal-96")),
    ("terminal", Scheme::Light, 48, glass!("light/terminal-48")),
    ("terminal", Scheme::Light, 24, glass!("light/terminal-24")),
    ("files", Scheme::Dark, 512, glass!("dark/files")),
    ("files", Scheme::Dark, 96, glass!("dark/files-96")),
    ("files", Scheme::Dark, 48, glass!("dark/files-48")),
    ("files", Scheme::Dark, 24, glass!("dark/files-24")),
    ("files", Scheme::Light, 512, glass!("light/files")),
    ("files", Scheme::Light, 96, glass!("light/files-96")),
    ("files", Scheme::Light, 48, glass!("light/files-48")),
    ("files", Scheme::Light, 24, glass!("light/files-24")),
];

/// The smallest picture of `app` in `scheme` at least `px` wide, decoded.
fn picture(app: &str, scheme: Scheme, px: u32) -> Result<ImageData, ShotError> {
    let mine: Vec<&Picture> = PICTURES
        .iter()
        .filter(|p| p.0 == app && p.1 == scheme)
        .collect();
    let best = mine
        .iter()
        .filter(|p| p.2 >= px)
        .min_by_key(|p| p.2)
        .or_else(|| mine.iter().max_by_key(|p| p.2))
        .ok_or_else(|| ShotError::Scene(format!("no picture of {app}")))?;
    decode(best.3).ok_or_else(|| ShotError::Scene(format!("{app}: not an 8-bit RGBA PNG")))
}

/// An 8-bit RGBA PNG as premultiplied pixels.
fn decode(bytes: &[u8]) -> Option<ImageData> {
    let mut reader = png::Decoder::new(std::io::Cursor::new(bytes))
        .read_info()
        .ok()?;
    let mut rgba = vec![0; reader.output_buffer_size()?];
    let info = reader.next_frame(&mut rgba).ok()?;
    if info.color_type != png::ColorType::Rgba || info.bit_depth != png::BitDepth::Eight {
        return None;
    }
    rgba.truncate(info.buffer_size());
    for p in rgba.as_chunks_mut::<4>().0 {
        let a = u16::from(p[3]);
        for c in &mut p[..3] {
            *c = ((u16::from(*c) * a + 127) / 255) as u8;
        }
    }
    ImageData::new(info.width, info.height, rgba)
}

struct Tiles {
    /// For each side, the two apps' pictures.
    pictures: Vec<[ImageData; 2]>,
}

impl Render for Tiles {
    fn render(&mut self, cx: &mut ViewContext<'_, Self>) -> Element {
        let theme = cx.theme().clone();
        let c = theme.colors();
        let mut sheet = div()
            .w_full()
            .h_full()
            .flex_col()
            .p(GAP / 2.0)
            .bg(c.surface[0]);
        for (side, [terminal, files]) in SIDES.into_iter().zip(&self.pictures) {
            let find = icon("basic/bx-search")
                .size(side * 0.5, side * 0.5)
                .text_color(c.text_primary);
            let cell = |shown: Element| div().p(GAP / 2.0).child(shown);
            sheet = sheet.child(
                div()
                    .flex_row()
                    .child(cell(app_tile(Some(terminal), side, &theme)))
                    .child(cell(app_tile(Some(files), side, &theme)))
                    .child(cell(app_tile(None, side, &theme)))
                    .child(cell(flat_tile(find, side, c.surface[3], &theme))),
            );
        }
        sheet
    }
}

#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn sheet(scheme: Scheme, scale: f32) -> Result<Shot, ShotError> {
    let mut pictures = Vec::new();
    for side in SIDES {
        let px = (side * scale).round() as u32;
        pictures.push([
            picture("terminal", scheme, px)?,
            picture("files", scheme, px)?,
        ]);
    }
    let bridge = PaintBridge::new(FontSystem::test());
    let mut app = App::new();
    app.set_text_measurer(bridge.text.measurer());
    app.set_theme(Theme {
        scheme,
        ..Theme::default()
    });
    let view = app.new_view(Tiles { pictures });
    app.set_root(view);
    let mut host = TestHost::new(app, Size::new(WIDTH as f32, HEIGHT as f32));
    host.run_until_idle(100);
    let scene = host
        .scene()
        .cloned()
        .ok_or_else(|| ShotError::Scene("the view drew no frame".into()))?;
    finish(bridge, &scene, scale, |_, _| Ok(()))
}

fn dark(scale: f32) -> Result<Shot, ShotError> {
    sheet(Scheme::Dark, scale)
}

fn light(scale: f32) -> Result<Shot, ShotError> {
    sheet(Scheme::Light, scale)
}

type Named = (&'static str, f32, fn(f32) -> Result<Shot, ShotError>);

/// `app-tiles-<scheme>-<scale>`.
pub fn scenes() -> Vec<Scene> {
    let all: [Named; 4] = [
        ("app-tiles-dark-1x", 1.0, dark),
        ("app-tiles-dark-2x", 2.0, dark),
        ("app-tiles-light-1x", 1.0, light),
        ("app-tiles-light-2x", 2.0, light),
    ];
    all.map(|(name, scale, build)| Scene {
        name,
        description: "app tiles at 96, 48 and 24 px: two Smoked Glass apps, one without a picture, a flat tile",
        width: WIDTH,
        height: HEIGHT,
        scale,
        build,
        // The sheet paints its own background.
        clear: || Color::BLACK,
    })
    .to_vec()
}
