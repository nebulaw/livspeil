// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The type families a release carries (D99): `share/fonts/<family>/` in the
//! release, each with its licence, and one link from the person's font folder
//! to the current release's, so every program finds them and a switch of
//! release switches them too.

use std::fs;
use std::path::{Path, PathBuf};

use crate::error::io;
use crate::{ReleaseError, data_home};

/// The fonts' folder inside a release.
pub const FONTS_DIR: &str = "share/fonts";

/// The fonts to install with a release.
#[derive(Clone, Debug)]
pub struct Fonts {
    /// A folder with one folder of files per family (`assets/fonts`); files
    /// beside the family folders are not installed.
    pub families: PathBuf,
    /// Where to make the link to the current release's fonts if nothing is
    /// there ([`font_link`]); `None` for no link.
    pub link: Option<PathBuf>,
}

/// The font link: `fonts/livspeil` in [`data_home`], a folder fontconfig
/// reads by default.
pub fn font_link(env: impl Fn(&str) -> Option<String>) -> Option<PathBuf> {
    data_home(env).map(|d| d.join("fonts").join("livspeil"))
}

/// Copy the family folders of `families` into the release being built at
/// `release`, durably. Anything in a family folder that is not a plain file
/// is refused.
pub(crate) fn copy_families(families: &Path, release: &Path) -> Result<(), ReleaseError> {
    let out = release.join(FONTS_DIR);
    fs::create_dir_all(&out).map_err(io(&out))?;
    for family in fs::read_dir(families).map_err(io(families))? {
        let family = family.map_err(io(families))?;
        let from = family.path();
        if !family.file_type().map_err(io(&from))?.is_dir() {
            continue;
        }
        let to = out.join(family.file_name());
        fs::create_dir(&to).map_err(io(&to))?;
        for file in fs::read_dir(&from).map_err(io(&from))? {
            let file = file.map_err(io(&from))?;
            let source = file.path();
            if !file.file_type().map_err(io(&source))?.is_file() {
                return Err(ReleaseError::Refused {
                    path: source,
                    why: "is not a file; a font family folder holds only files".into(),
                });
            }
            let dest = to.join(file.file_name());
            fs::copy(&source, &dest).map_err(io(&dest))?;
            sync(&dest)?;
        }
        sync(&to)?;
    }
    sync(&out)?;
    sync(&release.join("share"))
}

fn sync(path: &Path) -> Result<(), ReleaseError> {
    fs::File::open(path)
        .and_then(|file| file.sync_all())
        .map_err(io(path))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Install, LinkOutcome, Manifest, Store, release_id};

    /// A fresh home with fake programs and two font families.
    struct Fx {
        root: PathBuf,
        store: Store,
    }

    impl Fx {
        fn new(name: &str) -> Fx {
            let root = std::env::temp_dir().join(format!(
                "livspeil-release-fonts-{}-{name}",
                std::process::id()
            ));
            let _ = fs::remove_dir_all(&root);
            for (path, text) in [
                ("build/livspeil", "cli"),
                ("fonts/assets.lock", "lock"),
                ("fonts/geist-mono/GeistMono[wght].ttf", "geist"),
                ("fonts/geist-mono/OFL.txt", "licence"),
            ] {
                let path = root.join(path);
                fs::create_dir_all(path.parent().unwrap()).unwrap();
                fs::write(path, text).unwrap();
            }
            let store = Store::new(root.join("data/livspeil"));
            Fx { root, store }
        }

        fn link(&self) -> PathBuf {
            let data = self.root.join("data").to_string_lossy().into_owned();
            font_link(|k| (k == "XDG_DATA_HOME").then(|| data.clone())).unwrap()
        }

        fn install(&self, commit: &str) -> Result<crate::Installed, ReleaseError> {
            self.install_with(commit, true)
        }

        fn install_with(
            &self,
            commit: &str,
            with_fonts: bool,
        ) -> Result<crate::Installed, ReleaseError> {
            let date = "2026-12-14T12:00:00Z";
            self.store.install(Install {
                manifest: Manifest {
                    id: release_id(date, commit, false).unwrap(),
                    commit: commit.into(),
                    version: None,
                    name: None,
                    candidate: None,
                    source: None,
                    tag: None,
                    date: date.into(),
                    previous: None,
                    dirty: false,
                    changes: Vec::new(),
                },
                binaries: vec![self.root.join("build/livspeil")],
                command_link: None,
                fonts: with_fonts.then(|| Fonts {
                    families: self.root.join("fonts"),
                    link: Some(self.link()),
                }),
            })
        }
    }

    impl Drop for Fx {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    #[test]
    fn a_release_carries_its_families_and_shows_the_current_ones() {
        let f = Fx::new("carry");
        let first = f.install("6472ce2a").unwrap();
        assert_eq!(first.font_link, LinkOutcome::Made(f.link()));
        let fonts = first.release.dir.join(FONTS_DIR);
        assert!(!fonts.join("assets.lock").exists());
        for (file, text) in [("GeistMono[wght].ttf", "geist"), ("OFL.txt", "licence")] {
            let through_link = f.link().join("geist-mono").join(file);
            assert_eq!(fs::read_to_string(through_link).unwrap(), text);
        }

        // The link follows `current`; a later release keeps it.
        fs::write(f.root.join("fonts/geist-mono/OFL.txt"), "newer").unwrap();
        let second = f.install("0badc0de").unwrap();
        assert_eq!(second.font_link, LinkOutcome::Kept(f.link()));
        let shown = f.link().join("geist-mono/OFL.txt");
        assert_eq!(fs::read_to_string(&shown).unwrap(), "licence");
        f.store.make_current(second.release.id()).unwrap();
        assert_eq!(fs::read_to_string(&shown).unwrap(), "newer");
    }

    #[test]
    fn rolling_back_to_a_release_without_fonts_leaves_a_dangling_link_and_nothing_else() {
        let f = Fx::new("old-release");
        let old = f.install_with("0a0b0c0d", false).unwrap();
        assert!(!old.release.has_fonts());
        assert_eq!(old.font_link, LinkOutcome::NotMade);
        let new = f.install_with("6472ce2a", true).unwrap();
        assert!(new.release.has_fonts());
        f.store.make_current(new.release.id()).unwrap();
        let shown = f.link().join("geist-mono/OFL.txt");
        assert_eq!(fs::read_to_string(&shown).unwrap(), "licence");

        let switch = f.store.rollback().unwrap();
        assert_eq!(switch.to, old.release.id());
        // The link is still ours and still a link; it points at nothing now.
        let meta = fs::symlink_metadata(f.link()).unwrap();
        assert!(meta.file_type().is_symlink());
        assert!(!f.link().exists());
        assert!(f.store.release(&switch.to).is_some_and(|r| !r.has_fonts()));
        // Nothing of the user's was touched, and the newer release is intact.
        assert!(
            new.release
                .dir
                .join(FONTS_DIR)
                .join("geist-mono/OFL.txt")
                .is_file()
        );

        // Going forward again brings the fonts back through the same link.
        f.store.make_current(new.release.id()).unwrap();
        assert_eq!(fs::read_to_string(&shown).unwrap(), "licence");
    }

    #[test]
    fn the_font_link_never_replaces_what_is_there() {
        let f = Fx::new("theirs");
        fs::create_dir_all(f.link()).unwrap();
        fs::write(f.link().join("mine.ttf"), "mine").unwrap();
        assert!(matches!(
            f.install("6472ce2a"),
            Err(ReleaseError::Refused { path, .. }) if path == f.link()
        ));
        assert!(f.store.releases().is_empty());
        assert_eq!(
            fs::read_to_string(f.link().join("mine.ttf")).unwrap(),
            "mine"
        );
    }

    #[test]
    fn a_family_folder_holds_only_files() {
        let f = Fx::new("nested");
        fs::create_dir_all(f.root.join("fonts/geist-mono/more")).unwrap();
        assert!(matches!(
            f.install("6472ce2a"),
            Err(ReleaseError::Refused { .. })
        ));
        assert!(f.store.releases().is_empty());
        fs::remove_dir_all(f.root.join("fonts")).unwrap();
        assert!(matches!(
            f.install("6472ce2a"),
            Err(ReleaseError::MissingFonts(_))
        ));
    }
}
