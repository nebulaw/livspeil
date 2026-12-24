// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: MPL-2.0

//! Pixels in memory: render output, and images to draw.

use std::sync::Arc;

/// An 8-bit RGBA image, gamma-encoded sRGB, premultiplied alpha (identical
/// to straight alpha wherever the image is opaque), rows top to bottom.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RgbaImage {
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// `width * height * 4` bytes.
    pub data: Vec<u8>,
}

impl RgbaImage {
    /// A transparent image.
    pub fn new(width: u32, height: u32) -> RgbaImage {
        RgbaImage {
            width,
            height,
            data: vec![0; width as usize * height as usize * 4],
        }
    }

    /// The pixel at `(x, y)`, or `None` outside the image.
    pub fn pixel(&self, x: u32, y: u32) -> Option<[u8; 4]> {
        if x >= self.width || y >= self.height {
            return None;
        }
        let i = (y as usize * self.width as usize + x as usize) * 4;
        let p = self.data.get(i..i + 4)?;
        Some([p[0], p[1], p[2], p[3]])
    }
}

/// The most texels an [`ImagePixels`] has along one side: what every device
/// the UI runs on can hold in one texture.
pub const MAX_IMAGE_SIZE: u32 = 2048;

/// The pixels of an [`Image`](crate::Image), shared, not copied: `width *
/// height` RGBA texels as [`RgbaImage`] holds them. Two with the same `id`
/// are the same pixels; a renderer uploads an id once while frames show it.
#[derive(Clone)]
pub struct ImagePixels {
    /// Names the pixels.
    pub id: u64,
    /// Width in texels.
    pub width: u32,
    /// Height in texels.
    pub height: u32,
    /// `width * height * 4` bytes, premultiplied, rows top to bottom.
    pub data: Arc<[u8]>,
}

impl PartialEq for ImagePixels {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
    }
}

impl std::fmt::Debug for ImagePixels {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ImagePixels")
            .field("id", &self.id)
            .field("width", &self.width)
            .field("height", &self.height)
            .finish_non_exhaustive()
    }
}

impl ImagePixels {
    /// Whether the size is one a texture can have and the data fits it.
    pub(crate) fn validate(&self) -> Result<(), &'static str> {
        let side = 1..=MAX_IMAGE_SIZE;
        if !side.contains(&self.width) || !side.contains(&self.height) {
            return Err("the image is empty or too large");
        }
        if self.data.len() != self.width as usize * self.height as usize * 4 {
            return Err("the image's data does not fit its size");
        }
        Ok(())
    }

    /// The color at `uv` (0 to 1 across the image), filtered as the GPU's
    /// linear, edge-clamped sampler does.
    pub(crate) fn sample(&self, uv: [f32; 2]) -> [f32; 4] {
        let x = uv[0] * self.width as f32 - 0.5;
        let y = uv[1] * self.height as f32 - 0.5;
        let (fx, fy) = (x - x.floor(), y - y.floor());
        let texel = |dx: f32, dy: f32| {
            let at = |v: f32, side: u32| v.clamp(0.0, (side - 1) as f32) as usize;
            let i = (at(y.floor() + dy, self.height) * self.width as usize
                + at(x.floor() + dx, self.width))
                * 4;
            [0, 1, 2, 3].map(|c| f32::from(self.data[i + c]) / 255.0)
        };
        let (a, b, c, d) = (
            texel(0.0, 0.0),
            texel(1.0, 0.0),
            texel(0.0, 1.0),
            texel(1.0, 1.0),
        );
        [0, 1, 2, 3].map(|i| {
            let top = a[i] + (b[i] - a[i]) * fx;
            let bottom = c[i] + (d[i] - c[i]) * fx;
            top + (bottom - top) * fy
        })
    }
}
