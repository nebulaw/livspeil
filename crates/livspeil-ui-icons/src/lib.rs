// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: MPL-2.0

//! Livspeil UI icons (UI spec §3, decision D22).
//!
//! - [`IconId`]: the registry of the embedded icons, looked up by name:
//!   Boxicons by style (`basic/bx-lock`, `filled/bx-copy`) and Livspeil's
//!   own (`lv-pointer`).
//! - [`IconRasterizer`]: an icon as an 8-bit coverage mask at a physical
//!   pixel size. No colour and no GPU types: `livspeil-ui-paint` caches the
//!   masks in the glyph atlas and tints them at draw time.
//! - [`parse_svg`]: a strict parser of the SVG subset the set uses. It
//!   rejects anything else instead of drawing it wrong.
//! - [`PicturedApp`]: Livspeil's own pictures of apps (D124), PNG files
//!   drawn for the app tile, for an app that installs none of its own,
//!   found by its icon's freedesktop name or by its categories.
//!
//! The Boxicons are MIT, Copyright 2026 Boxicons
//! (<https://boxicons.com>); see `assets/icons/boxicons-core/README.md`.
//! Livspeil's own (`assets/icons/livspeil`) are MPL-2.0.

#![forbid(unsafe_code)]

mod path;
mod pictures;
mod raster;
mod registry;
mod svg;

pub use pictures::{Appearance, PictureStyle, PicturedApp};
pub use raster::{IconMask, IconRasterizer, MAX_ICON_PX};
pub use registry::IconId;
pub use svg::{SvgError, VIEW_BOX, parse_svg};
pub use zeno::Command;
