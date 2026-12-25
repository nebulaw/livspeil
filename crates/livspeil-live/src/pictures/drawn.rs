// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! What a window is drawn from: one record of the source, the part of it that is
//! the window's, and the layout it answers. They change together, or not at all.

use super::*;

/// A texture of Live's.
#[derive(Clone)]
pub(super) struct Texture {
    pub(super) view: wgpu::TextureView,
    pub(super) size: (u32, u32),
    pub(super) opaque: bool,
    pub(super) texture: wgpu::Texture,
}

/// Where a window's pixels are.
#[derive(Clone)]
pub(super) enum Source {
    /// In the client's GPU buffer of this id, held from it while it shows.
    Buffer(u64),
    /// In the window's own texture, converted from the client's GPU buffer,
    /// whole (video: the renderer draws no NV12).
    Converted(Texture),
    /// In the texture of the window's only part ([`KeptPart`]), whole: nothing
    /// may be drawn into it as the window's.
    Part(Texture),
    /// In the window's own texture, composed from its parts as they are shown.
    Composed(Texture),
}

impl Source {
    /// The window's own texture, which its next picture may be drawn into.
    pub(super) fn own(&self) -> Option<&Texture> {
        match self {
            Source::Converted(texture) | Source::Composed(texture) => Some(texture),
            Source::Buffer(_) | Source::Part(_) => None,
        }
    }
}

/// What a window is drawn from.
#[derive(Clone)]
pub(super) struct Drawn {
    pub(super) source: Source,
    /// The source's pixels.
    pub(super) size: (u32, u32),
    /// The part of them that is the window's.
    pub(super) crop: Area,
    /// The Floor's layout this answers. The Floor may publish a newer one before
    /// its content is here, and then this is not drawn: it would be stretched
    /// into the new size, or be another part.
    pub(super) layout: SurfaceLayout,
}

impl Drawn {
    /// A client's whole content, `size` pixels in `source`, shown as `layout`
    /// says.
    pub(super) fn content(source: Source, size: (u32, u32), layout: SurfaceLayout) -> Self {
        Self {
            source,
            size,
            crop: Shown::new(size, layout).crop,
            layout,
        }
    }

    /// Show the same content as `layout` says: whether it could. A composed
    /// picture holds only what was shown of its parts; a part's texture is shown
    /// with its part, and one Live no longer keeps may be older than `layout`; a
    /// layout that shows nothing of the content changes nothing.
    pub(super) fn show_as(&mut self, layout: SurfaceLayout) -> bool {
        let is_content = matches!(self.source, Source::Buffer(_) | Source::Converted(_));
        let can = is_content && crop_is_within(layout.crop, self.size);
        if can {
            (self.crop, self.layout) = (layout.crop, layout);
        }
        can
    }

    /// The GPU buffer drawn from, if all of it is shown: what a screen can show
    /// as it is.
    pub(super) fn whole_buffer(&self) -> Option<u64> {
        match self.source {
            Source::Buffer(id) if self.part().is_none() => Some(id),
            _ => None,
        }
    }

    /// The part of the source to draw, if that is not all of it.
    pub(super) fn part(&self) -> Option<TexturePart> {
        let Area {
            x,
            y,
            width,
            height,
        } = self.crop;
        (self.crop != Area::whole(self.size.0, self.size.1)).then_some(TexturePart {
            x,
            y,
            width,
            height,
        })
    }
}

impl KeptPart {
    /// A window that is this part alone, as `layout` says.
    pub(super) fn drawn(self, layout: SurfaceLayout) -> Drawn {
        Drawn {
            size: self.texture.size,
            crop: self.shown.crop,
            source: Source::Part(self.texture),
            layout,
        }
    }
}
