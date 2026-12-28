// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! An icon file as pixels. Any app can install one, so the file, the size
//! it claims and what it refers to are not trusted.

use std::io::Read as _;
use std::path::Path;

use resvg::tiny_skia::{Pixmap, Transform};
use resvg::usvg;

/// The largest icon file read.
const MAX_FILE: u64 = 8 * 1024 * 1024;
/// The largest side of a PNG, checked before its pixels are decoded.
const MAX_SIDE: u32 = 2048;

/// The icon in the file at `path`, fitted into a square of `px` pixels;
/// `None` when it cannot be read or shows nothing.
pub(super) fn decode(path: &Path, px: u32) -> Option<Pixmap> {
    from_bytes(&read(path)?, px)
}

/// The icon in `bytes` (a PNG or an SVG file), fitted into a square of `px`
/// pixels; `None` when it cannot be read or shows nothing.
pub(super) fn from_bytes(bytes: &[u8], px: u32) -> Option<Pixmap> {
    let icon = if bytes.starts_with(b"\x89PNG") {
        fit(&png(bytes)?, px)?
    } else {
        svg(bytes, px)?
    };
    icon.pixels().iter().any(|p| p.alpha() > 0).then_some(icon)
}

fn read(path: &Path) -> Option<Vec<u8>> {
    // Not a pipe or a device, which would never end.
    if !std::fs::metadata(path).ok()?.is_file() {
        return None;
    }
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .ok()?
        .take(MAX_FILE + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    (bytes.len() as u64 <= MAX_FILE).then_some(bytes)
}

fn png(bytes: &[u8]) -> Option<Pixmap> {
    // The header is always first: the signature, a length, `IHDR`, then
    // the width and the height.
    let side = |at: usize| {
        let b = bytes.get(at..at + 4)?;
        Some(u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
    };
    let fits = |side: u32| (1..=MAX_SIDE).contains(&side);
    if !fits(side(16)?) || !fits(side(20)?) {
        return None;
    }
    Pixmap::decode_png(bytes).ok()
}

#[allow(clippy::cast_precision_loss)]
fn svg(bytes: &[u8], px: u32) -> Option<Pixmap> {
    // A drawing may hold pictures, but not name other files.
    let resolvers = usvg::Resolvers {
        image_href: usvg::ImageHrefResolver {
            resolve_string: Box::new(|_, _, _| None),
            ..Default::default()
        },
    };
    let tree = usvg::Tree::from_data(bytes, &usvg::Options::default(), &resolvers).ok()?;
    let (w, h) = (tree.size().width(), tree.size().height());
    let side = px as f32;
    let scale = side / w.max(h);
    let to = Transform::from_scale(scale, scale)
        .post_translate((side - w * scale) / 2.0, (side - h * scale) / 2.0);
    let mut out = Pixmap::new(px, px)?;
    resvg::render(&tree, to, &mut out.as_mut());
    Some(out)
}

/// `source` scaled to fit a square of `px` pixels, centred: each pixel is
/// the mean of the source it covers, so a large picture stays smooth.
#[allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss
)]
fn fit(source: &Pixmap, px: u32) -> Option<Pixmap> {
    let (w, h) = (source.width(), source.height());
    if (w, h) == (px, px) {
        return Some(source.clone());
    }
    let mut out = Pixmap::new(px, px)?;
    // Source pixels per pixel of the result.
    let step = w.max(h) as f32 / px as f32;
    let left = (px as f32 * step - w as f32) / 2.0;
    let top = (px as f32 * step - h as f32) / 2.0;
    let across: Vec<_> = (0..px).map(|x| covered(x, step, left, w)).collect();
    let down: Vec<_> = (0..px).map(|y| covered(y, step, top, h)).collect();
    let (data, area) = (source.data(), step * step);
    for (y, rows) in down.iter().enumerate() {
        for (x, columns) in across.iter().enumerate() {
            let mut sum = [0.0f32; 4];
            for &(row, high) in rows {
                for &(column, wide) in columns {
                    let at = (row * w as usize + column) * 4;
                    for (s, v) in sum.iter_mut().zip(&data[at..at + 4]) {
                        *s += f32::from(*v) * high * wide;
                    }
                }
            }
            let at = (y * px as usize + x) * 4;
            for (o, s) in out.data_mut()[at..at + 4].iter_mut().zip(sum) {
                *o = (s / area).round().clamp(0.0, 255.0) as u8;
            }
        }
    }
    Some(out)
}

/// The source pixels along one axis (of `len`) that pixel `at` covers, with
/// how much of each.
#[allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss
)]
fn covered(at: u32, step: f32, margin: f32, len: u32) -> Vec<(usize, f32)> {
    let from = (at as f32 * step - margin).max(0.0);
    let to = ((at + 1) as f32 * step - margin).min(len as f32);
    if to <= from {
        return Vec::new();
    }
    (from as usize..(to.ceil() as usize).min(len as usize))
        .map(|i| (i, to.min(i as f32 + 1.0) - from.max(i as f32)))
        .filter(|(_, share)| *share > 0.0)
        .collect()
}

#[cfg(test)]
mod tests {
    use resvg::tiny_skia::Color;

    use super::*;

    fn decoded(bytes: &[u8]) -> Option<Pixmap> {
        let file = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(file.path(), bytes).unwrap();
        decode(file.path(), 8)
    }

    fn pixel(icon: &Pixmap, x: usize, y: usize) -> [u8; 4] {
        let at = (y * 8 + x) * 4;
        icon.data()[at..at + 4].try_into().unwrap()
    }

    fn red(w: u32, h: u32) -> Vec<u8> {
        let mut p = Pixmap::new(w, h).unwrap();
        p.fill(Color::from_rgba8(255, 0, 0, 255));
        p.encode_png().unwrap()
    }

    const RED: [u8; 4] = [255, 0, 0, 255];
    const CLEAR: [u8; 4] = [0; 4];

    #[test]
    fn a_picture_fills_the_square_at_any_size() {
        for side in [1, 3, 8, 13, 512] {
            let icon = decoded(&red(side, side)).unwrap();
            for at in [(0, 0), (7, 7), (3, 4)] {
                assert_eq!(pixel(&icon, at.0, at.1), RED, "{side}");
            }
        }
    }

    #[test]
    fn a_wide_icon_keeps_its_shape_in_the_middle() {
        let drawing = br#"<svg xmlns="http://www.w3.org/2000/svg" width="32" height="16"><path fill="red" d="M0 0h32v16H0z"/></svg>"#;
        for icon in [decoded(&red(32, 16)), decoded(drawing)] {
            let icon = icon.unwrap();
            assert_eq!(pixel(&icon, 0, 4), RED);
            assert_eq!(pixel(&icon, 0, 0), CLEAR);
            assert_eq!(pixel(&icon, 7, 7), CLEAR);
        }
    }

    #[test]
    fn what_is_broken_huge_or_blank_is_no_icon() {
        let mut bomb = red(1, 1);
        bomb[16..20].copy_from_slice(&u32::MAX.to_be_bytes());
        let blank = br#"<svg xmlns="http://www.w3.org/2000/svg" width="8" height="8"/>"#;
        let cut = &red(8, 8)[..30];
        for bytes in [&b""[..], b"text", b"\x89PNG", cut, &bomb, blank] {
            assert!(decoded(bytes).is_none());
        }
        assert!(decode(Path::new("/dev/zero"), 8).is_none());
    }

    #[test]
    fn a_drawing_does_not_read_other_files() {
        let other = tempfile::Builder::new().suffix(".png").tempfile().unwrap();
        std::fs::write(other.path(), red(8, 8)).unwrap();
        let drawing = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="8" height="8"><image href="{}" width="8" height="8"/></svg>"#,
            other.path().display()
        );
        assert!(decoded(drawing.as_bytes()).is_none());
    }
}
