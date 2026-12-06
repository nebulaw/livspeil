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
    /// The source rectangle in the client's buffer, in buffer pixels.
    /// Shared-memory pictures are already cropped by Floor; Live uses this
    /// field for retained DMA-BUF imports and ignores it for pictures.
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
        let mut ids = HashSet::with_capacity(self.parts.len());
        for part in &self.parts {
            if part.id.0 == 0 {
                return Err(InvalidSurfaceFrame::ZeroPartId);
            }
            if !ids.insert(part.id) {
                return Err(InvalidSurfaceFrame::DuplicatePart);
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

    /// Whether this is eligible for the single-surface compatibility path.
    #[must_use]
    pub fn is_root_only(&self) -> bool {
        self.parts.len() == 1 && self.parts[0].id == self.root && self.parts[0].offset == (0, 0)
    }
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
                        plane: None,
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
                },
                InvalidSurfaceFrame::ZeroGeneration,
            ),
            (
                SurfaceFrame {
                    generation: 1,
                    root: SurfacePartId(0),
                    parts: vec![part(0, (0, 0))],
                },
                InvalidSurfaceFrame::ZeroPartId,
            ),
            (
                SurfaceFrame {
                    generation: 1,
                    root: SurfacePartId(1),
                    parts: vec![],
                },
                InvalidSurfaceFrame::Empty,
            ),
            (
                SurfaceFrame {
                    generation: 1,
                    root: SurfacePartId(1),
                    parts: vec![part(1, (1, 0))],
                },
                InvalidSurfaceFrame::RootNotAtOrigin,
            ),
            (
                SurfaceFrame {
                    generation: 1,
                    root: SurfacePartId(9),
                    parts: vec![part(1, (0, 0))],
                },
                InvalidSurfaceFrame::MissingRoot,
            ),
            (
                SurfaceFrame {
                    generation: 1,
                    root: SurfacePartId(1),
                    parts: vec![part(1, (0, 0)), part(1, (2, 2))],
                },
                InvalidSurfaceFrame::DuplicatePart,
            ),
        ];
        for (frame, expected) in cases {
            assert_eq!(frame.validate(), Err(expected));
        }
    }
}
