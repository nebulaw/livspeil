// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Immutable snapshots of a Wayland surface tree.
//!
//! The Floor owns the protocol objects and constructs these values. Live
//! receives only the detached data needed to render a frame; no Smithay
//! surface or client-owned object crosses the thread boundary.

use std::collections::HashSet;

use super::{Area, GpuBuffer, Picture};

/// A stable identity for one surface in a toplevel's surface tree.
///
/// The identity belongs to the server, not to a Wayland object id. It stays
/// stable while the surface remains in the tree and is not reused for a
/// different surface during a server run.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SurfacePartId(pub u64);

/// The source and destination metadata for one surface part.
///
/// This is carried even when the content is retained. Wayland viewport and
/// buffer-scale state is double-buffered independently of buffer attachment,
/// so a state-only commit may change how an already-owned buffer is shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SurfaceLayout {
    /// The part of the content that is shown, in buffer pixels. The content,
    /// of either kind, is the client's whole buffer, and this is the one place
    /// that says what of it to show (A02).
    pub crop: Area,
    /// The visible size on the desktop, in logical pixels.
    pub logical: (u32, u32),
    /// Whether the source is known to be opaque.
    pub opaque: bool,
}

/// The content of one mapped surface in a [`SurfaceFrame`].
#[derive(Debug)]
pub enum SurfaceContent {
    /// Keep the previously rendered content for this stable surface part.
    ///
    /// The part remains in the complete tree snapshot, but no new client
    /// buffer crosses the boundary and no additional release is owed. The
    /// part's current layout is carried by [`SurfacePart::layout`].
    Keep,
    /// A shared-memory picture, lent until the frame is returned.
    Picture(Picture),
    /// A DMA-BUF commit, held until Live returns the frame.
    Buffer(GpuBuffer),
}

/// One mapped surface and its position relative to the toplevel root.
#[derive(Debug)]
pub struct SurfacePart {
    /// Stable identity of this surface.
    pub id: SurfacePartId,
    /// Top-left of this surface relative to the visible root geometry,
    /// in logical pixels. The root part is always at `(0, 0)`.
    pub offset: (i32, i32),
    /// Current source and destination metadata, including when `content` is
    /// `Keep` and only the surface state changed.
    pub layout: SurfaceLayout,
    /// The newest content selected for this frame.
    pub content: SurfaceContent,
}

/// A complete, ordered snapshot of a toplevel's visible surface tree.
///
/// Parts are in painter order: the root and its descendants are supplied in
/// the order Live must draw them. A frame with one root part is the exact
/// compatibility shape of today's single-surface windows.
#[derive(Debug)]
pub struct SurfaceFrame {
    /// Monotonically increasing generation for this root window.
    pub generation: u64,
    /// The root part. It must be present in `parts` with offset `(0, 0)`;
    /// its position follows actual Wayland stacking order.
    pub root: SurfacePartId,
    /// Visible parts in actual painter order.
    pub parts: Vec<SurfacePart>,
    /// Surfaces with content that are not on the window now: taken off it,
    /// and perhaps put back without being drawn again. Live keeps the content
    /// it has of them, as nobody else has it any more, and drops that of every
    /// part a frame names neither here nor in `parts`. The Floor sends them as
    /// [`SurfaceContent::Keep`]; Live puts content here that a frame it never
    /// drew had brought.
    pub aside: Vec<SurfacePart>,
}

/// Why a surface-frame snapshot is invalid.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InvalidSurfaceFrame {
    /// Generations start at one and must not wrap to zero.
    ZeroGeneration,
    /// Part identities start at one and zero is never server-assigned.
    ZeroPartId,
    /// A frame must contain at least its root part.
    Empty,
    /// The root identity was not included in `parts`.
    MissingRoot,
    /// The root must be at the origin of the visible root geometry.
    RootNotAtOrigin,
    /// Two entries claimed the same surface identity.
    DuplicatePart,
    /// A part's content or source metadata cannot be represented safely.
    InvalidPartContent,
}

impl SurfaceFrame {
    /// Validate invariants that must hold before Live sees a snapshot.
    pub fn validate(&self) -> Result<(), InvalidSurfaceFrame> {
        if self.generation == 0 {
            return Err(InvalidSurfaceFrame::ZeroGeneration);
        }
        if self.parts.is_empty() {
            return Err(InvalidSurfaceFrame::Empty);
        }
        let mut ids = HashSet::with_capacity(self.parts.len() + self.aside.len());
        for part in self.all_parts() {
            if part.id.0 == 0 {
                return Err(InvalidSurfaceFrame::ZeroPartId);
            }
            if !ids.insert(part.id) {
                return Err(InvalidSurfaceFrame::DuplicatePart);
            }
            if !valid_part(part) {
                return Err(InvalidSurfaceFrame::InvalidPartContent);
            }
        }
        let Some(root) = self.parts.iter().find(|part| part.id == self.root) else {
            return Err(InvalidSurfaceFrame::MissingRoot);
        };
        if root.offset != (0, 0) {
            return Err(InvalidSurfaceFrame::RootNotAtOrigin);
        }
        Ok(())
    }

    /// The visible parts, then those set aside.
    pub fn all_parts(&self) -> impl Iterator<Item = &SurfacePart> {
        self.parts.iter().chain(&self.aside)
    }

    /// [`SurfaceFrame::all_parts`], to change.
    pub fn all_parts_mut(&mut self) -> impl Iterator<Item = &mut SurfacePart> {
        self.parts.iter_mut().chain(&mut self.aside)
    }

    /// Whether this is eligible for the single-surface compatibility path.
    #[must_use]
    pub fn is_root_only(&self) -> bool {
        self.parts.len() == 1 && self.parts[0].id == self.root && self.parts[0].offset == (0, 0)
    }

    /// The root part of a root-only frame: a window that is one surface,
    /// shown alone. `None` for a tree.
    #[must_use]
    pub fn alone(&self) -> Option<&SurfacePart> {
        if self.is_root_only() {
            self.parts.first()
        } else {
            None
        }
    }

    /// [`SurfaceFrame::alone`], to change.
    pub fn alone_mut(&mut self) -> Option<&mut SurfacePart> {
        if self.is_root_only() {
            self.parts.first_mut()
        } else {
            None
        }
    }
}

/// Validate detached content before it reaches a renderer. Floor normally
/// constructs these values, but keeping this boundary fail-closed protects
/// Live from an ownership or metadata bug becoming an indexing panic.
fn valid_part(part: &SurfacePart) -> bool {
    match &part.content {
        SurfaceContent::Keep => true,
        SurfaceContent::Picture(picture) => {
            let Some(bytes) = picture
                .width
                .checked_mul(picture.height)
                .and_then(|pixels| pixels.checked_mul(4))
                .and_then(|bytes| usize::try_from(bytes).ok())
            else {
                return false;
            };
            bytes == picture.pixels.len()
                && valid_area(picture.changed, (picture.width, picture.height))
                && valid_area(part.layout.crop, (picture.width, picture.height))
                && part.layout.logical.0 != 0
                && part.layout.logical.1 != 0
        }
        SurfaceContent::Buffer(buffer) => {
            buffer.id != 0
                && buffer.commit != 0
                && buffer.size.0 != 0
                && buffer.size.1 != 0
                && buffer.logical.0 != 0
                && buffer.logical.1 != 0
                && valid_area(buffer.crop, buffer.size)
                && valid_area(part.layout.crop, buffer.size)
        }
    }
}

/// Empty damage is valid; a non-empty rectangle must be wholly inside its
/// source image. Subtraction avoids overflow in the untrusted arithmetic.
fn valid_area(area: Area, size: (u32, u32)) -> bool {
    area.is_empty()
        || (area.x <= size.0
            && area.y <= size.1
            && area.width <= size.0.saturating_sub(area.x)
            && area.height <= size.1.saturating_sub(area.y))
}

#[cfg(test)]
mod tests {
    use super::{
        InvalidSurfaceFrame, SurfaceContent, SurfaceFrame, SurfaceLayout, SurfacePart,
        SurfacePartId,
    };
    use crate::server::{Area, GpuBuffer, Picture};

    fn part(id: u64, offset: (i32, i32)) -> SurfacePart {
        SurfacePart {
            id: SurfacePartId(id),
            offset,
            layout: SurfaceLayout {
                crop: Area::whole(4, 4),
                logical: (4, 4),
                opaque: false,
            },
            content: SurfaceContent::Picture(Picture::new(4, 4)),
        }
    }

    #[test]
    fn a_root_only_frame_is_the_compatibility_shape() {
        let frame = SurfaceFrame {
            generation: 1,
            root: SurfacePartId(7),
            parts: vec![part(7, (0, 0))],
            aside: Vec::new(),
        };
        assert!(frame.validate().is_ok());
        assert!(frame.is_root_only());
    }

    #[test]
    fn a_surface_tree_keeps_painter_order_and_offsets() {
        let frame = SurfaceFrame {
            generation: 9,
            root: SurfacePartId(1),
            parts: vec![part(1, (0, 0)), part(3, (-12, 8)), part(2, (40, 20))],
            aside: Vec::new(),
        };
        assert!(frame.validate().is_ok());
        assert_eq!(
            frame
                .parts
                .iter()
                .map(|part| (part.id, part.offset))
                .collect::<Vec<_>>(),
            vec![
                (SurfacePartId(1), (0, 0)),
                (SurfacePartId(3), (-12, 8)),
                (SurfacePartId(2), (40, 20)),
            ]
        );
    }

    #[test]
    fn unchanged_parts_can_stay_in_a_complete_snapshot_without_new_ownership() {
        let frame = SurfaceFrame {
            generation: 2,
            root: SurfacePartId(1),
            parts: vec![
                part(1, (0, 0)),
                SurfacePart {
                    id: SurfacePartId(2),
                    offset: (8, 12),
                    layout: SurfaceLayout {
                        crop: Area::whole(4, 4),
                        logical: (4, 4),
                        opaque: false,
                    },
                    content: SurfaceContent::Keep,
                },
            ],
            aside: Vec::new(),
        };
        assert!(frame.validate().is_ok());
    }

    #[test]
    fn a_mixed_frame_can_retain_unchanged_parts() {
        let frame = SurfaceFrame {
            generation: 3,
            root: SurfacePartId(1),
            parts: vec![
                part(1, (0, 0)),
                SurfacePart {
                    id: SurfacePartId(2),
                    offset: (16, -4),
                    layout: SurfaceLayout {
                        crop: Area::whole(32, 32),
                        logical: (32, 32),
                        opaque: true,
                    },
                    content: SurfaceContent::Buffer(GpuBuffer {
                        id: 8,
                        commit: 2,
                        planes: None,
                        size: (64, 64),
                        crop: Area {
                            x: 0,
                            y: 0,
                            width: 32,
                            height: 32,
                        },
                        logical: (32, 32),
                        opaque: true,
                    }),
                },
                SurfacePart {
                    id: SurfacePartId(3),
                    offset: (0, 40),
                    layout: SurfaceLayout {
                        crop: Area::whole(4, 4),
                        logical: (4, 4),
                        opaque: false,
                    },
                    content: SurfaceContent::Keep,
                },
            ],
            aside: Vec::new(),
        };
        assert!(frame.validate().is_ok());
        assert!(matches!(frame.parts[1].content, SurfaceContent::Buffer(_)));
        assert!(matches!(frame.parts[2].content, SurfaceContent::Keep));
    }

    #[test]
    fn invalid_frames_are_rejected_before_crossing_the_boundary() {
        let cases = [
            (
                SurfaceFrame {
                    generation: 0,
                    root: SurfacePartId(1),
                    parts: vec![part(1, (0, 0))],
                    aside: Vec::new(),
                },
                InvalidSurfaceFrame::ZeroGeneration,
            ),
            (
                SurfaceFrame {
                    generation: 1,
                    root: SurfacePartId(0),
                    parts: vec![part(0, (0, 0))],
                    aside: Vec::new(),
                },
                InvalidSurfaceFrame::ZeroPartId,
            ),
            (
                SurfaceFrame {
                    generation: 1,
                    root: SurfacePartId(1),
                    parts: vec![],
                    aside: Vec::new(),
                },
                InvalidSurfaceFrame::Empty,
            ),
            (
                SurfaceFrame {
                    generation: 1,
                    root: SurfacePartId(1),
                    parts: vec![part(1, (1, 0))],
                    aside: Vec::new(),
                },
                InvalidSurfaceFrame::RootNotAtOrigin,
            ),
            (
                SurfaceFrame {
                    generation: 1,
                    root: SurfacePartId(9),
                    parts: vec![part(1, (0, 0))],
                    aside: Vec::new(),
                },
                InvalidSurfaceFrame::MissingRoot,
            ),
            (
                SurfaceFrame {
                    generation: 1,
                    root: SurfacePartId(1),
                    parts: vec![part(1, (0, 0)), part(1, (2, 2))],
                    aside: Vec::new(),
                },
                InvalidSurfaceFrame::DuplicatePart,
            ),
        ];
        for (frame, expected) in cases {
            assert_eq!(frame.validate(), Err(expected));
        }
    }

    #[test]
    fn malformed_picture_metadata_is_rejected_before_composition() {
        let mut malformed = part(1, (0, 0));
        malformed.layout.crop = Area {
            x: 80,
            y: 40,
            width: 4,
            height: 4,
        };
        let frame = SurfaceFrame {
            generation: 1,
            root: SurfacePartId(1),
            parts: vec![malformed],
            aside: Vec::new(),
        };
        assert_eq!(
            frame.validate(),
            Err(InvalidSurfaceFrame::InvalidPartContent),
            "a crop outside the picture"
        );

        let mut malformed = part(1, (0, 0));
        if let SurfaceContent::Picture(picture) = &mut malformed.content {
            picture.pixels.pop();
        }
        let frame = SurfaceFrame {
            generation: 1,
            root: SurfacePartId(1),
            parts: vec![malformed],
            aside: Vec::new(),
        };
        assert_eq!(
            frame.validate(),
            Err(InvalidSurfaceFrame::InvalidPartContent)
        );

        let mut malformed = part(1, (0, 0));
        if let SurfaceContent::Picture(picture) = &mut malformed.content {
            picture.changed = Area {
                x: picture.width,
                y: 0,
                width: 1,
                height: 1,
            };
        }
        let frame = SurfaceFrame {
            generation: 1,
            root: SurfacePartId(1),
            parts: vec![malformed],
            aside: Vec::new(),
        };
        assert_eq!(
            frame.validate(),
            Err(InvalidSurfaceFrame::InvalidPartContent)
        );
    }

    #[test]
    fn malformed_gpu_crop_and_identity_are_rejected_before_composition() {
        let mut malformed = part(1, (0, 0));
        malformed.content = SurfaceContent::Buffer(GpuBuffer {
            id: 0,
            commit: 1,
            planes: None,
            size: (4, 4),
            crop: Area {
                x: 3,
                y: 3,
                width: 2,
                height: 1,
            },
            logical: (4, 4),
            opaque: false,
        });
        let frame = SurfaceFrame {
            generation: 1,
            root: SurfacePartId(1),
            parts: vec![malformed],
            aside: Vec::new(),
        };
        assert_eq!(
            frame.validate(),
            Err(InvalidSurfaceFrame::InvalidPartContent)
        );
    }
}
