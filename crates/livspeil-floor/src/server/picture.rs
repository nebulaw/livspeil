// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Window pictures: a buffer's layout checked, the part of it to show, and
//! the rows a commit changed copied into the window's picture as they are
//! (B, G, R, A in memory, as `wl_shm` holds them: the GPU reads that order
//! itself, nothing is converted).

/// The longest side of a buffer the server accepts, in pixels.
pub const MAX_SIDE: i32 = 8192;

/// A rectangle of a picture, in pixels. Empty when either side is 0.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Area {
    /// Left.
    pub x: u32,
    /// Top.
    pub y: u32,
    /// Width.
    pub width: u32,
    /// Height.
    pub height: u32,
}

impl Area {
    /// Nothing.
    pub const EMPTY: Area = Area {
        x: 0,
        y: 0,
        width: 0,
        height: 0,
    };

    /// All of a `width` by `height` picture.
    #[must_use]
    pub fn whole(width: u32, height: u32) -> Area {
        Area {
            x: 0,
            y: 0,
            width,
            height,
        }
    }

    /// Whether it holds no pixel.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.width == 0 || self.height == 0
    }

    /// The smallest area holding both.
    #[must_use]
    pub fn union(self, other: Area) -> Area {
        if self.is_empty() {
            return other;
        }
        if other.is_empty() {
            return self;
        }
        let x = self.x.min(other.x);
        let y = self.y.min(other.y);
        let right = (self.x + self.width).max(other.x + other.width);
        let bottom = (self.y + self.height).max(other.y + other.height);
        Area {
            x,
            y,
            width: right - x,
            height: bottom - y,
        }
    }

    /// The part of `(x, y, w, h)` (which may stick out on any side) inside
    /// a `width` by `height` picture.
    #[must_use]
    pub(crate) fn clipped(x: i64, y: i64, w: i64, h: i64, width: u32, height: u32) -> Area {
        let x0 = x.clamp(0, i64::from(width));
        let y0 = y.clamp(0, i64::from(height));
        let x1 = x.saturating_add(w).clamp(0, i64::from(width));
        let y1 = y.saturating_add(h).clamp(0, i64::from(height));
        if x1 <= x0 || y1 <= y0 {
            return Area::EMPTY;
        }
        // Within 0..=u32::MAX: clamped to the sides above.
        let u = |v: i64| u32::try_from(v).unwrap_or(0);
        Area {
            x: u(x0),
            y: u(y0),
            width: u(x1 - x0),
            height: u(y1 - y0),
        }
    }
}

/// A window's picture, whole: `width` by `height` pixels, rows packed, each
/// pixel B, G, R, A (gamma-encoded sRGB, premultiplied alpha), or B, G, R
/// and a byte that means nothing when `opaque`.
///
/// One picture per window goes back and forth: the server reads what a
/// commit changed into it and lends it to Live ([`FromFloor::Frame`]);
/// Live uploads the `changed` part and gives it back with
/// the frame it came in ([`ToFloor::SurfaceFrameDone`]).
///
/// [`FromFloor::Frame`]: super::FromFloor::Frame
/// [`ToFloor::SurfaceFrameDone`]: super::ToFloor::SurfaceFrameDone
#[derive(Clone, PartialEq, Eq)]
pub struct Picture {
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// Its size on the desktop, in logical pixels: the pixels over the
    /// scale the client drew at.
    pub logical: (u32, u32),
    /// Its alpha means nothing (an XRGB buffer): draw it opaque.
    pub opaque: bool,
    /// `width * height * 4` bytes.
    pub pixels: Vec<u8>,
    /// What changed since Live last had it.
    pub changed: Area,
    /// Which lending this is: set by the server, given back unchanged.
    pub lend: u64,
}

impl Picture {
    /// A black `width` by `height` picture, all of it changed.
    #[must_use]
    pub fn new(width: u32, height: u32) -> Picture {
        Self::try_new(width, height).expect("picture allocation failed")
    }

    /// A black picture, fallibly allocated for untrusted client dimensions.
    pub(crate) fn try_new(
        width: u32,
        height: u32,
    ) -> Result<Picture, std::collections::TryReserveError> {
        let len = width as usize * height as usize * 4;
        let mut pixels = Vec::new();
        pixels.try_reserve_exact(len)?;
        pixels.resize(len, 0);
        Ok(Picture {
            width,
            height,
            logical: (width, height),
            opaque: false,
            pixels,
            changed: Area::whole(width, height),
            lend: 0,
        })
    }

    /// All of it.
    #[must_use]
    pub fn whole(&self) -> Area {
        Area::whole(self.width, self.height)
    }
}

impl std::fmt::Debug for Picture {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Picture")
            .field("width", &self.width)
            .field("height", &self.height)
            .field("logical", &self.logical)
            .field("opaque", &self.opaque)
            .field("changed", &self.changed)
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

    /// Whether pictures of this buffer are opaque.
    pub(crate) fn opaque(&self) -> bool {
        self.format == Format::Xrgb8888
    }

    /// Where the rows of `area` of `crop` are in the pool: the first byte
    /// and the length to read (from `area`'s first pixel to its last).
    /// `area` must be inside `crop`, and not empty.
    pub(crate) fn span(&self, crop: Crop, area: Area) -> (u64, usize) {
        let stride = self.stride.unsigned_abs() as usize;
        let (x, y) = (crop.x + area.x, crop.y + area.y);
        let start = self.offset + u64::from(y) * stride as u64 + u64::from(x) * 4;
        let len = (area.height as usize - 1) * stride + area.width as usize * 4;
        (start, len)
    }

    /// Whether `area`'s rows lie one after the other in the buffer, as
    /// they do in the picture: whole rows with no padding between.
    pub(crate) fn packed(&self, crop: Crop, area: Area) -> bool {
        crop.x == 0
            && area.x == 0
            && area.width == crop.width
            && i64::from(self.stride) == i64::from(crop.width) * 4
    }

    /// Copy `area` from `bytes` (read at [`Layout::span`]) into `picture`
    /// (which is `crop`'s size). `None` when `bytes` is too short.
    pub(crate) fn copy(&self, area: Area, bytes: &[u8], picture: &mut Picture) -> Option<()> {
        let stride = self.stride.unsigned_abs() as usize;
        let row = area.width as usize * 4;
        let width = picture.width as usize * 4;
        for r in 0..area.height as usize {
            let src = bytes.get(r * stride..r * stride + row)?;
            let at = (area.y as usize + r) * width + area.x as usize * 4;
            picture.pixels.get_mut(at..at + row)?.copy_from_slice(src);
        }
        Some(())
    }
}

/// The part of a `size` buffer to show, in buffer pixels: `wanted` inside
/// it, or all of it. `None` when they do not meet.
pub(crate) fn crop_of(size: (i32, i32), wanted: Option<(i32, i32, i32, i32)>) -> Option<Crop> {
    let (x, y, w, h) = wanted.unwrap_or((0, 0, size.0, size.1));
    let a = Area::clipped(
        x.into(),
        y.into(),
        w.into(),
        h.into(),
        size.0.max(0).unsigned_abs(),
        size.1.max(0).unsigned_abs(),
    );
    (!a.is_empty()).then_some(Crop {
        x: a.x,
        y: a.y,
        width: a.width,
        height: a.height,
    })
}

/// A rectangle inside a buffer, in pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Crop {
    pub(crate) x: u32,
    pub(crate) y: u32,
    pub(crate) width: u32,
    pub(crate) height: u32,
}

impl Crop {
    /// `damage` (buffer pixels) in this crop's pixels, clipped to it.
    pub(crate) fn damage(&self, damage: Area) -> Area {
        Area::clipped(
            i64::from(damage.x) - i64::from(self.x),
            i64::from(damage.y) - i64::from(self.y),
            damage.width.into(),
            damage.height.into(),
            self.width,
            self.height,
        )
    }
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
    fn changed_rows_are_copied_as_they_are_into_the_picture() {
        // 3 by 2, stride 16 (4 bytes of padding per row).
        let layout = Layout::check(32, 0, 3, 2, 16, Format::Xrgb8888).expect("valid");
        assert!(layout.opaque());
        let mut bytes = [0u8; 32];
        for (i, b) in bytes.iter_mut().enumerate() {
            *b = u8::try_from(i).expect("small");
        }
        let crop = crop_of((3, 2), Some((1, 0, 5, 5))).expect("meets");
        assert_eq!(
            crop,
            Crop {
                x: 1,
                y: 0,
                width: 2,
                height: 2
            }
        );
        // Only the second row changed.
        let area = crop.damage(Area {
            x: 0,
            y: 1,
            width: 9,
            height: 1,
        });
        assert_eq!(
            area,
            Area {
                x: 0,
                y: 1,
                width: 2,
                height: 1
            }
        );
        assert!(!layout.packed(crop, area));
        let (start, len) = layout.span(crop, area);
        assert_eq!((start, len), (20, 8));
        let mut picture = Picture::new(2, 2);
        layout
            .copy(
                area,
                &bytes[start as usize..start as usize + len],
                &mut picture,
            )
            .expect("enough bytes");
        // Pixel (1, 1) is bytes 20..24, kept in their order; row 0 is
        // untouched.
        assert_eq!(&picture.pixels[..8], &[0; 8]);
        assert_eq!(&picture.pixels[8..], &[20, 21, 22, 23, 24, 25, 26, 27]);
        assert!(layout.copy(area, &bytes[..4], &mut picture).is_none());
        assert!(crop_of((3, 2), Some((5, 5, 2, 2))).is_none());
    }

    #[test]
    fn a_packed_buffer_is_read_in_one_piece() {
        let layout = Layout::check(64, 0, 4, 4, 16, Format::Argb8888).expect("valid");
        let crop = crop_of((4, 4), None).expect("whole");
        let rows = Area {
            x: 0,
            y: 1,
            width: 4,
            height: 2,
        };
        assert!(layout.packed(crop, rows));
        assert_eq!(layout.span(crop, rows), (16, 32));
        // Part of a row is not.
        assert!(!layout.packed(crop, Area { width: 2, ..rows }));
    }

    #[test]
    fn areas_join_and_clip() {
        let a = Area {
            x: 2,
            y: 2,
            width: 2,
            height: 2,
        };
        let b = Area {
            x: 10,
            y: 0,
            width: 1,
            height: 1,
        };
        assert_eq!(
            a.union(b),
            Area {
                x: 2,
                y: 0,
                width: 9,
                height: 4
            }
        );
        assert_eq!(a.union(Area::EMPTY), a);
        assert_eq!(Area::EMPTY.union(b), b);
        assert_eq!(Area::clipped(-5, -5, 10, 10, 3, 3), Area::whole(3, 3));
        assert!(Area::clipped(5, 0, 2, 2, 3, 3).is_empty());
    }
}
