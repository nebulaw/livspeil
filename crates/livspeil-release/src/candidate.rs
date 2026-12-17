// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Building a candidate (`make release`, D108): what is checked before the
//! build, and what the manifest says after it. The build itself is the
//! caller's.

use crate::{Checkout, Manifest, Product, ReleaseError, SourceError, Store, Version, release_id};

/// A build of the commit checked out, allowed to start. It is checked before
/// the build, so nobody waits minutes to be refused, and again after it, so
/// the manifest names the commit that was really built.
#[derive(Clone, Debug)]
pub struct Build {
    product: Product,
    commit: String,
}

impl Build {
    /// Check that the checkout can give a candidate.
    ///
    /// # Errors
    ///
    /// The tree is not clean, or its version is approved or tagged already.
    pub fn start(checkout: &Checkout, store: &Store) -> Result<Build, ReleaseError> {
        checkout.require_clean()?;
        let product = checkout.product()?;
        store.next_candidate(&product)?;
        if let Some(commit) = checkout.tagged(product.version)? {
            return Err(SourceError::VersionTagged { product, commit }.into());
        }
        Ok(Build {
            product,
            commit: checkout.head()?,
        })
    }

    /// What is being built.
    #[must_use]
    pub fn product(&self) -> &Product {
        &self.product
    }

    /// The manifest of the build that ended at `date`, with the changes
    /// since the newest release in `store`. The candidate's number comes
    /// when it is installed.
    ///
    /// # Errors
    ///
    /// The checkout changed during the build, or `date` is not a date.
    pub fn finish(
        self,
        checkout: &Checkout,
        store: &Store,
        date: &str,
    ) -> Result<Manifest, ReleaseError> {
        checkout.require_clean()?;
        if checkout.head()? != self.commit {
            return Err(SourceError::Moved(checkout.root().to_owned()).into());
        }
        let id = release_id(date, &self.commit, false)
            .ok_or_else(|| ReleaseError::BadId(format!("{date}-{}", self.commit)))?;
        let previous = store.newest();
        let base = previous.as_ref().map(|p| p.manifest.commit.as_str());
        Ok(Manifest {
            id,
            version: Some(self.product.version),
            name: Some(self.product.name),
            candidate: None,
            // A path that is not text cannot be written down; the commands
            // that need the source then look only where they are run.
            source: checkout.root().to_str().map(Into::into),
            changes: checkout.subjects_since(base),
            commit: self.commit,
            tag: None,
            date: date.to_owned(),
            previous: previous.map(|p| p.manifest.id),
            dirty: false,
        })
    }
}

impl Checkout {
    /// What the tag of `version` stands on, if the tag exists.
    pub(crate) fn tagged(&self, version: Version) -> Result<Option<String>, ReleaseError> {
        let name = format!("refs/tags/{}", version.tag());
        // An annotated tag stands on the object it points to, a lightweight
        // one is that object.
        let refs = self.git(&[
            "for-each-ref",
            "--format=%(refname) %(objectname) %(*objectname)",
            &name,
        ])?;
        Ok(refs.lines().find_map(|line| {
            let mut words = line.split(' ');
            if words.next() != Some(name.as_str()) {
                return None;
            }
            words.rfind(|word| !word.is_empty()).map(str::to_owned)
        }))
    }

    /// The subjects of the commits since `base`, newest first; of the latest
    /// ones without a base. They are for people to read, so when Git cannot
    /// say, there are none.
    fn subjects_since(&self, base: Option<&str>) -> Vec<String> {
        let range = base.map_or_else(|| "HEAD".to_owned(), |base| format!("{base}..HEAD"));
        let limit = crate::MAX_CHANGES.to_string();
        self.git(&["log", "-n", &limit, "--format=%s", &range, "--"])
            .unwrap_or_default()
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .map(str::to_owned)
            .collect()
    }
}
