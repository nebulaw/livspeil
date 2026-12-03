// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Pixels copied out of a client's shared memory: checked, cropped to the
//! window geometry and turned into RGBA.

/// The longest side of a buffer the server accepts, in pixels.
pub const MAX_SIDE: i32 = 8192;

/// A window's picture: `width` by `height` pixels, rows packed, each pixel
/// R, G, B, A in gamma-encoded sRGB with premultiplied alpha (what
/// `wl_shm`'s ARGB8888 holds, in another byte order).
#[derive(Clone, PartialEq, Eq)]
pub struct Picture {
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// `width * height * 4` bytes.
    pub pixels: Vec<u8>,
}

impl std::fmt::Debug for Picture {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Picture")
            .field("width", &self.width)
            .field("height", &self.height)
            .finish_non_exhaustive()
    }
}

/// The pixel formats the server takes (the two every server must).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Format {
    /// B, G, R, A in memory.
    Argb8888,
    /// B, G, R and an unused byte: opaque.
    Xrgb8888,
}

/// A buffer as its client described it, checked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Layout {
    pub(crate) offset: u64,
    pub(crate) width: i32,
    pub(crate) height: i32,
    pub(crate) stride: i32,
    pub(crate) format: Format,
}

/// What is wrong with a buffer a client describes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BadBuffer {
    /// Not above zero, or a side longer than [`MAX_SIDE`].
    Size,
    /// Rows shorter than the width, or absurdly long.
    Stride,
    /// It does not fit in its pool.
    Bounds,
}

impl Layout {
    /// Check a buffer of `pool` bytes at `offset`.
    pub(crate) fn check(
        pool: u64,
        offset: i32,
        width: i32,
        height: i32,
        stride: i32,
        format: Format,
    ) -> Result<Layout, BadBuffer> {
        if width <= 0 || height <= 0 || width > MAX_SIDE || height > MAX_SIDE {
            return Err(BadBuffer::Size);
        }
        if stride < width * 4 || stride > MAX_SIDE * 4 * 2 {
            return Err(BadBuffer::Stride);
        }
        let offset = u64::try_from(offset).map_err(|_| BadBuffer::Bounds)?;
        // Within u64: every factor is below 2^31.
        let end = offset + u64::from(stride.unsigned_abs()) * u64::from(height.unsigned_abs());
        if end > pool {
            return Err(BadBuffer::Bounds);
        }
        Ok(Layout {
            offset,
            width,
            height,
            stride,
            format,
        })
    }

    /// Where the rows of `crop` are in the pool: the first byte and the
    /// length to read.
    pub(crate) fn span(&self, crop: Crop) -> (u64, usize) {
        let stride = self.stride.unsigned_abs() as usize;
        let start = self.offset + (crop.y as u64) * stride as u64;
        let len = (crop.height as usize - 1) * stride + (crop.x as usize + crop.width as usize) * 4;
        (start, len)
    }

    /// The picture of `crop`, from `bytes` read at [`Layout::span`].
    /// `None` when `bytes` is too short.
    pub(crate) fn picture(&self, crop: Crop, bytes: &[u8]) -> Option<Picture> {
        let stride = self.stride.unsigned_abs() as usize;
        let (w, h) = (crop.width as usize, crop.height as usize);
        let mut pixels = Vec::with_capacity(w * h * 4);
        for row in 0..h {
            let start = row * stride + crop.x as usize * 4;
            let src = bytes.get(start..start + w * 4)?;
            for px in src.as_chunks::<4>().0 {
                let a = match self.format {
                    Format::Argb8888 => px[3],
                    Format::Xrgb8888 => 255,
                };
                pixels.extend_from_slice(&[px[2], px[1], px[0], a]);
            }
        }
        Some(Picture {
            width: crop.width,
            height: crop.height,
            pixels,
        })
    }

    /// The part of the buffer to show: the window geometry (in buffer
    /// pixels) inside the buffer, or the whole buffer without one. `None`
    /// when they do not meet.
    pub(crate) fn crop(&self, geometry: Option<(i32, i32, i32, i32)>) -> Option<Crop> {
        let (x, y, w, h) = geometry.unwrap_or((0, 0, self.width, self.height));
        let x0 = x.clamp(0, self.width);
        let y0 = y.clamp(0, self.height);
        let x1 = x.saturating_add(w).clamp(0, self.width);
        let y1 = y.saturating_add(h).clamp(0, self.height);
        (x1 > x0 && y1 > y0).then(|| Crop {
            x: x0.unsigned_abs(),
            y: y0.unsigned_abs(),
            width: (x1 - x0).unsigned_abs(),
            height: (y1 - y0).unsigned_abs(),
        })
    }
}

/// A rectangle inside a buffer, in pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Crop {
    pub(crate) x: u32,
    pub(crate) y: u32,
    pub(crate) width: u32,
    pub(crate) height: u32,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn buffers_are_checked_against_their_pool() {
        let ok = Layout::check(400, 0, 10, 10, 40, Format::Argb8888);
        assert!(ok.is_ok());
        assert_eq!(
            Layout::check(400, 0, 10, 10, 39, Format::Argb8888),
            Err(BadBuffer::Stride)
        );
        assert_eq!(
            Layout::check(400, 4, 10, 10, 40, Format::Argb8888),
            Err(BadBuffer::Bounds)
        );
        assert_eq!(
            Layout::check(400, -4, 10, 1, 40, Format::Argb8888),
            Err(BadBuffer::Bounds)
        );
        assert_eq!(
            Layout::check(
                1 << 40,
                0,
                MAX_SIDE + 1,
                1,
                (MAX_SIDE + 1) * 4,
                Format::Argb8888
            ),
            Err(BadBuffer::Size)
        );
        assert_eq!(
            Layout::check(400, 0, 0, 10, 40, Format::Argb8888),
            Err(BadBuffer::Size)
        );
        assert_eq!(
            Layout::check(i64::MAX as u64, 0, 1, 1, i32::MAX, Format::Argb8888),
            Err(BadBuffer::Stride)
        );
    }

    #[test]
    fn pixels_become_rgba_cropped_to_the_geometry() {
        // 3 by 2, stride 16 (4 bytes of padding per row).
        let layout = Layout::check(32, 0, 3, 2, 16, Format::Xrgb8888).expect("valid");
        let mut bytes = [0u8; 32];
        for (i, b) in bytes.iter_mut().enumerate() {
            *b = u8::try_from(i).expect("small");
        }
        let crop = layout.crop(Some((1, 1, 5, 5))).expect("meets");
        assert_eq!(
            crop,
            Crop {
                x: 1,
                y: 1,
                width: 2,
                height: 1
            }
        );
        let (start, len) = layout.span(crop);
        assert_eq!((start, len), (16, 12));
        let picture = layout
            .picture(crop, &bytes[start as usize..start as usize + len])
            .expect("enough bytes");
        // Pixel (1, 1) is bytes 20..24 = B 20, G 21, R 22; X becomes 255.
        assert_eq!(picture.pixels, vec![22, 21, 20, 255, 26, 25, 24, 255]);
        assert!(layout.crop(Some((5, 5, 2, 2))).is_none());
        assert!(layout.picture(crop, &bytes[..4]).is_none());
    }
}
