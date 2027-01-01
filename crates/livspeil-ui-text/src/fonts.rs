// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: MPL-2.0

//! Font collection and layout scratch space.

use std::fmt;
use std::path::Path;
use std::sync::Arc;

use parley::fontique::{
    Blob, Collection, CollectionOptions, FallbackKey, FamilyId, GenericFamily, Script, SourceCache,
};
use parley::{FontContext, LayoutContext};

use crate::error::TextError;
use crate::style::ColorRole;

/// The UI and body face: IBM Plex Sans (D127), by the name in its variable
/// file, which also keeps it apart from a system-installed static "IBM Plex
/// Sans".
pub const UI_FAMILY: &str = "IBM Plex Sans Var";
/// The face for headings and display: the UI face too (D127); a role of its
/// own, so a display face can come back without touching the callers.
pub const HEADING_FAMILY: &str = UI_FAMILY;
/// The default monospace face.
pub const MONO_FAMILY: &str = "Geist Mono";
/// The serif face. Not compiled in: it is used where it is installed.
pub const SERIF_FAMILY: &str = "Fraunces";
/// The handwriting face. Not compiled in: it is used where it is installed.
pub const HANDWRITING_FAMILY: &str = "Caveat";
/// Draws what the bundled faces lack: the key symbols, and the Greek the
/// mono lacks. Its name table says "Inter Variable", which also keeps it
/// apart from a system-installed static "Inter".
pub(crate) const FALLBACK_FAMILY: &str = "Inter Variable";

/// A bundled font file.
#[cfg(feature = "bundled-fonts")]
struct Bundled {
    label: &'static str,
    data: &'static [u8],
}

#[cfg(feature = "bundled-fonts")]
macro_rules! bundled {
    ($dir:literal, $file:literal) => {
        Bundled {
            label: $file,
            data: include_bytes!(concat!("../../../assets/fonts/", $dir, "/", $file)),
        }
    };
}

/// The faces compiled in (D99, D127): the UI's defaults and what they fall
/// back to.
#[cfg(feature = "bundled-fonts")]
const BUNDLED: &[Bundled] = &[
    bundled!("ibm-plex-sans", "IBMPlexSansVar-Roman.ttf"),
    bundled!("ibm-plex-sans", "IBMPlexSansVar-Italic.ttf"),
    bundled!("geist-mono", "GeistMono[wght].ttf"),
    bundled!("geist-mono", "GeistMono-Italic[wght].ttf"),
    bundled!("inter", "InterVariable.ttf"),
    bundled!("inter", "InterVariable-Italic.ttf"),
    bundled!("noto-sans-georgian", "NotoSansGeorgian-Variable.ttf"),
    bundled!("noto-sans-arabic", "NotoSansArabic-Variable.ttf"),
];

/// The families put first in each generic family, where present.
const GENERIC_DEFAULTS: &[(GenericFamily, &[&str])] = &[
    (GenericFamily::SansSerif, &[UI_FAMILY, FALLBACK_FAMILY]),
    (GenericFamily::Monospace, &[MONO_FAMILY, FALLBACK_FAMILY]),
    (GenericFamily::Serif, &[SERIF_FAMILY]),
    (GenericFamily::Cursive, &[HANDWRITING_FAMILY]),
];

/// Script fallbacks that bundled fonts provide, tried before any system
/// fallback: (ISO 15924 script, family name).
const SCRIPT_FALLBACKS: &[([u8; 4], &str)] = &[
    (*b"Cyrl", FALLBACK_FAMILY),
    (*b"Grek", FALLBACK_FAMILY),
    (*b"Geor", "Noto Sans Georgian"),
    (*b"Arab", "Noto Sans Arabic"),
];

/// Fonts plus layout scratch space. Create one per UI thread and reuse it:
/// font discovery and the shaping caches live here.
pub struct FontSystem {
    pub(crate) fonts: FontContext,
    pub(crate) layout: LayoutContext<ColorRole>,
    system_fonts: bool,
}

impl fmt::Debug for FontSystem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FontSystem")
            .field("system_fonts", &self.system_fonts)
            .finish_non_exhaustive()
    }
}

impl FontSystem {
    /// An empty collection. With `system_fonts` the platform's fonts are
    /// available as named families and as fallback.
    #[must_use]
    pub fn empty(system_fonts: bool) -> Self {
        let collection = Collection::new(CollectionOptions {
            shared: false,
            system_fonts,
        });
        Self {
            fonts: FontContext {
                collection,
                source_cache: SourceCache::default(),
            },
            layout: LayoutContext::new(),
            system_fonts,
        }
    }

    /// Bundled fonts plus system fonts (for fallback: CJK, emoji, other
    /// scripts). The bundled faces take precedence over system faces.
    #[cfg(feature = "bundled-fonts")]
    #[must_use]
    pub fn new() -> Self {
        let mut fs = Self::empty(true);
        fs.register_bundled();
        fs
    }

    /// Deterministic test mode: only bundled fonts, no system lookup.
    /// Scripts without a bundled face (e.g. CJK) shape to `.notdef`.
    #[cfg(feature = "bundled-fonts")]
    #[must_use]
    pub fn test() -> Self {
        let mut fs = Self::empty(false);
        fs.register_bundled();
        fs
    }

    #[cfg(feature = "bundled-fonts")]
    fn register_bundled(&mut self) {
        for font in BUNDLED {
            // The blob borrows the program's own bytes: no heap copy.
            // Bundled data is known-good; an empty result cannot happen for
            // these files (checked by tests), so ignoring it is fine.
            let _ = self.register(Blob::new(Arc::new(font.data)), font.label);
        }
    }

    /// Whether system fonts were requested.
    #[must_use]
    pub fn has_system_fonts(&self) -> bool {
        self.system_fonts
    }

    /// Register every face found in `data` (TTF/OTF/TTC). Returns the
    /// number of faces added.
    ///
    /// # Errors
    /// [`TextError::NoFontsInData`] when no face could be parsed.
    pub fn register_font_data(&mut self, data: Vec<u8>, label: &str) -> Result<usize, TextError> {
        self.register(Blob::new(Arc::new(data)), label)
    }

    fn register(&mut self, data: Blob<u8>, label: &str) -> Result<usize, TextError> {
        let added = self.fonts.collection.register_fonts(data, None);
        let faces = added.iter().map(|(_, fonts)| fonts.len()).sum();
        if faces == 0 {
            return Err(TextError::NoFontsInData {
                label: label.to_owned(),
            });
        }
        self.refresh_fallbacks();
        Ok(faces)
    }

    /// Read and register a font file.
    ///
    /// # Errors
    /// I/O errors and files without usable faces.
    pub fn load_font_file(&mut self, path: &Path) -> Result<usize, TextError> {
        let data = std::fs::read(path).map_err(|source| TextError::FontIo {
            path: path.to_path_buf(),
            source,
        })?;
        self.register_font_data(data, &path.display().to_string())
    }

    /// Names of all known families, sorted (includes system families when
    /// enabled).
    #[must_use]
    pub fn family_names(&mut self) -> Vec<String> {
        let mut names: Vec<String> = self
            .fonts
            .collection
            .family_names()
            .map(str::to_owned)
            .collect();
        names.sort();
        names.dedup();
        names
    }

    fn family(&mut self, name: &str) -> Option<FamilyId> {
        self.fonts.collection.family_id(name)
    }

    /// Put the D99 faces first in the generic families and in the script
    /// fallback lists they cover, keeping system entries after them.
    fn refresh_fallbacks(&mut self) {
        for (generic, names) in GENERIC_DEFAULTS {
            let first: Vec<FamilyId> = names.iter().filter_map(|n| self.family(n)).collect();
            if first.is_empty() {
                continue;
            }
            let rest: Vec<FamilyId> = self
                .fonts
                .collection
                .generic_families(*generic)
                .filter(|id| !first.contains(id))
                .collect();
            self.fonts
                .collection
                .set_generic_families(*generic, first.into_iter().chain(rest));
        }
        for (script, name) in SCRIPT_FALLBACKS {
            let Some(id) = self.family(name) else {
                continue;
            };
            let key = FallbackKey::new(Script::from_bytes(*script), None);
            let mut list = vec![id];
            list.extend(
                self.fonts
                    .collection
                    .fallback_families(key)
                    .filter(|f| *f != id),
            );
            self.fonts.collection.set_fallbacks(key, list.into_iter());
        }
    }
}

#[cfg(feature = "bundled-fonts")]
impl Default for FontSystem {
    fn default() -> Self {
        Self::new()
    }
}
