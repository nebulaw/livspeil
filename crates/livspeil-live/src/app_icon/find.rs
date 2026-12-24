// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Where an app's icon file is. Apps install their own in the `hicolor`
//! theme and `pixmaps`; other themes replace logos with their own drawings,
//! so they are not searched.

use std::path::{Component, Path, PathBuf};

/// The icon folders, listed once for all apps.
#[derive(Debug, Default)]
pub(super) struct Folders {
    scalable: Vec<PathBuf>,
    /// Folders of PNGs and the side of theirs in pixels, largest first.
    sized: Vec<(u32, PathBuf)>,
    pixmaps: Vec<PathBuf>,
}

impl Folders {
    /// The icon folders of the data folders `dirs`, first first.
    pub(super) fn read(dirs: &[PathBuf]) -> Folders {
        let mut out = Folders::default();
        for dir in dirs {
            let theme = dir.join("icons/hicolor");
            out.scalable.push(theme.join("scalable/apps"));
            out.pixmaps.push(dir.join("pixmaps"));
            let Ok(entries) = std::fs::read_dir(&theme) else {
                continue;
            };
            out.sized.extend(entries.flatten().filter_map(|e| {
                let side = side(e.file_name().to_str()?)?;
                Some((side, e.path().join("apps")))
            }));
        }
        // Stable: of one size, the first data folder's comes first.
        out.sized.sort_by_key(|(side, _)| std::cmp::Reverse(*side));
        out
    }

    /// The files that may hold the icon `name` for a side of `px` pixels,
    /// best first: the drawing, then the smallest picture that is large
    /// enough, then smaller ones, largest first.
    pub(super) fn candidates(&self, name: &str, px: u32) -> Vec<PathBuf> {
        let path = Path::new(name);
        if path.is_absolute() {
            return vec![path.to_owned()];
        }
        // A name, never a way out of the folders.
        let mut parts = path.components();
        if !matches!(
            (parts.next(), parts.next()),
            (Some(Component::Normal(_)), None)
        ) {
            return Vec::new();
        }
        // Some entries give the file's extension against the specification.
        let stem = name
            .strip_suffix(".png")
            .or_else(|| name.strip_suffix(".svg"))
            .unwrap_or(name);
        let file = |dir: &PathBuf, ext: &str| dir.join(format!("{stem}.{ext}"));
        let enough = self.sized.partition_point(|(side, _)| *side >= px);
        let (large, small) = self.sized.split_at(enough);
        self.scalable
            .iter()
            .map(|dir| file(dir, "svg"))
            .chain(large.iter().rev().map(|(_, dir)| file(dir, "png")))
            .chain(self.pixmaps.iter().map(|dir| file(dir, "svg")))
            .chain(self.pixmaps.iter().map(|dir| file(dir, "png")))
            .chain(small.iter().map(|(_, dir)| file(dir, "png")))
            .filter(|path| path.is_file())
            .collect()
    }
}

/// The side in pixels of the icons in a theme's folder `48x48` or
/// `48x48@2`.
fn side(folder: &str) -> Option<u32> {
    let (size, scale) = folder.split_once('@').unwrap_or((folder, "1"));
    let (w, h) = size.split_once('x')?;
    let side: u32 = w.parse().ok()?;
    (w == h).then(|| side.checked_mul(scale.parse().ok()?))?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_side_of_a_folder() {
        assert_eq!(side("48x48"), Some(48));
        assert_eq!(side("48x48@2"), Some(96));
        for bad in [
            "scalable",
            "48x32",
            "x",
            "48x48@x",
            "4294967295x4294967295@2",
        ] {
            assert_eq!(side(bad), None, "{bad}");
        }
    }

    #[test]
    fn the_drawing_then_the_nearest_larger_picture_then_smaller_ones() {
        let tmp = tempfile::tempdir().unwrap();
        let put = |rel: &str| {
            let path = tmp.path().join(rel);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, "").unwrap();
            path
        };
        let hicolor = |d: &str| format!("icons/hicolor/{d}/apps/a.png");
        let want = [
            put("icons/hicolor/scalable/apps/a.svg"),
            put(&hicolor("64x64")),
            put(&hicolor("256x256")),
            put("pixmaps/a.png"),
            put(&hicolor("48x48")),
            put(&hicolor("16x16")),
        ];
        let folders = Folders::read(&[tmp.path().to_owned()]);
        assert_eq!(folders.candidates("a", 56), want);
        assert_eq!(folders.candidates("a.png", 56), want);
        assert!(folders.candidates("b", 56).is_empty());
    }

    #[test]
    fn a_name_does_not_leave_the_folders() {
        let folders = Folders::read(&[PathBuf::from("/usr/share")]);
        for name in ["", "..", "../../../etc/passwd", "a/b", "./a"] {
            assert!(folders.candidates(name, 56).is_empty(), "{name:?}");
        }
    }
}
