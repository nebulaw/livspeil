// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Checked layer-shell arrangement primitives.
//!
//! Smithay's [`LayerMap`](smithay::desktop::LayerMap) is a useful reference
//! implementation for a compositor that owns the scene graph. Floor has a
//! different boundary: it owns protocol objects and sends detached frames to
//! Live. This module keeps the layer-shell geometry policy independent from
//! both the Wayland dispatch code and Live's renderer, while retaining the
//! protocol's work-area and exclusive-zone semantics.
//!
//! The inputs are client-controlled. All arithmetic is performed in `i64`,
//! dimensions are checked before conversion back to Smithay geometry, and an
//! excessive exclusive zone consumes the remaining work area instead of
//! producing a negative rectangle.

use smithay::{
    utils::{Logical, Rectangle, Size},
    wayland::shell::wlr_layer::{Anchor, ExclusiveZone, Margins},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LayerGeometryError {
    InvalidOutput,
    InvalidRequestedSize,
    NoSpace,
    Overflow,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Rect64 {
    x: i64,
    y: i64,
    width: i64,
    height: i64,
}

impl Rect64 {
    fn from_size(size: Size<i32, Logical>) -> Result<Self, LayerGeometryError> {
        if size.w <= 0 || size.h <= 0 {
            return Err(LayerGeometryError::InvalidOutput);
        }
        Ok(Self {
            x: 0,
            y: 0,
            width: i64::from(size.w),
            height: i64::from(size.h),
        })
    }

    fn to_rectangle(self) -> Result<Rectangle<i32, Logical>, LayerGeometryError> {
        if self.width <= 0 || self.height <= 0 {
            return Err(LayerGeometryError::NoSpace);
        }
        let x = i32::try_from(self.x).map_err(|_| LayerGeometryError::Overflow)?;
        let y = i32::try_from(self.y).map_err(|_| LayerGeometryError::Overflow)?;
        let width = i32::try_from(self.width).map_err(|_| LayerGeometryError::Overflow)?;
        let height = i32::try_from(self.height).map_err(|_| LayerGeometryError::Overflow)?;
        Ok(Rectangle::new((x, y).into(), (width, height).into()))
    }

    #[cfg(test)]
    fn to_area(self) -> Result<Rectangle<i32, Logical>, LayerGeometryError> {
        if self.width < 0 || self.height < 0 {
            return Err(LayerGeometryError::NoSpace);
        }
        let x = i32::try_from(self.x).map_err(|_| LayerGeometryError::Overflow)?;
        let y = i32::try_from(self.y).map_err(|_| LayerGeometryError::Overflow)?;
        let width = i32::try_from(self.width).map_err(|_| LayerGeometryError::Overflow)?;
        let height = i32::try_from(self.height).map_err(|_| LayerGeometryError::Overflow)?;
        Ok(Rectangle::new((x, y).into(), (width, height).into()))
    }

    fn with_anchored_margins(self, anchor: Anchor, margins: Margins) -> Self {
        let mut result = self;
        if anchor.contains(Anchor::LEFT) {
            result.width = result.width.saturating_sub(i64::from(margins.left));
        }
        if anchor.contains(Anchor::RIGHT) {
            result.width = result.width.saturating_sub(i64::from(margins.right));
        }
        if anchor.contains(Anchor::TOP) {
            result.height = result.height.saturating_sub(i64::from(margins.top));
        }
        if anchor.contains(Anchor::BOTTOM) {
            result.height = result.height.saturating_sub(i64::from(margins.bottom));
        }
        result
    }

    fn consume_from_start(&mut self, horizontal: bool, amount: i64) {
        let amount = amount.max(0);
        if horizontal {
            let consumed = amount.min(self.width);
            self.x = self.x.saturating_add(consumed);
            self.width -= consumed;
        } else {
            let consumed = amount.min(self.height);
            self.y = self.y.saturating_add(consumed);
            self.height -= consumed;
        }
    }

    fn consume_from_end(&mut self, horizontal: bool, amount: i64) {
        let amount = amount.max(0);
        if horizontal {
            self.width = self.width.saturating_sub(amount);
        } else {
            self.height = self.height.saturating_sub(amount);
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct LayerGeometry {
    pub(crate) rect: Rectangle<i32, Logical>,
    /// The work area used for this layer before its own exclusive zone was
    /// applied. This is useful to the protocol boundary for diagnostics and
    /// for future output-transaction tests.
    pub(crate) source: Rectangle<i32, Logical>,
}

/// The ordered work area used while arranging one output's layer surfaces.
///
/// Layers are arranged in protocol order. A positive exclusive zone updates
/// this state for subsequent surfaces, while a neutral or `-1` zone does not
/// reserve space. This mirrors the protocol's distinction between panels,
/// notifications, and surfaces that deliberately extend under panels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct LayerArrangement {
    output: Rect64,
    zone: Rect64,
}

impl LayerArrangement {
    pub(crate) fn new(output: Size<i32, Logical>) -> Result<Self, LayerGeometryError> {
        let output = Rect64::from_size(output)?;
        Ok(Self {
            output,
            zone: output,
        })
    }

    #[cfg(test)]
    pub(crate) fn zone(&self) -> Result<Rectangle<i32, Logical>, LayerGeometryError> {
        self.zone.to_area()
    }

    pub(crate) fn arrange(
        &mut self,
        requested: Size<i32, Logical>,
        anchor: Anchor,
        margins: Margins,
        exclusive_zone: ExclusiveZone,
    ) -> Result<LayerGeometry, LayerGeometryError> {
        if requested.w < 0 || requested.h < 0 {
            return Err(LayerGeometryError::InvalidRequestedSize);
        }

        let mut source = match exclusive_zone {
            ExclusiveZone::DontCare => self.output,
            ExclusiveZone::Exclusive(_) | ExclusiveZone::Neutral => self.zone,
        }
        .with_anchored_margins(anchor, margins);

        if source.width <= 0 || source.height <= 0 {
            return Err(LayerGeometryError::NoSpace);
        }

        let width = if anchor.anchored_horizontally() {
            source.width
        } else if requested.w == 0 {
            source.width / 2
        } else {
            i64::from(requested.w).min(source.width)
        };
        let height = if anchor.anchored_vertically() {
            source.height
        } else if requested.h == 0 {
            source.height / 2
        } else {
            i64::from(requested.h).min(source.height)
        };
        if width <= 0 || height <= 0 {
            return Err(LayerGeometryError::NoSpace);
        }

        let x = if anchor.contains(Anchor::LEFT) {
            source.x.saturating_add(i64::from(margins.left))
        } else if anchor.contains(Anchor::RIGHT) {
            source
                .x
                .saturating_add(source.width)
                .saturating_sub(width)
                .saturating_sub(i64::from(margins.right))
        } else {
            source.x.saturating_add((source.width - width) / 2)
        };
        let y = if anchor.contains(Anchor::TOP) {
            source.y.saturating_add(i64::from(margins.top))
        } else if anchor.contains(Anchor::BOTTOM) {
            source
                .y
                .saturating_add(source.height)
                .saturating_sub(height)
                .saturating_sub(i64::from(margins.bottom))
        } else {
            source.y.saturating_add((source.height - height) / 2)
        };

        let geometry = LayerGeometry {
            rect: Rect64 {
                x,
                y,
                width,
                height,
            }
            .to_rectangle()?,
            source: {
                source.x = source.x.clamp(i64::from(i32::MIN), i64::from(i32::MAX));
                source.y = source.y.clamp(i64::from(i32::MIN), i64::from(i32::MAX));
                source.width = source.width.min(i64::from(i32::MAX));
                source.height = source.height.min(i64::from(i32::MAX));
                source.to_rectangle()?
            },
        };

        if let ExclusiveZone::Exclusive(amount) = exclusive_zone {
            self.reserve(anchor, margins, i64::from(amount));
        }

        Ok(geometry)
    }

    fn reserve(&mut self, anchor: Anchor, margins: Margins, amount: i64) {
        // These are the only positive-anchor shapes for which the protocol
        // gives an exclusive zone meaning. Invalid shapes are neutral.
        match anchor.bits() {
            bits if bits == Anchor::TOP.bits()
                || bits == (Anchor::TOP | Anchor::LEFT | Anchor::RIGHT).bits() =>
            {
                self.zone
                    .consume_from_start(false, amount.saturating_add(i64::from(margins.top)));
            }
            bits if bits == Anchor::BOTTOM.bits()
                || bits == (Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT).bits() =>
            {
                self.zone
                    .consume_from_end(false, amount.saturating_add(i64::from(margins.bottom)));
            }
            bits if bits == Anchor::LEFT.bits()
                || bits == (Anchor::LEFT | Anchor::TOP | Anchor::BOTTOM).bits() =>
            {
                self.zone
                    .consume_from_start(true, amount.saturating_add(i64::from(margins.left)));
            }
            bits if bits == Anchor::RIGHT.bits()
                || bits == (Anchor::RIGHT | Anchor::TOP | Anchor::BOTTOM).bits() =>
            {
                self.zone
                    .consume_from_end(true, amount.saturating_add(i64::from(margins.right)));
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn margins(top: i32, right: i32, bottom: i32, left: i32) -> Margins {
        Margins {
            top,
            right,
            bottom,
            left,
        }
    }

    #[test]
    fn anchored_zero_dimensions_fill_the_opposite_edges() {
        let mut arrangement = LayerArrangement::new((1920, 1080).into()).unwrap();
        let result = arrangement
            .arrange(
                (0, 48).into(),
                Anchor::TOP | Anchor::LEFT | Anchor::RIGHT,
                margins(12, 20, 0, 16),
                ExclusiveZone::Exclusive(48),
            )
            .unwrap();

        assert_eq!(
            result.rect,
            Rectangle::new((16, 12).into(), (1884, 48).into())
        );
        assert_eq!(
            arrangement.zone().unwrap(),
            Rectangle::new((0, 60).into(), (1920, 1020).into())
        );
    }

    #[test]
    fn unanchored_zero_dimensions_get_a_bounded_default_size() {
        let mut arrangement = LayerArrangement::new((800, 600).into()).unwrap();
        let result = arrangement
            .arrange(
                (0, 0).into(),
                Anchor::empty(),
                Margins::default(),
                ExclusiveZone::Neutral,
            )
            .unwrap();

        assert_eq!(
            result.rect,
            Rectangle::new((200, 150).into(), (400, 300).into())
        );
    }

    #[test]
    fn exclusive_zones_stack_and_dont_collapse_into_negative_geometry() {
        let mut arrangement = LayerArrangement::new((100, 80).into()).unwrap();
        arrangement
            .arrange(
                (100, 10).into(),
                Anchor::TOP | Anchor::LEFT | Anchor::RIGHT,
                Margins::default(),
                ExclusiveZone::Exclusive(60),
            )
            .unwrap();
        arrangement
            .arrange(
                (100, 10).into(),
                Anchor::TOP | Anchor::LEFT | Anchor::RIGHT,
                margins(5, 0, 0, 0),
                ExclusiveZone::Exclusive(40),
            )
            .unwrap();

        assert_eq!(
            arrangement.zone().unwrap(),
            Rectangle::new((0, 80).into(), (100, 0).into())
        );
    }

    #[test]
    fn exclusive_zone_is_neutral_for_corner_anchor() {
        let mut arrangement = LayerArrangement::new((800, 600).into()).unwrap();
        arrangement
            .arrange(
                (100, 100).into(),
                Anchor::TOP | Anchor::LEFT,
                Margins::default(),
                ExclusiveZone::Exclusive(200),
            )
            .unwrap();

        assert_eq!(
            arrangement.zone().unwrap(),
            Rectangle::from_size((800, 600).into())
        );
    }

    #[test]
    fn malformed_dimensions_fail_closed() {
        assert_eq!(
            LayerArrangement::new((0, 600).into()).unwrap_err(),
            LayerGeometryError::InvalidOutput
        );

        let mut arrangement = LayerArrangement::new((800, 600).into()).unwrap();
        let mut invalid_size = Size::new(1, 10);
        invalid_size.w = -1;
        assert_eq!(
            arrangement
                .arrange(
                    invalid_size,
                    Anchor::TOP,
                    Margins::default(),
                    ExclusiveZone::Neutral,
                )
                .unwrap_err(),
            LayerGeometryError::InvalidRequestedSize
        );
    }

    #[test]
    fn large_client_margins_do_not_overflow() {
        let mut arrangement = LayerArrangement::new((800, 600).into()).unwrap();
        assert_eq!(
            arrangement
                .arrange(
                    (40, 40).into(),
                    Anchor::TOP | Anchor::LEFT,
                    margins(i32::MAX, 0, 0, i32::MAX),
                    ExclusiveZone::Neutral,
                )
                .unwrap_err(),
            LayerGeometryError::NoSpace
        );
    }
}
