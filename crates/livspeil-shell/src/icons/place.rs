// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! An app's own logo laid on the canvas of its icon, as a picture that lies
//! on the app's tile (D124): fitted in the middle, over its own soft shadow,
//! as the theme's `[components.tile]` says. Done once, as icons are read.

use livspeil_ui_core::ImageData;
use livspeil_ui_icons::Appearance;
use livspeil_ui_theme::{Scheme, Theme};
use resvg::tiny_skia::Pixmap;

/// A blur this small is none.
const NO_BLUR: f32 = 0.05;

/// How the icons of apps are read: the side of an icon in pixels, whose
/// tile Livspeil's pictures are for, and how an app's own logo lies on its
/// tile.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct IconLayout {
    /// The icon's side in pixels.
    pub px: u32,
    /// The scheme whose tile they lie on.
    pub appearance: Appearance,
    /// The side of the logo, a fraction of the icon's.
    pub fit: f32,
    /// How far below the logo its shadow lies, a fraction of the side.
    pub shadow_y: f32,
    /// The shadow's blur (its standard deviation, as CSS's `drop-shadow`),
    /// a fraction of the side.
    pub shadow_blur: f32,
    /// The opacity of the (black) shadow.
    pub shadow_alpha: f32,
}

impl IconLayout {
    /// For icons shown `side` logical pixels wide at `scale` pixels to the
    /// logical one, on `theme`'s tile.
    #[must_use]
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    pub fn new(side: f32, scale: f32, theme: &Theme) -> Self {
        let tile = &theme.tokens.components.tile;
        let fit = if side <= tile.small {
            tile.fit_small
        } else {
            tile.fit
        };
        let appearance = match theme.scheme {
            Scheme::Light => Appearance::Light,
            Scheme::Dark => Appearance::Dark,
        };
        IconLayout {
            px: (side * scale).round().max(1.0) as u32,
            appearance,
            fit,
            shadow_y: tile.picture_shadow_y,
            shadow_blur: tile.picture_shadow_blur,
            shadow_alpha: tile.picture_shadow_alpha,
        }
    }

    /// The side in pixels the logo is drawn at.
    #[must_use]
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        clippy::cast_precision_loss
    )]
    /// As many pixels are left on each side of it, so that it lies in the
    /// middle on whole pixels.
    pub(super) fn logo_px(&self) -> u32 {
        let px = self.px as f32;
        let side = ((px - px * self.fit.clamp(0.0, 1.0)) / 2.0).round();
        (px - 2.0 * side).max(1.0 + px % 2.0) as u32
    }
}

/// `logo` (premultiplied, square, [`IconLayout::logo_px`] wide) in the
/// middle of an icon of `layout`, over its shadow.
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss
)]
pub(super) fn on_tile(logo: &Pixmap, layout: &IconLayout) -> Option<ImageData> {
    let (px, side) = (layout.px as usize, logo.width() as usize);
    if side > px || logo.height() as usize != side {
        return None;
    }
    let at = (px - side) / 2;
    let mut out = vec![0u8; px * px * 4];
    for (row, line) in logo.data().chunks_exact(side * 4).enumerate() {
        let from = ((at + row) * px + at) * 4;
        out[from..from + side * 4].copy_from_slice(line);
    }
    let cover: Vec<f32> = out
        .as_chunks::<4>()
        .0
        .iter()
        .map(|p| f32::from(p[3]) / 255.0)
        .collect();
    let shade = shadow(&cover, px, layout);
    for (p, s) in out.as_chunks_mut::<4>().0.iter_mut().zip(shade) {
        // Black under the logo: only the cover grows.
        let a = f32::from(p[3]) / 255.0;
        p[3] = ((a + s * (1.0 - a)) * 255.0).round().clamp(0.0, 255.0) as u8;
    }
    ImageData::new(layout.px, layout.px, out)
}

/// The shadow `cover` casts on an icon `px` wide: blurred, lowered, at the
/// layout's opacity.
#[allow(clippy::cast_precision_loss)]
fn shadow(cover: &[f32], px: usize, layout: &IconLayout) -> Vec<f32> {
    let side = px as f32;
    let blurred = blur(cover, px, layout.shadow_blur * side);
    let down = layout.shadow_y * side;
    let alpha = layout.shadow_alpha.clamp(0.0, 1.0);
    let at = |x: usize, y: isize| {
        let inside = (0..px as isize).contains(&y);
        if inside {
            blurred[y as usize * px + x]
        } else {
            0.0
        }
    };
    let (whole, part) = (down.floor() as isize, down.fract());
    let mut out = vec![0.0; px * px];
    for y in 0..px {
        for x in 0..px {
            let above = y as isize - whole;
            let v = at(x, above) * (1.0 - part) + at(x, above - 1) * part;
            out[y * px + x] = v * alpha;
        }
    }
    out
}

/// `values` (`px` a side) blurred by a Gaussian of standard deviation `sigma`
/// pixels; what lies beyond the edges is nothing.
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss,
    clippy::cast_possible_wrap
)]
fn blur(values: &[f32], px: usize, sigma: f32) -> Vec<f32> {
    // Not a number is no blur either.
    if sigma.is_nan() || sigma < NO_BLUR {
        return values.to_vec();
    }
    let reach = (sigma * 3.0).ceil() as isize;
    let mut kernel: Vec<f32> = (-reach..=reach)
        .map(|i| (-((i * i) as f32) / (2.0 * sigma * sigma)).exp())
        .collect();
    let total: f32 = kernel.iter().sum();
    kernel.iter_mut().for_each(|k| *k /= total);
    let pass = |from: &[f32], step: (usize, usize)| {
        let mut to = vec![0.0; px * px];
        for y in 0..px {
            for x in 0..px {
                let mut sum = 0.0;
                for (k, weight) in kernel.iter().enumerate() {
                    let d = k as isize - reach;
                    let (sx, sy) = (
                        x as isize + d * step.0 as isize,
                        y as isize + d * step.1 as isize,
                    );
                    if (0..px as isize).contains(&sx) && (0..px as isize).contains(&sy) {
                        sum += from[sy as usize * px + sx as usize] * weight;
                    }
                }
                to[y * px + x] = sum;
            }
        }
        to
    };
    pass(&pass(values, (1, 0)), (0, 1))
}

#[cfg(test)]
mod tests {
    use resvg::tiny_skia::Color;

    use super::*;

    fn layout(px: u32) -> IconLayout {
        IconLayout::new(px as f32 / 2.0, 2.0, &Theme::default())
    }

    fn red(side: u32) -> Pixmap {
        let mut p = Pixmap::new(side, side).unwrap();
        p.fill(Color::from_rgba8(255, 0, 0, 255));
        p
    }

    fn pixel(icon: &ImageData, px: u32, x: u32, y: u32) -> [u8; 4] {
        let at = ((y * px + x) * 4) as usize;
        icon.rgba()[at..at + 4].try_into().unwrap()
    }

    #[test]
    fn a_logo_takes_the_tile_s_fit_of_the_icon_and_its_small_fit_when_small() {
        // By default 60 % at every size: a 26 px logo on the dock's 40 px tile,
        // and as many pixels on each side of it at every size and scale.
        let theme = Theme::default();
        assert_eq!(IconLayout::new(44.0, 1.0, &theme).logo_px(), 26);
        assert_eq!(IconLayout::new(44.0, 2.0, &theme).px, 88);
        assert_eq!(IconLayout::new(44.0, 2.0, &theme).logo_px(), 52);
        for side in 8..=128 {
            for scale in [1.0, 1.25, 4.0 / 3.0, 1.5, 2.0, 3.0] {
                let l = IconLayout::new(side as f32, scale, &theme);
                assert_eq!((l.px - l.logo_px()) % 2, 0, "{side} at {scale}");
            }
        }
        let theme = Theme::parse("[components.tile]\nfit = 0.5\nfit_small = 0.7\n").unwrap();
        assert_eq!(IconLayout::new(48.0, 2.0, &theme).fit, 0.7);
        assert_eq!(IconLayout::new(64.0, 2.0, &theme).fit, 0.5);
    }

    #[test]
    fn the_logo_lies_in_the_middle_over_a_shadow_below_it() {
        let l = layout(128);
        let side = l.logo_px();
        let icon = on_tile(&red(side), &l).unwrap();
        let at = (128 - side) / 2;
        // The logo is as it was, in the middle.
        assert_eq!(pixel(&icon, 128, 64, 64), [255, 0, 0, 255]);
        assert_eq!(pixel(&icon, 128, at, at), [255, 0, 0, 255]);
        // Below it there is shadow, black, not above it nor in the corners.
        let below = pixel(&icon, 128, 64, at + side + 1);
        let above = pixel(&icon, 128, 64, at - 2);
        assert!(below[3] > above[3] && below[3] > 0, "{below:?} {above:?}");
        assert_eq!(&below[..3], &[0, 0, 0]);
        assert_eq!(pixel(&icon, 128, 0, 0), [0, 0, 0, 0]);
        // Never more than the shadow's opacity.
        let most = (l.shadow_alpha * 255.0).round() as u8 + 1;
        assert!(below[3] <= most, "{below:?}");
    }

    #[test]
    fn a_logo_too_big_or_not_square_is_refused() {
        let l = layout(64);
        assert!(on_tile(&red(65), &l).is_none());
        assert!(on_tile(&Pixmap::new(10, 12).unwrap(), &l).is_none());
    }

    #[test]
    fn a_blur_keeps_what_there_is_and_none_is_none() {
        let mut v = vec![0.0; 16 * 16];
        v[8 * 16 + 8] = 1.0;
        let b = blur(&v, 16, 1.5);
        let total: f32 = b.iter().sum();
        assert!((total - 1.0).abs() < 1e-3, "{total}");
        assert!(b[8 * 16 + 8] < 1.0 && b[8 * 16 + 9] > 0.0);
        assert_eq!(blur(&v, 16, 0.0), v);
        assert_eq!(blur(&v, 16, f32::NAN), v);
    }
}
