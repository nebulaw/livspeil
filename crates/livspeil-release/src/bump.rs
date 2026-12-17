// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Raising the version (`livspeil release bump`, D108): a person chooses how
//! far, and the new one is committed on its own. A tag comes later, when the
//! version is approved.

use std::fs::{self, TryLockError};
use std::path::{Path, PathBuf};

use crate::cargo_files::{with_locked_version, with_product};
use crate::checkout::MAX_CARGO_FILE;
use crate::error::io;
use crate::files::{read_limited, write_atomic};
use crate::{Checkout, Product, ReleaseError, SourceError, StageName, Version};

/// How far to raise the version.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Raise {
    /// Fixes and cleanup within the stage: 0.1.1 to 0.1.2.
    Patch,
    /// The next stage of the plan, one people can feel: 0.1.2 to 0.2.0.
    Minor,
    /// The next generation, with a name of its own: 0.9.3 to 1.0.0.
    Major(StageName),
}

/// What [`Checkout::bump`] did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Bump {
    /// The version before.
    pub from: Product,
    /// The version now.
    pub to: Product,
    /// The commit that raised it.
    pub commit: String,
}

impl Product {
    /// This product raised by `raise`.
    ///
    /// # Errors
    ///
    /// A major version with the name it has already, or a number that is as
    /// high as it goes.
    pub fn raised(&self, raise: &Raise) -> Result<Product, ReleaseError> {
        let up = |n: u32| n.checked_add(1).ok_or(SourceError::LastVersion);
        let Version {
            major,
            minor,
            patch,
        } = self.version;
        let (major, minor, patch) = match raise {
            Raise::Patch => (major, minor, up(patch)?),
            Raise::Minor => (major, up(minor)?, 0),
            Raise::Major(name) if *name == self.name => {
                return Err(SourceError::SameName(name.clone()).into());
            }
            Raise::Major(_) => (up(major)?, 0, 0),
        };
        Ok(Product {
            version: Version {
                major,
                minor,
                patch,
            },
            name: match raise {
                Raise::Major(name) => name.clone(),
                Raise::Patch | Raise::Minor => self.name.clone(),
            },
        })
    }
}

/// A file being changed, with what it held, to put back if the commit fails.
struct Edited {
    path: PathBuf,
    before: String,
    after: String,
}

impl Edited {
    fn new(
        path: PathBuf,
        change: impl Fn(&str) -> Result<String, String>,
    ) -> Result<Edited, ReleaseError> {
        let before = read_limited(&path, MAX_CARGO_FILE)?;
        match change(&before) {
            Ok(after) => Ok(Edited {
                path,
                before,
                after,
            }),
            Err(why) => Err(SourceError::CargoFile { path, why }.into()),
        }
    }
}

impl Checkout {
    /// Raise the version in `Cargo.toml` and `Cargo.lock` and commit those
    /// two files (`chore(release): Eden 0.1.2`). No tag is made. If the
    /// commit fails, both files are put back.
    ///
    /// # Errors
    ///
    /// The tree is not clean, no branch is checked out (the commit would be
    /// lost), another bump is running, a file cannot be changed, or Git
    /// refuses the commit.
    pub fn bump(&self, raise: &Raise) -> Result<Bump, ReleaseError> {
        let _alone = self.bump_lock()?;
        self.require_clean()?;
        self.require_branch()?;
        let from = self.product()?;
        let to = from.raised(raise)?;
        let files = [
            Edited::new(self.root().join("Cargo.toml"), |text| {
                with_product(text, &to)
            })?,
            Edited::new(self.root().join("Cargo.lock"), |text| {
                with_locked_version(text, from.version, to.version)
            })?,
        ];
        if let Err(error) = self.commit_files(&files, &format!("chore(release): {to}")) {
            for file in &files {
                write_atomic(&file.path, &file.before)?;
            }
            return Err(error);
        }
        let commit = self.head()?;
        Ok(Bump { from, to, commit })
    }

    /// Write `files` and commit them, and nothing else, with `message`.
    fn commit_files(&self, files: &[Edited], message: &str) -> Result<(), ReleaseError> {
        for file in files {
            write_atomic(&file.path, &file.after)?;
        }
        let mut args = vec!["commit", "--quiet", "--only", "-m", message, "--"];
        args.extend(files.iter().filter_map(|f| f.path.file_name()?.to_str()));
        self.git(&args).map(drop)
    }

    fn require_branch(&self) -> Result<(), ReleaseError> {
        match self.git(&["rev-parse", "--abbrev-ref", "HEAD"])?.as_str() {
            "HEAD" => Err(SourceError::Detached(self.root().to_owned()).into()),
            _ => Ok(()),
        }
    }

    /// Held while the version is raised, so two bumps at once never both
    /// start from the same version. In the Git folder, where it is no change
    /// to the tree; a process that dies lets go of it.
    fn bump_lock(&self) -> Result<fs::File, ReleaseError> {
        let dir = self.git(&["rev-parse", "--absolute-git-dir"])?;
        let path = Path::new(&dir).join("livspeil-bump.lock");
        let file = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .open(&path)
            .map_err(io(&path))?;
        match file.try_lock() {
            Ok(()) => Ok(file),
            Err(TryLockError::WouldBlock) => {
                Err(SourceError::BumpRunning(self.root().to_owned()).into())
            }
            Err(TryLockError::Error(source)) => Err(io(&path)(source)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn product(name: &str, version: &str) -> Product {
        Product {
            name: name.parse().unwrap(),
            version: version.parse().unwrap(),
        }
    }

    #[test]
    fn each_level_raises_its_number_and_clears_the_lower_ones() {
        let now = product("Eden", "0.1.9");
        let raised = |raise| now.raised(&raise).unwrap();
        assert_eq!(raised(Raise::Patch), product("Eden", "0.1.10"));
        assert_eq!(raised(Raise::Minor), product("Eden", "0.2.0"));
        let next = Raise::Major("Garden".parse().unwrap());
        assert_eq!(raised(next), product("Garden", "1.0.0"));
        assert!(matches!(
            now.raised(&Raise::Major("Eden".parse().unwrap())),
            Err(ReleaseError::Source(SourceError::SameName(_)))
        ));
        assert!(matches!(
            product("Eden", "0.1.4294967295").raised(&Raise::Patch),
            Err(ReleaseError::Source(SourceError::LastVersion))
        ));
    }
}
