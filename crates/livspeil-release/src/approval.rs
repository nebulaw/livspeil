// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The owner's decision about a candidate (D108): [`Store::approve`] makes
//! its tag and [`Store::reject`] closes it. Both keep two things in step, the
//! verdict and something outside it (the tag, or `current`), and both can be
//! run again after a crash between the two.

use crate::store::unreadable;
use crate::verdict::Verdict;
use crate::{
    Checkout, Notes, Product, Reason, Release, ReleaseError, SourceError, Standing, Store, Switch,
};

/// The version's tag, seen from the commit a release was built from.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Tag {
    Missing,
    OnIt,
    Elsewhere(String),
}

/// What is left to do for a release to be approved.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Steps {
    tag: bool,
    record: bool,
}

/// The rule of approval: the owner used it (a session started from it), it
/// is what its commit says, nobody decided otherwise, and its tag is free or
/// already its own.
fn steps(
    release: &Release,
    product: &Product,
    standing: Standing,
    started: bool,
    tag: &Tag,
) -> Result<Steps, ReleaseError> {
    let decided = match standing {
        Standing::Rejected(reason) => {
            return Err(ReleaseError::Rejected {
                title: release.manifest.title(),
                reason,
            });
        }
        Standing::Unreadable(why) => return Err(unreadable(release, why)),
        Standing::Approved => true,
        Standing::Candidate => false,
    };
    if !decided && release.manifest.dirty {
        return Err(ReleaseError::BuiltDirty(release.manifest.title()));
    }
    if !decided && !started {
        return Err(ReleaseError::NotStarted(release.manifest.title()));
    }
    if let Tag::Elsewhere(commit) = tag {
        return Err(SourceError::TagElsewhere {
            tag: product.version.tag(),
            commit: commit.clone(),
            expected: release.manifest.commit.clone(),
        }
        .into());
    }
    Ok(Steps {
        tag: *tag == Tag::Missing,
        record: !decided,
    })
}

/// What [`Store::approve`] did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Approval {
    /// The approved release.
    pub release: Release,
    /// Its version, whose tag stands on the release's commit now.
    pub product: Product,
    /// The tag was made now; otherwise it was there.
    pub made_tag: bool,
    /// The approval was recorded now; otherwise it was there.
    pub recorded: bool,
}

/// What [`Store::reject`] did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rejection {
    /// The rejected release.
    pub release: Release,
    /// Why, as recorded: the first rejection's reason, if there was one.
    pub reason: Reason,
    /// The rejection was recorded now; otherwise it was there.
    pub recorded: bool,
    /// What became of the current release.
    pub after: AfterRejection,
}

/// Which release is current after a rejection.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AfterRejection {
    /// The one that was: the rejected release was not current.
    Unchanged,
    /// The release before the rejected one.
    WentBack(Switch),
    /// Still the rejected one: there is none before it to go back to.
    NothingBefore,
}

impl Store {
    /// Approve release `id`: make the annotated tag of its version on the
    /// exact commit it was built from, with `notes`, then record it at `date`. Nothing is
    /// built or pushed. What is done already is left as it is, so it can be
    /// run again; a tag that is there keeps its own notes, and needs none.
    ///
    /// # Errors
    ///
    /// The release is not installed, has no version, needs a tag and has no notes, was rejected, was built
    /// from changes not committed or never started a session; another
    /// release of its version is approved; the tag stands on another commit;
    /// or Git or the store fails.
    pub fn approve(
        &self,
        id: &str,
        checkout: &Checkout,
        notes: Option<&Notes>,
        date: &str,
    ) -> Result<Approval, ReleaseError> {
        // Held through Git's part, so a rejection cannot come between.
        let _lock = self.lock()?;
        let release = self.installed(id)?;
        let product = release
            .manifest
            .product()
            .ok_or_else(|| ReleaseError::NoVersion(id.to_owned()))?;
        let standing = self.standing(&release);
        if standing == Standing::Candidate {
            self.require_open(&product)?;
        }
        let commit = checkout.require_commit(&release.manifest.commit)?;
        let tag = match checkout.tagged(product.version)? {
            None => Tag::Missing,
            Some(on) if on == commit => Tag::OnIt,
            Some(on) => Tag::Elsewhere(on),
        };
        let started = self.has_started(&release);
        let steps = steps(&release, &product, standing, started, &tag)?;
        if steps.tag {
            let notes = notes.ok_or_else(|| ReleaseError::NoNotes(release.manifest.title()))?;
            let (tag, message) = (product.version.tag(), format!("{product}\n\n{notes}"));
            checkout.git(&["tag", "-a", "-m", &message, &tag, &commit])?;
        }
        if steps.record {
            let date = date.to_owned();
            self.decide(&release, &Verdict::Approved { date })?;
        }
        Ok(Approval {
            release,
            product,
            made_tag: steps.tag,
            recorded: steps.record,
        })
    }

    /// Reject release `id`: record why at `date`, keep it out of every
    /// offer, and if it is current go back to the release before it. A
    /// release rejected already keeps its first reason, and a rollback that
    /// did not happen is made. `checkouts` are the repositories within reach
    /// ([`Checkout::holding`]; there may be none): they show whether an
    /// approval was cut short after its tag.
    ///
    /// # Errors
    ///
    /// The release is not installed, is approved, or has its tag already;
    /// or the store cannot be written.
    pub fn reject(
        &self,
        id: &str,
        reason: Reason,
        checkouts: &[Checkout],
        date: &str,
    ) -> Result<Rejection, ReleaseError> {
        let _lock = self.lock()?;
        self.recover_rollback_unlocked()?;
        let release = self.installed(id)?;
        let (reason, recorded) = match self.standing(&release) {
            Standing::Approved => {
                return Err(ReleaseError::Approved(release.manifest.title()));
            }
            Standing::Unreadable(why) => return Err(unreadable(&release, why)),
            Standing::Rejected(first) => (first, false),
            Standing::Candidate => {
                self.refuse_own_tag(&release, checkouts)?;
                let verdict = Verdict::Rejected {
                    date: date.to_owned(),
                    reason: reason.clone(),
                };
                self.decide(&release, &verdict)?;
                (reason, true)
            }
        };
        // A Live from before D108 reads only this list.
        self.skip(std::slice::from_ref(&release))?;
        let after = if self.current().as_deref() == Some(id) {
            match self.rollback_unlocked() {
                Ok(switch) => AfterRejection::WentBack(switch),
                Err(ReleaseError::Oldest(_)) => AfterRejection::NothingBefore,
                Err(error) => return Err(error),
            }
        } else {
            AfterRejection::Unchanged
        };
        Ok(Rejection {
            release,
            reason,
            recorded,
            after,
        })
    }

    /// Refuse a candidate whose version's tag stands on its commit: an
    /// approval was cut short, or the tag was made by hand, and rejecting
    /// would leave a tag on a rejected release. The tag is another release's
    /// when one of the same version is approved.
    fn refuse_own_tag(
        &self,
        release: &Release,
        checkouts: &[Checkout],
    ) -> Result<(), ReleaseError> {
        let Some(product) = release.manifest.product() else {
            return Ok(());
        };
        if let Err(ReleaseError::VersionApproved { .. }) = self.require_open(&product) {
            return Ok(());
        }
        for checkout in checkouts {
            let commit = checkout.require_commit(&release.manifest.commit)?;
            if checkout.tagged(product.version)? == Some(commit) {
                return Err(ReleaseError::TaggedCandidate {
                    title: release.manifest.title(),
                    tag: product.version.tag(),
                });
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::Manifest;

    fn candidate(dirty: bool) -> Release {
        Release {
            manifest: Manifest {
                id: "20261217-0900-6472ce2".into(),
                version: Some("0.1.2".parse().unwrap()),
                name: Some("Eden".parse().unwrap()),
                candidate: Some(1),
                source: None,
                commit: "6472ce2a2b3c4d5e6f708192a3b4c5d6e7f80912".into(),
                tag: None,
                date: "2026-12-17T09:00:00Z".into(),
                previous: None,
                dirty,
                changes: Vec::new(),
            },
            dir: PathBuf::from("/store/releases/20261217-0900-6472ce2"),
        }
    }

    /// Every standing, evidence and tag, without Git or a store.
    #[test]
    fn the_rule_of_approval() {
        let rule = |standing, started, tag| {
            let release = candidate(false);
            let product = release.manifest.product().unwrap();
            steps(&release, &product, standing, started, &tag)
        };
        let elsewhere = || Tag::Elsewhere("f".repeat(40));
        let todo = |tag, record| Steps { tag, record };

        assert_eq!(
            rule(Standing::Candidate, true, Tag::Missing).unwrap(),
            todo(true, true)
        );
        assert_eq!(
            rule(Standing::Candidate, true, Tag::OnIt).unwrap(),
            todo(false, true),
            "cut short between the tag and the record"
        );
        assert_eq!(
            rule(Standing::Approved, false, Tag::OnIt).unwrap(),
            todo(false, false),
            "run again"
        );
        assert_eq!(
            rule(Standing::Approved, false, Tag::Missing).unwrap(),
            todo(true, false),
            "another clone, without the tag"
        );
        assert!(matches!(
            rule(Standing::Candidate, false, Tag::Missing),
            Err(ReleaseError::NotStarted(_))
        ));
        for standing in [Standing::Candidate, Standing::Approved] {
            assert!(matches!(
                rule(standing, true, elsewhere()),
                Err(ReleaseError::Source(SourceError::TagElsewhere { .. }))
            ));
        }
        for tag in [Tag::Missing, Tag::OnIt, elsewhere()] {
            let rejected = Standing::Rejected("feh".parse().unwrap());
            assert!(matches!(
                rule(rejected, true, tag.clone()),
                Err(ReleaseError::Rejected { .. })
            ));
            assert!(matches!(
                rule(Standing::Unreadable("half".into()), true, tag),
                Err(ReleaseError::Verdict { .. })
            ));
        }
        let dirty = candidate(true);
        let product = dirty.manifest.product().unwrap();
        assert!(matches!(
            steps(&dirty, &product, Standing::Candidate, true, &Tag::Missing),
            Err(ReleaseError::BuiltDirty(_))
        ));
    }
}
