// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! `livspeil release bump` and finding the source it works on (D108), on
//! repositories in temporary folders.

#![cfg(unix)]

mod common;

use std::fs;
use std::path::Path;
use std::sync::Barrier;

use common::repo::{Repo, nobody, tester};
use common::{COMMIT, Home, eden};
use livspeil_release::{Checkout, Git, Raise, ReleaseError, SourceError};

fn source_error(result: Result<impl std::fmt::Debug, ReleaseError>) -> SourceError {
    match result.unwrap_err() {
        ReleaseError::Source(error) => {
            let text = error.to_string();
            assert!(
                !text.chars().any(|c| c.is_control() && c != '\n'),
                "{text:?}"
            );
            error
        }
        other => panic!("{other}"),
    }
}

#[test]
fn r40_a_bump_commits_the_version_and_nothing_else() {
    let repo = Repo::new();
    let before = repo.state();
    let bump = repo.checkout().bump(&Raise::Patch).unwrap();
    assert_eq!((bump.from, bump.to), (eden("0.1.1"), eden("0.1.2")));
    assert_eq!(bump.commit, repo.git(&["rev-parse", "HEAD"]));
    assert_eq!(repo.git(&["rev-parse", "HEAD^"]), before[0]);
    let author = repo.git(&["log", "-1", "--format=%an <%ae>"]);
    assert_eq!(
        repo.git(&["log", "-1", "--format=%B"]).trim_end(),
        format!("chore(release): Eden 0.1.2\n\nSigned-off-by: {author}")
    );
    assert_eq!(
        repo.git(&["show", "--name-only", "--format=", "HEAD"]),
        "Cargo.lock\nCargo.toml"
    );
    assert_eq!(repo.git(&["tag", "--list"]), "", "no tag");
    assert_eq!(repo.git(&["status", "--porcelain"]), "", "clean");
    assert_eq!(
        repo.read("Cargo.toml"),
        before[2].replace("version = \"0.1.1\"", "version = \"0.1.2\"")
    );
    let lock = repo.read("Cargo.lock");
    assert!(
        lock.contains("livspeil-cli\"\nversion = \"0.1.2\""),
        "{lock}"
    );
    assert!(lock.contains("strict-num\"\nversion = \"0.1.1\""), "{lock}");

    let minor = repo.checkout().bump(&Raise::Minor).unwrap();
    assert_eq!(minor.to, eden("0.2.0"));
    let major = Raise::Major("Garden".parse().unwrap());
    let major = repo.checkout().bump(&major).unwrap();
    assert_eq!(major.to.to_string(), "Garden 1.0.0");
    assert_eq!(repo.checkout().product().unwrap(), major.to);
}

#[test]
fn r41_a_dirty_tree_is_refused() {
    let repo = Repo::new();
    for file in ["Cargo.toml", "notes.txt"] {
        let text = fs::read_to_string(repo.path(file)).unwrap_or_default();
        repo.write(file, &format!("{text}# edited\n"));
        let before = repo.state();
        assert!(matches!(
            source_error(repo.checkout().bump(&Raise::Patch)),
            SourceError::DirtyTree(_) | SourceError::VersionFilesChanged(_)
        ));
        assert_eq!(repo.state(), before, "{file}");
        repo.commit(file);
    }
}

#[test]
fn r42_a_detached_head_is_refused() {
    let repo = Repo::new();
    repo.git(&["checkout", "--quiet", "--detach"]);
    let before = repo.state();
    assert!(matches!(
        source_error(repo.checkout().bump(&Raise::Patch)),
        SourceError::Detached(_)
    ));
    assert_eq!(repo.state(), before);
}

#[test]
fn r43_a_commit_git_refuses_puts_the_files_back() {
    // Nobody to commit as.
    let repo = Repo::new();
    let before = repo.state();
    assert!(matches!(
        source_error(repo.checkout_with(nobody()).bump(&Raise::Patch)),
        SourceError::Git { command, .. } if command == "commit"
    ));
    assert_eq!(repo.state(), before);
    // A hook that says no, with an escape sequence.
    repo.hook(
        "pre-commit",
        "printf 'no \\033]0;title\\007 way\\n' >&2; exit 1",
    );
    let error = source_error(repo.checkout().bump(&Raise::Patch));
    assert!(error.to_string().contains("way"), "{error}");
    assert_eq!(repo.state(), before);
}

#[test]
fn r44_two_bumps_at_once_never_lose_one() {
    let repo = Repo::new();
    let start = Barrier::new(4);
    let done: usize = std::thread::scope(|scope| {
        let bumps: Vec<_> = (0..4)
            .map(|_| {
                let (repo, start) = (&repo, &start);
                scope.spawn(move || {
                    start.wait();
                    match repo.checkout().bump(&Raise::Patch) {
                        Ok(_) => 1,
                        Err(ReleaseError::Source(SourceError::BumpRunning(_))) => 0,
                        Err(error) => panic!("{error}"),
                    }
                })
            })
            .collect();
        bumps.into_iter().map(|bump| bump.join().unwrap()).sum()
    });
    assert!(done >= 1);
    let product = repo.checkout().product().unwrap();
    assert_eq!(product, eden(&format!("0.1.{}", 1 + done)));
    let commits = repo.git(&["rev-list", "--count", "HEAD"]);
    assert_eq!(commits, (1 + done).to_string());
    assert_eq!(repo.git(&["status", "--porcelain"]), "");
}

#[test]
fn r45_the_source_is_the_folders_else_the_one_recorded() {
    let home = Home::new();
    let (here, recorded) = (Repo::new(), Repo::new());
    let mut release = home.candidate("09:00", &eden("0.1.2"), &recorded.commit("built"));
    release.source = Some(recorded.root.clone());
    let find = |cwd: &Path, release| {
        Checkout::find(&tester(), cwd, release).map(|checkout| checkout.root().to_owned())
    };
    fs::create_dir(recorded.path("docs")).unwrap();
    // The checkout the command is run in, from any folder of it.
    assert_eq!(
        find(&recorded.path("docs"), Some(&release)).unwrap(),
        recorded.root
    );
    assert_eq!(find(&here.root, None).unwrap(), here.root);
    // One without the release's commit, and no repository: the recorded one.
    for cwd in [&here.root, home.path()] {
        assert_eq!(find(cwd, Some(&release)).unwrap(), recorded.root);
    }
}

#[test]
fn r45b_without_the_source_a_developer_command_says_so() {
    let home = Home::new();
    let other = Repo::new();
    other.write("Cargo.toml", "[workspace.package]\nrepository = \"x\"\n");
    let odd = Repo::named("a\u{1b}[31mred\nline");
    let mut release = home.candidate("09:00", &eden("0.1.2"), COMMIT);
    for source in [
        None,
        Some(home.path().join("gone")),
        Some(other.root.clone()),
        Some(odd.root.clone()),
        Some("/dev/null".into()),
    ] {
        release.source = source;
        let error = source_error(Checkout::find(&tester(), home.path(), Some(&release)));
        assert!(matches!(error, SourceError::NoSource { .. }), "{error:?}");
        let text = error.to_string();
        assert!(text.contains("developer command"), "{text}");
        assert!(text.contains(COMMIT), "{text}");
    }
    assert!(matches!(
        source_error(Checkout::find(&tester(), home.path(), None)),
        SourceError::NoSource { commit: None, .. }
    ));
}

#[test]
fn r46_without_git_a_developer_command_says_so() {
    let repo = Repo::new();
    let before = repo.state();
    let git = Git::at("/nonexistent/git");
    assert_eq!(
        source_error(repo.checkout_with(git.clone()).bump(&Raise::Patch)),
        SourceError::GitMissing
    );
    let release = Home::new().candidate("09:00", &eden("0.1.2"), COMMIT);
    assert_eq!(
        source_error(Checkout::find(&git, &repo.root, Some(&release))),
        SourceError::GitMissing
    );
    assert_eq!(repo.state(), before);
    // One that always fails.
    assert!(matches!(
        source_error(repo.checkout_with(Git::at("false")).bump(&Raise::Patch)),
        SourceError::Git { .. }
    ));
    assert_eq!(repo.state(), before);
}

#[test]
fn r47_a_hostile_folder_name_reaches_no_shell() {
    let name = "-x; touch pwned; $(touch pwned) `touch pwned`\n\"'";
    let repo = Repo::named(name);
    let bump = repo.checkout().bump(&Raise::Patch).unwrap();
    assert_eq!(bump.to, eden("0.1.2"));
    assert!(!repo.path("pwned").exists());
    assert!(!Path::new("pwned").exists());
}

/// Nothing but the version's files is changed: a bump that died half way.
#[test]
fn r48_an_interrupted_bump_says_how_to_undo_it() {
    let repo = Repo::new();
    let before = repo.state();
    let bump = |name: &str| {
        let text = repo.read(name).replacen("0.1.1", "0.1.2", 1);
        repo.write(name, &text);
    };
    for files in [&["Cargo.toml"][..], &["Cargo.toml", "Cargo.lock"]] {
        files.iter().for_each(|name| bump(name));
        let said = source_error(repo.checkout().bump(&Raise::Patch)).to_string();
        let undo = "git restore --staged --worktree Cargo.toml Cargo.lock";
        assert!(said.contains(undo), "{said}");
        repo.git(&undo.split(' ').skip(1).collect::<Vec<_>>());
        assert_eq!(repo.state(), before, "the advice undoes it");
    }
    // With other changes about, undoing is not the advice.
    bump("Cargo.toml");
    repo.write("notes.txt", "mine");
    let said = source_error(repo.checkout().bump(&Raise::Patch)).to_string();
    assert!(!said.contains("git restore"), "{said}");
}

#[test]
fn r49_a_failed_restore_does_not_hide_why_git_refused() {
    use std::os::unix::fs::PermissionsExt;
    let repo = Repo::new();
    repo.hook(
        "pre-commit",
        "chmod 555 .; echo 'the hook says no' >&2; exit 1",
    );
    let result = repo.checkout().bump(&Raise::Patch);
    fs::set_permissions(&repo.root, fs::Permissions::from_mode(0o755)).unwrap();
    if repo.git(&["status", "--porcelain"]).is_empty() {
        eprintln!("running as root, which writes anywhere: the restore worked");
        return;
    }
    let said = source_error(result).to_string();
    assert!(said.contains("the hook says no"), "{said}");
    assert!(said.contains("git restore"), "{said}");
}

#[test]
fn r49b_a_hook_that_adds_to_the_commit_is_reported() {
    let repo = Repo::new();
    repo.hook(
        "pre-commit",
        "echo generated > generated.txt; git add generated.txt",
    );
    let said = source_error(repo.checkout().bump(&Raise::Patch)).to_string();
    assert!(said.contains("generated.txt"), "{said}");
    let head = repo.git(&["rev-parse", "HEAD"]);
    assert!(said.contains(&head), "which commit: {said}");
}
