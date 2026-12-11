// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The screen the desktop lays out for (A29 slice 3). It is the real one
//! unless the Debug mode emulates another: a resolution, a scale, or both.
//! [`screen`] is the one rule every reader goes through: the desktop's
//! layout (Desk's output), the size the Floor tells its clients and the
//! scale they draw at, and the stage's frame on the Debug canvas. The
//! person's view of the frame (zoom, pan) is apart from it and never
//! reaches a client.

use livspeil_ui_layout::Size;

/// The narrowest and widest an emulated resolution may be, a side, in
/// physical pixels.
pub const SIDE: (u32, u32) = (320, 7680);
/// The smallest and largest emulated scale.
pub const SCALE: (f32, f32) = (0.5, 4.0);

/// The resolutions the Debug mode offers, in physical pixels.
pub const PRESETS: [(u32, u32); 6] = [
    (1280, 800),
    (1366, 768),
    (1920, 1080),
    (2560, 1440),
    (3840, 2160),
    (1080, 1920),
];
/// The scales it offers.
pub const SCALES: [f32; 5] = [1.0, 1.25, 1.5, 1.75, 2.0];

/// A screen emulated instead of the real one; a part left `None` is the
/// real screen's.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Emulated {
    /// Width and height in physical pixels.
    pub resolution: Option<(u32, u32)>,
    /// Physical pixels per logical pixel.
    pub scale: Option<f32>,
}

impl Emulated {
    /// Within bounds: sides clamped, a scale that is not finite dropped
    /// and the rest clamped; `None` when it emulates nothing.
    #[must_use]
    pub fn bounded(self) -> Option<Emulated> {
        let resolution = self
            .resolution
            .map(|(w, h)| (w.clamp(SIDE.0, SIDE.1), h.clamp(SIDE.0, SIDE.1)));
        let scale = self
            .scale
            .filter(|s| s.is_finite())
            .map(|s| s.clamp(SCALE.0, SCALE.1));
        (resolution.is_some() || scale.is_some()).then_some(Emulated { resolution, scale })
    }
}

/// The desktop's screen: its logical size and scale, given the real one's
/// (`viewport` logical pixels at `scale`) and what is emulated.
#[must_use]
pub fn screen(emulated: Option<Emulated>, viewport: Size, scale: f32) -> (Size, f32) {
    let Some(emulated) = emulated else {
        return (viewport, scale);
    };
    let real = (viewport.width * scale, viewport.height * scale);
    #[allow(clippy::cast_precision_loss)]
    let (w, h) = emulated
        .resolution
        .map_or(real, |(w, h)| (w as f32, h as f32));
    let s = emulated.scale.unwrap_or(scale).max(f32::EPSILON);
    (
        Size::new((w / s).round().max(1.0), (h / s).round().max(1.0)),
        s,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_real_screen_unless_one_is_emulated() {
        let real = Size::new(1280.0, 720.0);
        assert_eq!(screen(None, real, 2.0), (real, 2.0));
        let hd = Emulated {
            resolution: Some((1920, 1080)),
            scale: None,
        };
        assert_eq!(screen(Some(hd), real, 2.0), (Size::new(960.0, 540.0), 2.0));
        let fractional = Emulated {
            resolution: None,
            scale: Some(1.25),
        };
        assert_eq!(
            screen(Some(fractional), real, 2.0),
            (Size::new(2048.0, 1152.0), 1.25),
            "the real resolution at another scale"
        );
    }

    #[test]
    fn emulated_screens_are_bounded() {
        let huge = Emulated {
            resolution: Some((100_000, 1)),
            scale: Some(f32::NAN),
        }
        .bounded()
        .expect("a resolution");
        assert_eq!(huge.resolution, Some((7680, 320)));
        assert_eq!(huge.scale, None);
        let tiny = Emulated {
            resolution: None,
            scale: Some(0.01),
        };
        assert_eq!(tiny.bounded().and_then(|e| e.scale), Some(0.5));
        assert_eq!(Emulated::default().bounded(), None);
    }
}
