// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: MPL-2.0

//! Font collection and layout scratch space.

use std::collections::HashMap;
use std::fmt;
use std::path::Path;
use std::sync::Arc;

use livspeil_ui_theme::{FALLBACKS, FaceProfile, Typography};
use parley::fontique::{
    Blob, Collection, CollectionOptions, FallbackKey, FamilyId, GenericFamily, Script, SourceCache,
};
use parley::{FontContext, LayoutContext};

use crate::error::TextError;
use crate::style::{ColorRole, FamilySpec};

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

/// The families put first in each generic family, where present: Livspeil's
/// type and its fallbacks (D128's data).
fn generic_defaults() -> [(GenericFamily, Vec<&'static str>); 4] {
    let type_ = Typography::livspeil();
    [
        (
            GenericFamily::SansSerif,
            vec![type_.sans.family.as_str(), FALLBACKS.symbols],
        ),
        (
            GenericFamily::Monospace,
            vec![type_.mono.family.as_str(), FALLBACKS.symbols],
        ),
        (GenericFamily::Serif, vec![FALLBACKS.serif]),
        (GenericFamily::Cursive, vec![FALLBACKS.handwriting]),
    ]
}

/// Fonts plus layout scratch space. Create one per UI thread and reuse it:
/// font discovery and the shaping caches live here.
pub struct FontSystem {
    pub(crate) fonts: FontContext,
    pub(crate) layout: LayoutContext<ColorRole>,
    system_fonts: bool,
    /// Whether each family asked for is there and can be read, found once
    /// per name; forgotten when fonts are added.
    usable: HashMap<String, bool>,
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
            usable: HashMap::new(),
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
        self.usable.clear();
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

    /// The profile of the face that draws text in `family`: its own, or
    /// for a role whose family is not installed or cannot be read, the
    /// role's default in Livspeil's type with that one's profile.
    pub fn face(&mut self, family: &FamilySpec) -> Arc<FaceProfile> {
        let profile = family.profile();
        match family {
            FamilySpec::Face(role, _) if !self.is_usable(&profile.family) => {
                Arc::clone(Typography::livspeil().get(*role))
            }
            _ => Arc::clone(profile),
        }
    }

    /// Whether `family` is in the collection and its default face reads.
    ///
    /// The first ask for a name looks it up in the names the collection
    /// already has and parses one face; later asks are a map lookup.
    pub fn is_usable(&mut self, family: &str) -> bool {
        if let Some(known) = self.usable.get(family) {
            return *known;
        }
        let usable = self.reads(family);
        self.usable.insert(family.to_owned(), usable);
        usable
    }

    fn reads(&mut self, family: &str) -> bool {
        let Some(info) = self.fonts.collection.family_by_name(family) else {
            return false;
        };
        let Some(font) = info.default_font() else {
            return false;
        };
        font.load(Some(&mut self.fonts.source_cache))
            .is_some_and(|blob| skrifa::FontRef::from_index(blob.as_ref(), font.index()).is_ok())
    }

    /// Put Livspeil's faces first in the generic families and in the script
    /// fallback lists they cover, keeping system entries after them.
    fn refresh_fallbacks(&mut self) {
        for (generic, names) in generic_defaults() {
            let first: Vec<FamilyId> = names.iter().filter_map(|n| self.family(n)).collect();
            if first.is_empty() {
                continue;
            }
            let rest: Vec<FamilyId> = self
                .fonts
                .collection
                .generic_families(generic)
                .filter(|id| !first.contains(id))
                .collect();
            self.fonts
                .collection
                .set_generic_families(generic, first.into_iter().chain(rest));
        }
        for (script, name) in FALLBACKS.scripts {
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
