// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The release commands as they are typed (D108). Each run has a home, a
//! store and a repository in temporary folders and none of the owner's
//! environment, Git configuration included.

#![cfg(unix)]

#[path = "../../livspeil-release/tests/common/mod.rs"]
mod common;

use std::path::Path;
use std::process::{Command, Output};

use common::repo::Repo;
use common::{Home, NOW, eden};
use livspeil_release::{Release, Standing};

/// `livspeil <args>` in `cwd`, on `home`'s store.
fn livspeil(home: &Home, cwd: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_livspeil"))
        .args(args)
        .current_dir(cwd)
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("HOME", home.path())
        .env("XDG_DATA_HOME", home.path().join("share"))
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .env("GIT_AUTHOR_NAME", "Test")
        .env("GIT_AUTHOR_EMAIL", "test@example.org")
        .env("GIT_COMMITTER_NAME", "Test")
        .env("GIT_COMMITTER_EMAIL", "test@example.org")
        .output()
        .unwrap()
}

/// What it printed when it worked.
fn ok(output: Output) -> String {
    assert!(output.status.success(), "{output:?}");
    plain(&output.stdout)
}

/// What it complained about when it did not.
fn refused(output: Output) -> String {
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    plain(&output.stderr)
}

/// `bytes` as text with nothing in it that a terminal acts on.
fn plain(bytes: &[u8]) -> String {
    let text = String::from_utf8(bytes.to_vec()).unwrap();
    let raw = |c: char| c.is_control() && c != '\n';
    assert!(!text.chars().any(raw), "{text:?}");
    text
}

/// A store with v0.1.1 and, current and started, Eden 0.1.2, candidate 1
/// built from `repo`.
fn seat() -> (Home, Repo, Release) {
    let (home, repo) = (Home::new(), Repo::new());
    home.old_release("05:00", "v0.1.1");
    home.store.update().unwrap();
    let mut manifest = home.candidate("09:00", &eden("0.1.2"), &repo.commit("built"));
    manifest.source = Some(repo.root.clone());
    let release = home.install(manifest).unwrap().release;
    home.store.update().unwrap();
    home.store.record_start(&release, NOW).unwrap();
    (home, repo, release)
}

#[test]
fn r70_bump_commits_in_the_checkout_it_is_run_in() {
    let (home, repo) = (Home::new(), Repo::new());
    let out = ok(livspeil(&home, &repo.root, &["release", "bump", "patch"]));
    assert!(out.contains("Eden 0.1.1 is now Eden 0.1.2."), "{out}");
    assert_eq!(
        repo.git(&["log", "-1", "--format=%s"]),
        "chore(release): Eden 0.1.2"
    );
    assert_eq!(repo.git(&["tag", "--list"]), "");
    let out = ok(livspeil(
        &home,
        &repo.root,
        &["release", "bump", "major", "--name", "Garden"],
    ));
    assert!(out.contains("is now Garden 1.0.0."), "{out}");

    let before = repo.state();
    for bad in [
        &["release", "bump"][..],
        &["release", "bump", "major"],
        &["release", "bump", "patch", "--name", "Garden"],
        &["release", "bump", "major", "--name", "\u{1b}[31m-m"],
    ] {
        let output = livspeil(&home, &repo.root, bad);
        assert_eq!(output.status.code(), Some(2), "{bad:?}");
        plain(&output.stderr);
    }
    assert_eq!(repo.state(), before);
}

#[test]
fn r71_approve_finds_the_source_the_release_was_built_from() {
    let (home, repo, release) = seat();
    // Run from a folder that is no repository at all.
    let out = ok(livspeil(&home, home.path(), &["release", "approve"]));
    assert!(
        out.contains("Eden 0.1.2, candidate 1 is approved."),
        "{out}"
    );
    assert!(out.contains("v0.1.2 is now on"), "{out}");
    assert_eq!(
        repo.git(&["rev-parse", "v0.1.2^{commit}"]),
        release.manifest.commit
    );
    let out = ok(livspeil(&home, home.path(), &["release", "approve"]));
    assert!(out.contains("approved already"), "{out}");
    let out = refused(livspeil(&home, home.path(), &["release", "reject", "feh"]));
    assert!(out.contains("is approved"), "{out}");
}

#[test]
fn r72_without_the_source_approve_and_bump_change_nothing() {
    let (home, repo, release) = seat();
    let gone = repo.root.with_file_name("moved");
    std::fs::rename(&repo.root, gone).unwrap();
    for args in [&["release", "approve"][..], &["release", "bump", "patch"]] {
        let out = refused(livspeil(&home, home.path(), args));
        assert!(out.contains("developer command"), "{out}");
        assert!(out.contains("nothing was changed"), "{out}");
    }
    assert_eq!(home.store.standing(&release), Standing::Candidate);
    // Rejecting needs no source.
    ok(livspeil(&home, home.path(), &["release", "reject", "feh"]));
}

#[test]
fn r73_reject_says_why_and_goes_back() {
    let (home, repo, release) = seat();
    // An id alone is a forgotten reason, not a reason.
    let output = livspeil(&home, &repo.root, &["release", "reject", release.id()]);
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert_eq!(home.store.standing(&release), Standing::Candidate);

    let reason = "feh \u{1b}]0;pwned\u{7}\nstill flickers; $(touch pwned)";
    let out = ok(livspeil(&home, &repo.root, &["release", "reject", reason]));
    assert!(
        out.contains("Eden 0.1.2, candidate 1 is rejected: feh"),
        "{out}"
    );
    assert!(out.contains("Current: Livspeil 0.1.1"), "{out}");
    assert!(!repo.path("pwned").exists());
    let Standing::Rejected(kept) = home.store.standing(&release) else {
        panic!("not rejected");
    };
    assert!(kept.to_string().ends_with("still flickers; $(touch pwned)"));
    assert_eq!(repo.git(&["tag", "--list"]), "");
    let out = refused(livspeil(
        &home,
        &repo.root,
        &["release", "approve", release.id()],
    ));
    assert!(out.contains("was rejected: feh"), "{out}");
}
