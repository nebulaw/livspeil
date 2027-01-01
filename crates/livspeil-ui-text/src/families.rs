// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: MPL-2.0

//! What families the collection has, for a person to choose from (D128):
//! found once, when something asks, never at start.

use std::fmt;

use parley::fontique::{Collection, SourceCache};
use skrifa::raw::TableProvider;
use skrifa::{FontRef, MetadataProvider};

/// Why a role's family cannot draw: its text is drawn in Livspeil's
/// default for the role instead.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FamilyProblem {
    /// No installed or bundled family has the name.
    NotInstalled,
    /// The family is there, but its font file cannot be read.
    Unreadable,
}

impl fmt::Display for FamilyProblem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            FamilyProblem::NotInstalled => "is not installed",
            FamilyProblem::Unreadable => "cannot be read",
        })
    }
}

/// A family a person can choose.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstalledFamily {
    /// Its name, as a theme names it.
    pub name: String,
    /// Whether every glyph has the same advance (a mono).
    pub monospaced: bool,
}

/// Whether `family` draws: it is in `collection` and its default face
/// parses.
pub(crate) fn problem(
    collection: &mut Collection,
    cache: &mut SourceCache,
    family: &str,
) -> Option<FamilyProblem> {
    let Some(info) = collection.family_by_name(family) else {
        return Some(FamilyProblem::NotInstalled);
    };
    let reads = info.default_font().is_some_and(|font| {
        font.load(Some(cache))
            .is_some_and(|blob| FontRef::from_index(blob.as_ref(), font.index()).is_ok())
    });
    (!reads).then_some(FamilyProblem::Unreadable)
}

/// Every family of `collection` whose default face reads, sorted by name
/// without regard to case. Names the platform hides (`.SF NS`) are left
/// out. Reads one face of each family, so it is run once and only when a
/// list is asked for.
pub(crate) fn discover(
    collection: &mut Collection,
    cache: &mut SourceCache,
) -> Vec<InstalledFamily> {
    let mut names: Vec<String> = collection
        .family_names()
        .filter(|n| !n.starts_with('.'))
        .map(str::to_owned)
        .collect();
    names.sort_by_key(|n| n.to_lowercase());
    names.dedup();
    names
        .into_iter()
        .filter_map(|name| {
            let info = collection.family_by_name(&name)?;
            let font = info.default_font()?;
            let blob = font.load(Some(cache))?;
            let face = FontRef::from_index(blob.as_ref(), font.index()).ok()?;
            Some(InstalledFamily {
                monospaced: monospaced(&face),
                name,
            })
        })
        .collect()
}

/// Whether `face` is fixed-pitch: it says so, or a narrow and a wide
/// letter advance the same.
fn monospaced(face: &FontRef<'_>) -> bool {
    if face.post().is_ok_and(|post| post.is_fixed_pitch() != 0) {
        return true;
    }
    let charmap = face.charmap();
    let metrics = face.glyph_metrics(
        skrifa::instance::Size::unscaled(),
        skrifa::instance::LocationRef::default(),
    );
    let advance = |c: char| charmap.map(c).and_then(|g| metrics.advance_width(g));
    matches!((advance('i'), advance('M')), (Some(i), Some(m)) if i == m)
}
