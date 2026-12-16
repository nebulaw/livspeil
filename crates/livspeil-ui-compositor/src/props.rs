// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: MPL-2.0

//! The closed set of animatable properties, their values and bounds.

use livspeil_ui_layout::{Rect, Vec2};
use livspeil_ui_theme::PropertyKind;

use crate::{ApplyError, MAX_COORD, MAX_RADIUS, MAX_SCALE};

/// The closed set of properties the retained scene can animate.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PropKind {
    /// Position and size in the parent's logical coordinate space.
    Frame,
    /// Translation applied after the frame.
    Translate,
    /// X/Y scale.
    Scale,
    /// Opacity in `0..=1`.
    Opacity,
    /// Additional dim amount in `0..=1`.
    Dim,
    /// Uniform corner radius in logical pixels.
    Radius,
    /// Clip rectangle in the parent's logical coordinate space.
    Clip,
}

impl PropKind {
    pub(crate) const COUNT: usize = 7;

    const ALL: [Self; Self::COUNT] = [
        Self::Frame,
        Self::Translate,
        Self::Scale,
        Self::Opacity,
        Self::Dim,
        Self::Radius,
        Self::Clip,
    ];

    pub(crate) fn index(self) -> usize {
        match self {
            Self::Frame => 0,
            Self::Translate => 1,
            Self::Scale => 2,
            Self::Opacity => 3,
            Self::Dim => 4,
            Self::Radius => 5,
            Self::Clip => 6,
        }
    }

    /// Every property in stable order.
    #[must_use]
    pub const fn all() -> [Self; Self::COUNT] {
        Self::ALL
    }

    pub(crate) fn property_kind(self) -> PropertyKind {
        match self {
            Self::Opacity | Self::Dim | Self::Radius => PropertyKind::Appearance,
            Self::Frame | Self::Translate | Self::Scale | Self::Clip => PropertyKind::Movement,
        }
    }
}

/// A property value. Its variant is also its property key, which prevents a
/// caller from accidentally setting a frame with a scale value.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Prop {
    /// Position and size.
    Frame(Rect),
    /// Translation.
    Translate(Vec2),
    /// X/Y scale.
    Scale(Vec2),
    /// Opacity, clamped to `0..=1`.
    Opacity(f32),
    /// Dim amount, clamped to `0..=1`.
    Dim(f32),
    /// Corner radius, clamped to a finite non-negative value.
    Radius(f32),
    /// Clip rectangle.
    Clip(Rect),
}

impl Prop {
    /// The property key represented by this value.
    #[must_use]
    pub const fn kind(self) -> PropKind {
        match self {
            Self::Frame(_) => PropKind::Frame,
            Self::Translate(_) => PropKind::Translate,
            Self::Scale(_) => PropKind::Scale,
            Self::Opacity(_) => PropKind::Opacity,
            Self::Dim(_) => PropKind::Dim,
            Self::Radius(_) => PropKind::Radius,
            Self::Clip(_) => PropKind::Clip,
        }
    }

    pub(crate) fn values(self) -> [f32; 4] {
        match self {
            Self::Frame(r) | Self::Clip(r) => [r.x, r.y, r.width, r.height],
            Self::Translate(v) | Self::Scale(v) => [v.x, v.y, 0.0, 0.0],
            Self::Opacity(v) | Self::Dim(v) | Self::Radius(v) => [v, 0.0, 0.0, 0.0],
        }
    }

    pub(crate) fn from_values(kind: PropKind, v: [f32; 4]) -> Self {
        match kind {
            PropKind::Frame => Self::Frame(Rect::new(v[0], v[1], v[2], v[3])),
            PropKind::Translate => Self::Translate(Vec2::new(v[0], v[1])),
            PropKind::Scale => Self::Scale(Vec2::new(v[0], v[1])),
            PropKind::Opacity => Self::Opacity(v[0]),
            PropKind::Dim => Self::Dim(v[0]),
            PropKind::Radius => Self::Radius(v[0]),
            PropKind::Clip => Self::Clip(Rect::new(v[0], v[1], v[2], v[3])),
        }
    }

    pub(crate) fn sanitize(self) -> Result<Self, ApplyError> {
        let values = self.values();
        if values.iter().any(|v| !v.is_finite()) {
            return Err(ApplyError::NonFiniteProperty(self.kind()));
        }
        let clamp_coord = |v: f32| v.clamp(-MAX_COORD, MAX_COORD);
        let out = match self {
            Self::Frame(r) => Self::Frame(Rect::new(
                clamp_coord(r.x),
                clamp_coord(r.y),
                r.width.clamp(0.0, MAX_COORD),
                r.height.clamp(0.0, MAX_COORD),
            )),
            Self::Translate(v) => Self::Translate(Vec2::new(clamp_coord(v.x), clamp_coord(v.y))),
            Self::Scale(v) => Self::Scale(Vec2::new(
                v.x.clamp(0.0, MAX_SCALE),
                v.y.clamp(0.0, MAX_SCALE),
            )),
            Self::Opacity(v) => Self::Opacity(v.clamp(0.0, 1.0)),
            Self::Dim(v) => Self::Dim(v.clamp(0.0, 1.0)),
            Self::Radius(v) => Self::Radius(v.clamp(0.0, MAX_RADIUS)),
            Self::Clip(r) => Self::Clip(Rect::new(
                clamp_coord(r.x),
                clamp_coord(r.y),
                r.width.clamp(0.0, MAX_COORD),
                r.height.clamp(0.0, MAX_COORD),
            )),
        };
        Ok(out)
    }
}

/// Four-component velocity. Only the components used by the property matter.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Velocity(pub [f32; 4]);

impl Velocity {
    /// Zero velocity.
    pub const ZERO: Self = Self([0.0; 4]);
}

/// The complete model and seen values for one node.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Properties {
    values: [Prop; PropKind::COUNT],
}

impl Properties {
    /// Read a property.
    #[must_use]
    pub fn get(&self, kind: PropKind) -> Prop {
        self.values[kind.index()]
    }

    /// Read every property in the stable [`PropKind::all`] order.
    #[must_use]
    pub const fn all(&self) -> [Prop; PropKind::COUNT] {
        self.values
    }

    pub(crate) fn set(&mut self, prop: Prop) {
        self.values[prop.kind().index()] = prop;
    }
}

impl Default for Properties {
    fn default() -> Self {
        Self {
            values: [
                Prop::Frame(Rect::ZERO),
                Prop::Translate(Vec2::ZERO),
                Prop::Scale(Vec2::new(1.0, 1.0)),
                Prop::Opacity(1.0),
                Prop::Dim(0.0),
                Prop::Radius(0.0),
                Prop::Clip(Rect::ZERO),
            ],
        }
    }
}

pub(crate) fn clamp_values(kind: PropKind, mut values: [f32; 4]) -> [f32; 4] {
    let sanitize = |v: f32, max: f32| {
        if v.is_finite() {
            v.clamp(-max, max)
        } else {
            0.0
        }
    };
    match kind {
        PropKind::Frame | PropKind::Clip => {
            values[0] = sanitize(values[0], MAX_COORD);
            values[1] = sanitize(values[1], MAX_COORD);
            values[2] = if values[2].is_finite() {
                values[2].clamp(0.0, MAX_COORD)
            } else {
                0.0
            };
            values[3] = if values[3].is_finite() {
                values[3].clamp(0.0, MAX_COORD)
            } else {
                0.0
            };
        }
        PropKind::Translate => {
            values[0] = sanitize(values[0], MAX_COORD);
            values[1] = sanitize(values[1], MAX_COORD);
        }
        PropKind::Scale => {
            values[0] = values[0].clamp(0.0, MAX_SCALE);
            values[1] = values[1].clamp(0.0, MAX_SCALE);
        }
        PropKind::Opacity | PropKind::Dim => values[0] = values[0].clamp(0.0, 1.0),
        PropKind::Radius => values[0] = values[0].clamp(0.0, MAX_RADIUS),
    }
    values
}
