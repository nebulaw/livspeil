// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: MPL-2.0

//! [`ImageData`]: pixels an element shows ([`image`](crate::image())).

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

/// Decoded pixels: 8-bit RGBA, gamma-encoded sRGB, premultiplied alpha.
/// Cheap to clone, and made on any thread. Two are equal when one is a
/// clone of the other.
#[derive(Clone)]
pub struct ImageData {
    id: u64,
    width: u32,
    height: u32,
    rgba: Arc<[u8]>,
}

impl ImageData {
    /// An image of `width * height` pixels, rows top to bottom; `None` when
    /// it is empty or `rgba` does not hold four bytes for each.
    #[must_use]
    pub fn new(width: u32, height: u32, rgba: impl Into<Arc<[u8]>>) -> Option<ImageData> {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let rgba = rgba.into();
        let bytes = (width as usize)
            .checked_mul(height as usize)?
            .checked_mul(4)?;
        (bytes > 0 && rgba.len() == bytes).then(|| ImageData {
            id: NEXT.fetch_add(1, Ordering::Relaxed),
            width,
            height,
            rgba,
        })
    }

    /// Names the pixels: the same for clones, never for another image.
    #[must_use]
    pub fn id(&self) -> u64 {
        self.id
    }

    /// Width in pixels.
    #[must_use]
    pub fn width(&self) -> u32 {
        self.width
    }

    /// Height in pixels.
    #[must_use]
    pub fn height(&self) -> u32 {
        self.height
    }

    /// The pixels, four bytes each.
    #[must_use]
    pub fn rgba(&self) -> &Arc<[u8]> {
        &self.rgba
    }
}

impl PartialEq for ImageData {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
    }
}

impl Eq for ImageData {}

impl std::fmt::Debug for ImageData {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "ImageData({}x{})", self.width, self.height)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_bytes_must_fit_the_size() {
        assert!(ImageData::new(2, 1, vec![0; 8]).is_some());
        assert!(ImageData::new(2, 1, vec![0; 7]).is_none());
        assert!(ImageData::new(0, 1, vec![]).is_none());
        assert!(ImageData::new(u32::MAX, u32::MAX, vec![0; 4]).is_none());
    }

    #[test]
    fn only_clones_are_equal() {
        let a = ImageData::new(1, 1, vec![0; 4]).unwrap();
        assert_eq!(a, a.clone());
        assert_ne!(a, ImageData::new(1, 1, vec![0; 4]).unwrap());
    }
}
