// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! [`Checkout`]: a Git checkout of Livspeil's source, for the developer
//! commands. Nothing else of a release needs one.

use std::path::{Path, PathBuf};

use crate::cargo_files;
use crate::files::read_limited;
use crate::git::{Git, refused};
use crate::manifest::is_commit;
use crate::{Manifest, Product, ReleaseError, SourceError};

/// The largest `Cargo.toml` or `Cargo.lock` read.
pub(crate) const MAX_CARGO_FILE: u64 = 8 * 1024 * 1024;

/// What a checkout of this repository says it is in its `Cargo.toml`.
const REPOSITORY: &str = env!("CARGO_PKG_REPOSITORY");

/// A checkout (a clone or a worktree) of Livspeil's repository.
#[derive(Clone, Debug)]
pub struct Checkout {
    git: Git,
    root: PathBuf,
}

impl Checkout {
    /// The checkout `dir` is in. The folder is found and told apart from
    /// other repositories without running Git, so a strange repository's own
    /// configuration never runs anything.
    ///
    /// # Errors
    ///
    /// `dir` is in no repository, or in another one.
    pub fn enclosing(git: Git, dir: &Path) -> Result<Checkout, ReleaseError> {
        let not = |why: &str| SourceError::NotLivspeil {
            path: dir.to_owned(),
            why: why.to_owned(),
        };
        let root = dir
            .ancestors()
            .find(|folder| folder.join(".git").exists())
            .ok_or_else(|| not("not in a Git repository"))?;
        let cargo_toml = read_limited(&root.join("Cargo.toml"), MAX_CARGO_FILE)
            .map_err(|_| not("another repository"))?;
        if cargo_files::repository(&cargo_toml).as_deref() != Some(REPOSITORY) {
            return Err(not("another repository").into());
        }
        Ok(Checkout {
            git,
            root: root.to_owned(),
        })
    }

    /// The checkout a developer command works on: the one `cwd` is in, else
    /// the one `release` was built from. It must hold the commit `release`
    /// was built from, which no other repository does.
    ///
    /// # Errors
    ///
    /// Neither is there, or Git is missing.
    pub fn find(
        git: &Git,
        cwd: &Path,
        release: Option<&Manifest>,
    ) -> Result<Checkout, ReleaseError> {
        let recorded = release.and_then(|manifest| manifest.source.as_deref());
        let mut looked = Vec::new();
        for dir in [Some(cwd), recorded].into_iter().flatten() {
            let found = Checkout::enclosing(git.clone(), dir).and_then(|checkout| {
                let holds = match release {
                    Some(manifest) => checkout.commit(&manifest.commit)?.is_some(),
                    None => true,
                };
                Ok((checkout, holds))
            });
            match found {
                Ok((checkout, true)) => return Ok(checkout),
                Ok((_, false)) => looked.push((dir.to_owned(), "without that commit".to_owned())),
                Err(error @ ReleaseError::Source(SourceError::GitMissing)) => return Err(error),
                Err(ReleaseError::Source(SourceError::NotLivspeil { why, .. })) => {
                    looked.push((dir.to_owned(), why));
                }
                Err(error) => looked.push((dir.to_owned(), error.to_string())),
            }
        }
        Err(SourceError::NoSource {
            commit: release.map(|manifest| manifest.commit.clone()),
            looked,
        }
        .into())
    }

    /// The checkout's folder.
    #[must_use]
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// The name and version its `Cargo.toml` gives Livspeil.
    ///
    /// # Errors
    ///
    /// The file cannot be read, or does not have both.
    pub fn product(&self) -> Result<Product, ReleaseError> {
        let path = self.root.join("Cargo.toml");
        let text = read_limited(&path, MAX_CARGO_FILE)?;
        cargo_files::product(&text).map_err(|why| SourceError::CargoFile { path, why }.into())
    }

    pub(crate) fn git(&self, args: &[&str]) -> Result<String, ReleaseError> {
        self.git.text(&self.root, args)
    }

    /// The commit checked out.
    pub(crate) fn head(&self) -> Result<String, ReleaseError> {
        self.git(&["rev-parse", "--verify", "HEAD"])
    }

    /// The full id of `commit`, if the repository holds it.
    pub(crate) fn commit(&self, commit: &str) -> Result<Option<String>, ReleaseError> {
        if !is_commit(commit) {
            return Ok(None);
        }
        let name = format!("{commit}^{{commit}}");
        let args = ["rev-parse", "--verify", "--quiet", &name];
        let output = self.git.run(&self.root, &args)?;
        match output.status.code() {
            Some(0) => {
                let full = String::from_utf8_lossy(&output.stdout).trim().to_owned();
                // A branch may be called like a short commit: the answer has
                // to be that commit.
                let same = full.starts_with(&commit.to_ascii_lowercase());
                Ok(same.then_some(full))
            }
            Some(1) => Ok(None),
            _ => Err(refused(&args, &output)),
        }
    }

    /// The full id of `commit`, which the repository has to hold.
    pub(crate) fn require_commit(&self, commit: &str) -> Result<String, ReleaseError> {
        self.commit(commit)?.ok_or_else(|| {
            let looked = vec![(self.root.clone(), "without that commit".to_owned())];
            SourceError::NoSource {
                commit: Some(commit.to_owned()),
                looked,
            }
            .into()
        })
    }

    /// Refuse a checkout with anything not committed.
    pub(crate) fn require_clean(&self) -> Result<(), ReleaseError> {
        let changes = self.git(&["status", "--porcelain", "--untracked-files=normal"])?;
        if changes.is_empty() {
            Ok(())
        } else {
            Err(SourceError::DirtyTree(self.root.clone()).into())
        }
    }
}
