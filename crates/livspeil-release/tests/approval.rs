// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! `livspeil release approve` and `reject` (D108), on repositories and
//! stores in temporary folders.

#![cfg(unix)]

mod common;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::sync::Barrier;

use common::repo::{Repo, nobody};
use common::{Home, NOW, eden};
use livspeil_release::{
    AfterRejection, Approval, Git, MANIFEST_FILE, Notes, Reason, Rejection, Release, ReleaseError,
    SourceError, Standing, VERDICT_FILE,
};

/// A store with v0.1.1 current and a candidate of 0.1.2 built from `repo`'s
/// commit, then made current and started, as the owner does.
struct Seat {
    home: Home,
    repo: Repo,
    old: Release,
    new: Release,
}

fn notes() -> Notes {
    "Added\n- A menu.\n\nFixed\n- A click.".parse().unwrap()
}

impl Seat {
    fn new() -> Seat {
        let (home, repo) = (Home::new(), Repo::new());
        let old = home.old_release("05:00", "v0.1.1");
        home.store.update().unwrap();
        let commit = repo.commit("feat: something");
        let new = home
            .install(home.candidate("09:00", &eden("0.1.2"), &commit))
            .unwrap()
            .release;
        repo.commit("work goes on after the build");
        let seat = Seat {
            home,
            repo,
            old,
            new,
        };
        seat.home.store.update().unwrap();
        seat.home.store.record_start(&seat.new, NOW).unwrap();
        seat
    }

    fn approve(&self, release: &Release) -> Result<Approval, ReleaseError> {
        let checkout = self.repo.checkout();
        self.home
            .store
            .approve(release.id(), &checkout, Some(&notes()), NOW)
    }

    fn reject(&self, release: &Release, reason: &str) -> Result<Rejection, ReleaseError> {
        let checkout = self.repo.checkout();
        let reason: Reason = reason.parse().unwrap();
        self.home
            .store
            .reject(release.id(), reason, &[checkout], NOW)
    }

    fn standing(&self, release: &Release) -> Standing {
        self.home.store.standing(release)
    }

    fn current(&self) -> Option<String> {
        self.home.store.current()
    }

    fn tags(&self) -> String {
        self.repo.git(&["tag", "--list"])
    }
}

#[test]
fn r60_approving_tags_the_exact_commit_and_records_it() {
    let seat = Seat::new();
    let manifest = fs::read(seat.new.dir.join(MANIFEST_FILE)).unwrap();
    let head = seat.repo.git(&["rev-parse", "HEAD"]);
    let approval = seat.approve(&seat.new).unwrap();
    assert!(approval.made_tag && approval.recorded);
    assert_eq!(approval.product, eden("0.1.2"));
    assert_eq!(
        seat.repo.git(&["rev-parse", "v0.1.2^{commit}"]),
        seat.new.manifest.commit
    );
    assert_ne!(seat.new.manifest.commit, head, "not merely the newest");
    assert_eq!(seat.repo.git(&["cat-file", "-t", "v0.1.2"]), "tag");
    assert_eq!(
        seat.repo.git(&["tag", "--list", "--format=%(contents)"]),
        "Eden 0.1.2\n\nAdded\n- A menu.\n\nFixed\n- A click."
    );
    assert_eq!(seat.standing(&seat.new), Standing::Approved);
    assert_eq!(seat.repo.git(&["rev-parse", "HEAD"]), head);
    assert_eq!(
        fs::read(seat.new.dir.join(MANIFEST_FILE)).unwrap(),
        manifest,
        "the manifest stays as built"
    );
    // Again: nothing is left to do.
    let again = seat.approve(&seat.new).unwrap();
    assert!(!again.made_tag && !again.recorded);
    assert_eq!(seat.tags(), "v0.1.2");
}

/// R81: a tag is not changed once it is pushed, so it is not made without its
/// notes; one that is there needs none.
#[test]
fn r81_a_version_is_not_tagged_without_its_notes() {
    let seat = Seat::new();
    let (store, id, checkout) = (&seat.home.store, seat.new.id(), seat.repo.checkout());
    let error = store.approve(id, &checkout, None, NOW).unwrap_err();
    assert!(matches!(error, ReleaseError::NoNotes(_)), "{error}");
    assert_eq!(seat.tags(), "");
    assert_eq!(seat.standing(&seat.new), Standing::Candidate);
    seat.approve(&seat.new).unwrap();
    assert!(store.approve(id, &checkout, None, NOW).is_ok());
}

#[test]
fn r61_an_approval_cut_short_after_its_tag_is_finished() {
    let seat = Seat::new();
    // The record cannot be written: the tag is made, then it stops.
    let locked = fs::Permissions::from_mode(0o555);
    fs::set_permissions(&seat.new.dir, locked).unwrap();
    let cut = seat.approve(&seat.new);
    fs::set_permissions(&seat.new.dir, fs::Permissions::from_mode(0o755)).unwrap();
    let Err(error) = cut else {
        eprintln!("running as root, which writes anywhere: nothing to cut short");
        return;
    };
    assert!(matches!(error, ReleaseError::Io { .. }), "{error}");
    assert_eq!(seat.tags(), "v0.1.2");
    assert_eq!(seat.standing(&seat.new), Standing::Candidate);
    // It cannot be rejected under its tag, only finished.
    let error = seat.reject(&seat.new, "feh flickers").unwrap_err();
    assert!(
        matches!(&error, ReleaseError::TaggedCandidate { tag, .. } if tag == "v0.1.2"),
        "{error}"
    );
    let approval = seat.approve(&seat.new).unwrap();
    assert!(!approval.made_tag && approval.recorded);
    assert_eq!(seat.standing(&seat.new), Standing::Approved);
}

/// An approval that made its tag and stopped, next to another candidate
/// whose verdict does not read: that one says nothing about this tag.
#[test]
fn r61b_a_tag_cut_short_holds_whatever_another_verdict_says() {
    let seat = Seat::new();
    let commit = &seat.new.manifest.commit;
    seat.repo
        .git(&["tag", "-a", "v0.1.2", "-m", "Eden 0.1.2", commit]);
    let manifest = seat.home.candidate("10:00", &eden("0.1.2"), commit);
    let other = seat.home.install(manifest).unwrap().release;
    seat.home.write_verdict(&other, "half a ver");
    let error = seat.reject(&seat.new, "feh").unwrap_err();
    assert!(
        matches!(error, ReleaseError::TaggedCandidate { .. }),
        "{error}"
    );
    assert!(error.to_string().contains("release approve"), "{error}");
    assert_eq!(seat.standing(&seat.new), Standing::Candidate);
}

#[test]
fn r62_a_release_no_session_started_from_is_not_approved() {
    let seat = Seat::new();
    let next = seat
        .home
        .install(
            seat.home
                .candidate("10:00", &eden("0.1.2"), &seat.new.manifest.commit),
        )
        .unwrap()
        .release;
    assert!(matches!(
        seat.approve(&next),
        Err(ReleaseError::NotStarted(title)) if title == "Eden 0.1.2, candidate 2"
    ));
    assert_eq!(seat.tags(), "");
    assert_eq!(seat.standing(&next), Standing::Candidate);
}

#[test]
fn r63_a_tag_on_another_commit_is_left_alone() {
    let seat = Seat::new();
    let head = seat.repo.git(&["rev-parse", "HEAD"]);
    seat.repo.git(&["tag", "-a", "v0.1.2", "-m", "by hand"]);
    let before = seat.repo.state();
    let error = seat.approve(&seat.new).unwrap_err();
    assert!(
        matches!(
            &error,
            ReleaseError::Source(SourceError::TagElsewhere { commit, .. }) if *commit == head
        ),
        "{error}"
    );
    assert_eq!(seat.repo.state(), before);
    assert_eq!(
        seat.repo.git(&["rev-parse", "v0.1.2^{commit}"]),
        head,
        "not moved"
    );
    assert_eq!(seat.standing(&seat.new), Standing::Candidate);
    // It is not this candidate's, so it does not protect it either.
    assert!(seat.reject(&seat.new, "feh").is_ok());
}

#[test]
fn r64_git_failing_or_missing_records_nothing() {
    let seat = Seat::new();
    for git in [
        Git::at("/nonexistent/git"),
        Git::at("false"),
        nobody(), // no identity to tag as
    ] {
        let checkout = seat.repo.checkout_with(git);
        let error = seat
            .home
            .store
            .approve(seat.new.id(), &checkout, Some(&notes()), NOW)
            .unwrap_err();
        assert!(matches!(error, ReleaseError::Source(_)), "{error}");
        assert_eq!(seat.standing(&seat.new), Standing::Candidate);
        assert_eq!(seat.tags(), "");
    }
    // A repository without the commit.
    let other = Repo::new();
    let error = seat
        .home
        .store
        .approve(seat.new.id(), &other.checkout(), Some(&notes()), NOW)
        .unwrap_err();
    assert!(
        matches!(
            error,
            ReleaseError::Source(SourceError::NoSource {
                commit: Some(_),
                ..
            })
        ),
        "{error}"
    );
    assert_eq!(other.git(&["tag", "--list"]), "");
}

#[test]
fn r65_rejecting_the_current_release_goes_back() {
    let seat = Seat::new();
    let rejection = seat
        .reject(&seat.new, "feh\nstill \u{1b}[31mflickers")
        .unwrap();
    assert!(rejection.recorded);
    assert_eq!(rejection.reason.to_string(), "feh still  [31mflickers");
    assert!(matches!(
        rejection.after,
        AfterRejection::WentBack(switch) if switch.to == seat.old.id()
    ));
    assert_eq!(seat.current().as_deref(), Some(seat.old.id()));
    // Not offered again: not by this version, not by a Live from before it
    // (which reads only `skipped`), and `update` stays away.
    assert_eq!(seat.home.store.offer(&seat.old), None);
    assert!(
        seat.home
            .store
            .skipped()
            .contains(&seat.new.id().to_owned())
    );
    assert_eq!(seat.home.store.update().unwrap().to, seat.old.id());
    assert!(matches!(
        seat.approve(&seat.new),
        Err(ReleaseError::Rejected { .. })
    ));
    assert_eq!(seat.tags(), "");
    // Again: the first reason stays, and nothing else moves.
    let again = seat.reject(&seat.new, "another reason").unwrap();
    assert!(!again.recorded);
    assert_eq!(again.reason, rejection.reason);
    assert_eq!(again.after, AfterRejection::Unchanged);
    assert_eq!(seat.current().as_deref(), Some(seat.old.id()));
    // The version stays: the next build is its next candidate.
    let next = seat.home.store.next_candidate(&eden("0.1.2")).unwrap();
    assert_eq!(next, 2);
}

#[test]
fn r65b_a_rejection_cut_short_before_the_rollback_is_finished() {
    let seat = Seat::new();
    seat.home.write_verdict(
        &seat.new,
        &format!("verdict = \"rejected\"\ndate = \"{NOW}\"\nreason = \"feh\"\n"),
    );
    assert_eq!(seat.current().as_deref(), Some(seat.new.id()));
    let rejection = seat.reject(&seat.new, "feh, again").unwrap();
    assert!(matches!(rejection.after, AfterRejection::WentBack(_)));
    assert_eq!(rejection.reason.to_string(), "feh");
    assert_eq!(seat.current().as_deref(), Some(seat.old.id()));
}

#[test]
fn r66_with_nothing_before_it_a_rejected_release_stays_current() {
    let home = Home::new();
    let only = home.build("09:00", "0.1.2");
    let reason: Reason = "feh".parse().unwrap();
    let rejection = home
        .store
        .reject(only.id(), reason.clone(), &[], NOW)
        .unwrap();
    assert_eq!(rejection.after, AfterRejection::NothingBefore);
    assert!(matches!(home.store.standing(&only), Standing::Rejected(_)));
    assert_eq!(home.store.current().as_deref(), Some(only.id()));
    // The same with only rejected ones before it.
    let second = home.build("10:00", "0.1.2");
    home.store.update().unwrap();
    let rejection = home.store.reject(second.id(), reason, &[], NOW).unwrap();
    assert_eq!(rejection.after, AfterRejection::NothingBefore);
    assert_eq!(home.store.current().as_deref(), Some(second.id()));
}

#[test]
fn r67_an_approved_release_is_not_rejected() {
    let seat = Seat::new();
    seat.approve(&seat.new).unwrap();
    for release in [&seat.new, &seat.old] {
        let error = seat.reject(release, "too late").unwrap_err();
        assert!(matches!(error, ReleaseError::Approved(_)), "{error}");
        assert_eq!(seat.standing(release), Standing::Approved);
    }
    assert_eq!(seat.current().as_deref(), Some(seat.new.id()));
    assert_eq!(seat.home.store.skipped(), Vec::<String>::new());
}

#[test]
fn r68_only_one_release_of_a_version_is_approved() {
    let seat = Seat::new();
    let next = seat
        .home
        .install(
            seat.home
                .candidate("10:00", &eden("0.1.2"), &seat.new.manifest.commit),
        )
        .unwrap()
        .release;
    seat.home.store.record_start(&next, NOW).unwrap();
    seat.approve(&seat.new).unwrap();
    assert!(matches!(
        seat.approve(&next),
        Err(ReleaseError::VersionApproved { id, .. }) if id == seat.new.id()
    ));
    // The other candidate of the same commit can still be closed.
    assert!(seat.reject(&next, "not needed").unwrap().recorded);
    assert_eq!(seat.tags(), "v0.1.2");
}

#[test]
fn r69_approving_and_rejecting_at_once_leaves_one_verdict() {
    for _ in 0..8 {
        let seat = Seat::new();
        let start = Barrier::new(2);
        let (approved, rejected) = std::thread::scope(|scope| {
            let approve = scope.spawn(|| {
                start.wait();
                seat.approve(&seat.new).is_ok()
            });
            let reject = scope.spawn(|| {
                start.wait();
                seat.reject(&seat.new, "feh").is_ok()
            });
            (approve.join().unwrap(), reject.join().unwrap())
        });
        assert_ne!(approved, rejected);
        match seat.standing(&seat.new) {
            Standing::Approved => assert!(approved && seat.tags() == "v0.1.2"),
            Standing::Rejected(_) => assert!(rejected && seat.tags().is_empty()),
            other => panic!("{other:?}"),
        }
    }
}

#[test]
fn r69b_a_verdict_that_does_not_read_is_not_overwritten() {
    let seat = Seat::new();
    let path = seat.home.write_verdict(&seat.new, "verdict = \"rej");
    for error in [
        seat.approve(&seat.new).unwrap_err(),
        seat.reject(&seat.new, "feh").unwrap_err(),
    ] {
        assert!(matches!(error, ReleaseError::Verdict { .. }), "{error}");
        assert!(error.to_string().contains("move the file away"), "{error}");
    }
    assert_eq!(fs::read_to_string(&path).unwrap(), "verdict = \"rej");
    assert_eq!(seat.tags(), "");
    fs::remove_file(seat.new.dir.join(VERDICT_FILE)).unwrap();
    assert!(seat.approve(&seat.new).is_ok());
}

#[test]
fn r69c_ids_that_are_paths_or_options_name_no_release() {
    let seat = Seat::new();
    for id in ["", "..", "../releases", "-f", "a/b", "x\u{1b}[31m", "gone"] {
        let checkout = seat.repo.checkout();
        let error = seat
            .home
            .store
            .approve(id, &checkout, Some(&notes()), NOW)
            .unwrap_err();
        assert!(
            matches!(error, ReleaseError::BadId(_) | ReleaseError::Unknown(_)),
            "{error}"
        );
        assert!(!error.to_string().chars().any(char::is_control));
        let reason = "feh".parse().unwrap();
        assert!(seat.home.store.reject(id, reason, &[], NOW).is_err());
    }
}
