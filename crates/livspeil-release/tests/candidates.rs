// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! What `make release` checks and records (D108), without the build, on
//! repositories and stores in temporary folders.

#![cfg(unix)]

mod common;

use std::fs;

use common::repo::{Repo, tester};
use common::{Home, NOW, eden};
use livspeil_release::{
    Build, Checkout, Git, Raise, Release, ReleaseError, SourceError, Store, VERDICT_FILE,
};

const LATER: &str = "2026-12-18T10:00:00Z";

/// `make release` with a build that takes no time.
fn make(home: &Home, repo: &Repo, date: &str) -> Result<Release, ReleaseError> {
    let checkout = repo.checkout();
    let build = Build::start(&checkout, &home.store)?;
    let manifest = build.finish(&checkout, &home.store, date)?;
    Ok(home.install(manifest)?.release)
}

#[test]
fn r50_a_candidate_says_what_it_is_and_needs_no_tag() {
    let (home, repo) = (Home::new(), Repo::new());
    repo.checkout().bump(&Raise::Patch).unwrap();
    let head = repo.git(&["rev-parse", "HEAD"]);
    let before = repo.state();
    let first = make(&home, &repo, NOW).unwrap();
    let manifest = &first.manifest;
    assert_eq!(manifest.title(), "Eden 0.1.2, candidate 1");
    assert_eq!(manifest.commit, head);
    assert_eq!(manifest.source.as_deref(), Some(repo.root.as_path()));
    assert_eq!(manifest.tag, None);
    assert_eq!(
        manifest.changes,
        ["chore(release): Eden 0.1.2", "the first"]
    );
    assert_eq!(repo.state(), before, "the repository is only read");

    let fix = repo.commit("fix: feh");
    let second = make(&home, &repo, LATER).unwrap();
    assert_eq!(second.manifest.title(), "Eden 0.1.2, candidate 2");
    assert_eq!(second.manifest.commit, fix);
    assert_eq!(second.manifest.previous.as_deref(), Some(first.id()));
    assert_eq!(second.manifest.changes, ["fix: feh"]);
}

#[test]
fn r51_a_dirty_tree_gives_no_candidate() {
    let (home, repo) = (Home::new(), Repo::new());
    repo.write("new.txt", "not committed");
    assert!(matches!(
        make(&home, &repo, NOW),
        Err(ReleaseError::Source(SourceError::DirtyTree(_)))
    ));
    assert!(home.store.releases().is_empty());
}

#[test]
fn r52_an_approved_or_tagged_version_says_to_bump() {
    // Tagged, annotated or not, here or on another commit.
    for annotate in [true, false] {
        let (home, repo) = (Home::new(), Repo::new());
        let tagged = repo.git(&["rev-parse", "HEAD"]);
        match annotate {
            true => repo.git(&["tag", "-a", "v0.1.1", "-m", "Eden 0.1.1"]),
            false => repo.git(&["tag", "v0.1.1"]),
        };
        for _ in 0..2 {
            let error = make(&home, &repo, NOW).unwrap_err();
            assert!(error.to_string().contains("release bump"), "{error}");
            assert!(
                matches!(
                    &error,
                    ReleaseError::Source(SourceError::VersionTagged { commit, .. })
                        if *commit == tagged
                ),
                "{error}"
            );
            repo.commit("more");
        }
        // Tags that only look like it are none of its business.
        repo.checkout().bump(&Raise::Patch).unwrap();
        repo.git(&["tag", "v0.1.2-rc1"]);
        repo.git(&["tag", "v0.1.2/x"]);
        assert!(make(&home, &repo, NOW).is_ok());
    }
    // Approved in the store, with no tag in this clone.
    let (home, repo) = (Home::new(), Repo::new());
    home.old_release("05:00", "v0.1.1");
    assert!(matches!(
        make(&home, &repo, NOW),
        Err(ReleaseError::VersionApproved { .. })
    ));
}

#[test]
fn r53_a_checkout_that_changes_during_the_build_gives_no_candidate() {
    let (home, repo) = (Home::new(), Repo::new());
    let checkout = repo.checkout();
    let build = Build::start(&checkout, &home.store).unwrap();
    repo.write("new.txt", "saved during the build");
    assert!(matches!(
        build.clone().finish(&checkout, &home.store, NOW),
        Err(ReleaseError::Source(SourceError::DirtyTree(_)))
    ));
    repo.commit("committed during the build");
    assert!(matches!(
        build.finish(&checkout, &home.store, NOW),
        Err(ReleaseError::Source(SourceError::Moved(_)))
    ));
}

#[test]
fn r54_two_builds_at_once_are_two_candidates() {
    let home = Home::new();
    let (one, two) = (Repo::new(), Repo::new());
    two.commit("another");
    let start = |repo: &Repo| Build::start(&repo.checkout(), &home.store).unwrap();
    let finish =
        |build: Build, repo: &Repo| build.finish(&repo.checkout(), &home.store, NOW).unwrap();
    let builds = (start(&one), start(&two));
    let manifests = (finish(builds.0, &one), finish(builds.1, &two));
    let candidate = |manifest| home.install(manifest).unwrap().release.manifest.candidate;
    assert_eq!(candidate(manifests.0), Some(1));
    assert_eq!(candidate(manifests.1), Some(2));
}

#[test]
fn r55_a_version_approved_during_the_build_takes_no_more() {
    let (home, repo) = (Home::new(), Repo::new());
    let first = make(&home, &repo, NOW).unwrap();
    let checkout = repo.checkout();
    let build = Build::start(&checkout, &home.store).unwrap();
    fs::write(
        first.dir.join(VERDICT_FILE),
        format!("verdict = \"approved\"\ndate = \"{NOW}\"\n"),
    )
    .unwrap();
    let manifest = build.finish(&checkout, &home.store, LATER).unwrap();
    assert!(matches!(
        home.install(manifest),
        Err(ReleaseError::VersionApproved { product, .. }) if product == eden("0.1.1")
    ));
}

#[test]
fn r56_a_failing_git_gives_no_candidate() {
    let repo = Repo::new();
    let store = Store::new(repo.path("store"));
    for (git, missing) in [
        (Git::at("/nonexistent/git"), true),
        (Git::at("/bin/false"), false),
    ] {
        let checkout = Checkout::enclosing(git, &repo.root).unwrap();
        let Err(ReleaseError::Source(error)) = Build::start(&checkout, &store) else {
            panic!("started");
        };
        assert_eq!(error == SourceError::GitMissing, missing, "{error}");
    }
    // A tag that is not a commit, on the version: still taken.
    let blob = repo.git(&["hash-object", "-w", "Cargo.toml"]);
    repo.git(&["tag", "v0.1.1", &blob]);
    let checkout = Checkout::enclosing(tester(), &repo.root).unwrap();
    assert!(matches!(
        Build::start(&checkout, &store),
        Err(ReleaseError::Source(SourceError::VersionTagged { .. }))
    ));
}
