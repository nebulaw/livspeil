// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: MPL-2.0

//! Livspeil UI text stack (UI spec §4), built on [Parley].
//!
//! - [`FontSystem`]: font collection (the defaults IBM Plex Sans, D127, and
//!   Geist Mono, D99, with Inter, Noto Georgian and Noto Arabic as
//!   fallbacks, optionally system fonts) and layout scratch space. Use
//!   [`FontSystem::test`] for deterministic output: only bundled fonts.
//! - [`TextStyle`] and [`StyleSpan`]: what text looks like. A role's family
//!   ([`FamilySpec::Face`]) is set by its profile, the theme's data
//!   (`livspeil_ui_theme::Typography`, D128): tracking, the weights named
//!   weights draw at, the axes and features. A role whose family is not
//!   installed draws in Livspeil's default for it ([`FontSystem::face`]).
//! - [`TextLayout`]: shaped, broken and aligned text with metrics, glyph
//!   runs, hit testing, caret and selection geometry.
//! - [`Editor`]: a text editing model (grapheme/word movement, selection,
//!   IME preedit, undo/redo and an edit-op stream). It is independent of
//!   layout; visual (bidi-aware) movement takes a [`TextLayout`].
//! - [`GlyphRasterizer`] and [`GlyphAtlas`]: grayscale glyph masks with
//!   optional quarter-pixel horizontal positioning, packed into a CPU-side
//!   R8 atlas (shared with icons, see [`AtlasKey`]) that reports dirty
//!   rectangles for upload. No GPU types here:
//!   the renderer (`livspeil-ui-render`) consumes [`GlyphQuad`]s and
//!   [`DirtyRect`]s.
//!
//! The choice of Parley over cosmic-text is recorded in
//! `docs/decisions/ui-text-stack.md`.
//!
//! [Parley]: https://github.com/linebender/parley

mod atlas;
mod editor;
mod error;
mod families;
mod fonts;
mod layout;
mod raster;
mod style;
mod truncate;

pub use atlas::{AtlasEntry, AtlasKey, AtlasRect, DirtyRect, GlyphAtlas};
pub use editor::{Direction, EditKind, EditOp, Editor, Preedit, Selection};
pub use error::TextError;
pub use families::{FamilyProblem, InstalledFamily};
pub use fonts::FontSystem;
pub use layout::{
    Affinity, Alignment, GlyphQuad, GlyphRun, LayoutOptions, LineInfo, PositionedGlyph, Rect,
    TextCursor, TextLayout,
};
pub use raster::{GlyphKey, GlyphMask, GlyphRasterizer, SubpixelMode};
pub use style::{ColorRole, FamilySpec, FontFeature, LineHeight, StyleSpan, TextStyle};
pub use truncate::{ELLIPSIS, truncate_end};
