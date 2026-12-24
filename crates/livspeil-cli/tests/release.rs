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

/// The notes of an approval, as typed.
const NOTES: &str = "Added\n- A menu.";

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
    let out = ok(livspeil(
        &home,
        home.path(),
        &["release", "approve", "--notes", NOTES],
    ));
    assert!(
        out.contains("Eden 0.1.2, candidate 1 is approved."),
        "{out}"
    );
    assert!(out.contains("v0.1.2 is now on"), "{out}");
    assert_eq!(
        repo.git(&["rev-parse", "v0.1.2^{commit}"]),
        release.manifest.commit
    );
    assert_eq!(
        repo.git(&["tag", "--list", "--format=%(contents)"]),
        format!("Eden 0.1.2\n\n{NOTES}")
    );
    let out = ok(livspeil(&home, home.path(), &["release", "approve"]));
    assert!(out.contains("approved already"), "{out}");
    let out = refused(livspeil(&home, home.path(), &["release", "reject", "feh"]));
    assert!(out.contains("is approved"), "{out}");
}

/// R82: notes that are missing or not in the format tag nothing.
#[test]
fn r82_approve_without_proper_notes_changes_nothing() {
    let (home, repo, release) = seat();
    for (args, why) in [
        (&["release", "approve"][..], "--notes"),
        (&["release", "approve", "--notes"], "needs the notes"),
        (
            &["release", "approve", "--notes", "It is better."],
            "neither",
        ),
        (&["release", "approve", "--note", NOTES], "unexpected"),
    ] {
        let out = livspeil(&home, &repo.root, args);
        assert!(!out.status.success(), "{args:?}");
        let said = plain(&out.stderr);
        assert!(said.contains(why), "{args:?}: {said}");
    }
    assert_eq!(repo.git(&["tag", "--list"]), "");
    assert_eq!(home.store.standing(&release), Standing::Candidate);
}

/// Asking how a command works never runs it: no tag, no new version.
#[test]
fn asking_for_help_approves_and_bumps_nothing() {
    let (home, repo, release) = seat();
    let before = repo.state();
    for command in ["approve", "bump", "reject"] {
        for flag in ["--help", "-h"] {
            let out = ok(livspeil(&home, &repo.root, &["release", command, flag]));
            assert!(out.contains("USAGE"), "{out}");
        }
    }
    assert_eq!(repo.state(), before);
    assert_eq!(home.store.standing(&release), Standing::Candidate);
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

#[test]
fn r74_releases_are_shown_by_name_with_their_standing() {
    let (home, repo, first) = seat();
    let cwd = home.path();
    ok(livspeil(&home, cwd, &["release", "reject", "feh flickers"]));
    let next = home.candidate("10:00", &eden("0.1.2"), &first.manifest.commit);
    let second = home.install(next).unwrap().release;

    let list = ok(livspeil(&home, cwd, &["releases"]));
    let line = |id: &str| {
        let line = list.lines().find(|line| line.contains(id));
        line.unwrap_or_else(|| panic!("no {id} in {list}"))
    };
    let old = line("a850ac5");
    assert!(old.starts_with("Livspeil 0.1.1 "), "{old}");
    assert!(old.ends_with("current, approved"), "{old}");
    let rejected = line(first.id());
    assert!(
        rejected.starts_with("Eden 0.1.2, candidate 1 "),
        "{rejected}"
    );
    assert!(rejected.ends_with("rejected: feh flickers"), "{rejected}");
    assert!(line(second.id()).starts_with("Eden 0.1.2, candidate 2 "));
    assert!(
        list.ends_with("`livspeil update` makes Eden 0.1.2, candidate 2 current.\n"),
        "{list}"
    );

    let one = ok(livspeil(&home, cwd, &["release", first.id()]));
    assert!(
        one.starts_with("Eden 0.1.2, candidate 1 (rejected: feh flickers)\n"),
        "{one}"
    );
    let out = ok(livspeil(&home, cwd, &["update"]));
    assert!(out.contains("Current: Eden 0.1.2, candidate 2 ("), "{out}");
    home.store.record_start(&second, NOW).unwrap();
    ok(livspeil(
        &home,
        &repo.root,
        &["release", "approve", "--notes", NOTES],
    ));
    let one = ok(livspeil(&home, cwd, &["release", second.id()]));
    assert!(
        one.starts_with("Eden 0.1.2, candidate 2 (current, approved)\n"),
        "{one}"
    );
}

/// The command installed in a release speaks for that release.
#[test]
fn r75_an_installed_command_says_which_release_it_is() {
    let home = Home::new();
    std::fs::copy(env!("CARGO_BIN_EXE_livspeil"), home.path().join("livspeil")).unwrap();
    let release = home.build("09:00", "0.1.2");
    let run = |args: &[&str]| {
        let output = Command::new(release.bin("livspeil"))
            .args(args)
            .env_clear()
            .output()
            .unwrap();
        ok(output)
    };
    for args in [&[][..], &["version"], &["release"]] {
        let out = run(args);
        assert!(
            out.starts_with("Eden 0.1.2, candidate 1 (current)\n"),
            "{args:?}: {out}"
        );
    }
    assert!(run(&["version"]).contains(release.id()));
}

#[test]
fn r76_the_help_lists_the_developer_commands_apart() {
    let home = Home::new();
    let help = ok(livspeil(&home, home.path(), &["--help"]));
    let developer = help.split("DEVELOPER COMMANDS").nth(1).unwrap();
    for command in ["release bump", "release approve", "release reject"] {
        assert!(developer.contains(command), "{command}");
    }
}

/// Two candidates of Eden 0.1.2 that were both used, the second current.
#[cfg(target_os = "linux")]
fn two_candidates() -> (Home, Repo, Release, Release) {
    let (home, repo, first) = seat();
    let mut manifest = home.candidate("10:00", &eden("0.1.2"), &repo.commit("more"));
    manifest.source = Some(repo.root.clone());
    let second = home.install(manifest).unwrap().release;
    home.store.record_start(&second, NOW).unwrap();
    home.store.update().unwrap();
    (home, repo, first, second)
}

/// A process that runs as `release`'s Live, as far as the store can tell: a
/// copy of `sleep` in its place. Stopped when dropped.
#[cfg(target_os = "linux")]
struct Running(std::process::Child);

#[cfg(target_os = "linux")]
impl Running {
    fn start(release: &Release) -> Running {
        // Copied by another process: a file this one still had open for
        // writing in a forked child could not be run.
        let live = release.bin("livspeil-live");
        let copied = Command::new("cp")
            .args(["/usr/bin/sleep".as_ref(), live.as_os_str()])
            .status();
        assert!(copied.unwrap().success());
        Running(Command::new(live).arg("60").spawn().unwrap())
    }
}

#[cfg(target_os = "linux")]
impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[cfg(target_os = "linux")]
#[test]
fn r77_without_an_id_a_session_on_another_release_is_not_guessed_about() {
    let (home, repo, first, second) = two_candidates();
    let session = Running::start(&first);
    for args in [
        &["release", "reject", "feh flickers"][..],
        &["release", "approve"],
    ] {
        let out = refused(livspeil(&home, &repo.root, args));
        for release in [&first, &second] {
            assert!(out.contains(&release.manifest.title()), "{out}");
            assert!(out.contains(release.id()), "{out}");
        }
    }
    for release in [&first, &second] {
        assert_eq!(home.store.standing(release), Standing::Candidate);
    }
    assert_eq!(repo.git(&["tag", "--list"]), "");
    // Named, it is clear which one is meant.
    let named = ["release", "reject", first.id(), "feh flickers"];
    ok(livspeil(&home, &repo.root, &named));
    assert_eq!(home.store.standing(&second), Standing::Candidate);
    drop(session);
    // A session on the current release is what the owner sees.
    let _session = Running::start(&second);
    ok(livspeil(
        &home,
        &repo.root,
        &["release", "approve", "--notes", NOTES],
    ));
    assert_eq!(home.store.standing(&second), Standing::Approved);
}

#[test]
fn r78_a_mistyped_id_is_not_taken_for_the_reason() {
    let (home, repo, release) = seat();
    for word in [
        "20261217-0900-6472ce3",
        " 20261217-0900-6472ce2 ",
        "20261217-0900",
        "20261217_0900_6472ce2",
        "2026121-0900-6472ce2-dirty",
        &release.manifest.commit[..10],
        "v0.1.2",
        "0.1.2",
    ] {
        let output = livspeil(&home, &repo.root, &["release", "reject", word]);
        assert_eq!(output.status.code(), Some(2), "{word}: {output:?}");
        let said = plain(&output.stderr);
        assert!(said.contains("reason"), "{said}");
        assert_eq!(home.store.standing(&release), Standing::Candidate);
    }
    // Short reasons are reasons, with numbers too.
    let out = ok(livspeil(
        &home,
        &repo.root,
        &["release", "reject", "165hz-flicker"],
    ));
    assert!(out.contains("rejected: 165hz-flicker"), "{out}");
}

#[test]
fn r79_going_back_to_a_release_nobody_started_says_so() {
    for command in [&["rollback"][..], &["release", "reject", "feh"]] {
        let home = Home::new();
        home.build("09:00", "0.1.2");
        let untried = home.build("09:30", "0.1.2");
        home.build("10:00", "0.1.2");
        home.store.update().unwrap();
        let out = ok(livspeil(&home, home.path(), command));
        assert_eq!(home.store.current().as_deref(), Some(untried.id()));
        assert!(out.contains("No session has started from it"), "{out}");
    }
    let (home, _repo, _) = seat();
    let out = ok(livspeil(&home, home.path(), &["rollback"]));
    assert!(!out.contains("No session has started"), "{out}");
}

/// The tag is in the repository the release was built from, and the command
/// is run in another clone that does not have it.
#[test]
fn r80_reject_sees_a_tag_cut_short_from_any_clone() {
    let (home, repo, release) = seat();
    let clone = home.path().join("clone");
    repo.git(&["clone", "--quiet", ".", clone.to_str().unwrap()]);
    repo.git(&["tag", "v0.1.2", &release.manifest.commit]);
    let out = refused(livspeil(&home, &clone, &["release", "reject", "feh"]));
    assert!(out.contains("v0.1.2"), "{out}");
    assert!(out.contains("livspeil release approve"), "{out}");
    assert_eq!(home.store.standing(&release), Standing::Candidate);
}
