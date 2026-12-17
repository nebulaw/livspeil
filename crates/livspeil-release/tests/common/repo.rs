// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! A Git repository in a temporary folder that says it is Livspeil's. Git
//! reads no configuration but its own: never the owner's.

use std::fs;
use std::path::PathBuf;
use std::process::Command;

use livspeil_release::{Checkout, Git};

const IDENTITY: [(&str, &str); 4] = [
    ("GIT_AUTHOR_NAME", "Test"),
    ("GIT_AUTHOR_EMAIL", "test@example.org"),
    ("GIT_COMMITTER_NAME", "Test"),
    ("GIT_COMMITTER_EMAIL", "test@example.org"),
];

/// Git without anyone's configuration, and without an identity.
pub fn nobody() -> Git {
    Git::default()
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .env("GIT_CONFIG_COUNT", "1")
        .env("GIT_CONFIG_KEY_0", "user.useConfigOnly")
        .env("GIT_CONFIG_VALUE_0", "true")
}

/// The same with an identity of its own.
pub fn tester() -> Git {
    IDENTITY
        .iter()
        .fold(nobody(), |git, (key, value)| git.env(*key, *value))
}

pub struct Repo {
    _dir: tempfile::TempDir,
    pub root: PathBuf,
}

impl Repo {
    /// Livspeil at Eden 0.1.1, with one commit.
    pub fn new() -> Repo {
        Repo::named("livspeil")
    }

    /// The same in a folder called `name`.
    pub fn named(name: &str) -> Repo {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join(name);
        fs::create_dir(&root).unwrap();
        let repo = Repo { _dir: dir, root };
        repo.write(
            "Cargo.toml",
            &format!(
                "[workspace]\nmembers = [\"crates/*\"]\n\n[workspace.package]\n\
                 version = \"0.1.1\"\nrepository = \"{}\"\n\n\
                 [workspace.metadata.livspeil]\nname = \"Eden\"\n",
                env!("CARGO_PKG_REPOSITORY")
            ),
        );
        repo.write(
            "Cargo.lock",
            "version = 4\n\n[[package]]\nname = \"livspeil-cli\"\nversion = \"0.1.1\"\n\n\
             [[package]]\nname = \"strict-num\"\nversion = \"0.1.1\"\nsource = \"registry\"\n",
        );
        repo.git(&["init", "--quiet", "--initial-branch=main"]);
        repo.commit("the first");
        repo
    }

    pub fn path(&self, name: &str) -> PathBuf {
        self.root.join(name)
    }

    pub fn write(&self, name: &str, text: &str) {
        fs::write(self.path(name), text).unwrap();
    }

    pub fn read(&self, name: &str) -> String {
        fs::read_to_string(self.path(name)).unwrap()
    }

    /// Commit everything; the commit's id.
    pub fn commit(&self, message: &str) -> String {
        self.git(&["add", "--all"]);
        self.git(&["commit", "--quiet", "--allow-empty", "-m", message]);
        self.git(&["rev-parse", "HEAD"])
    }

    /// Run Git in the repository, which has to work.
    pub fn git(&self, args: &[&str]) -> String {
        let output = Command::new("git")
            .arg("-C")
            .arg(&self.root)
            .args(args)
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_INDEX_FILE")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_SYSTEM", "/dev/null")
            .envs(IDENTITY)
            .output()
            .unwrap();
        assert!(output.status.success(), "git {args:?}: {output:?}");
        String::from_utf8(output.stdout)
            .unwrap()
            .trim_end()
            .to_owned()
    }

    pub fn checkout(&self) -> Checkout {
        self.checkout_with(tester())
    }

    pub fn checkout_with(&self, git: Git) -> Checkout {
        Checkout::enclosing(git, &self.root).unwrap()
    }

    /// A hook that runs `script`.
    pub fn hook(&self, name: &str, script: &str) {
        use std::os::unix::fs::PermissionsExt;
        let path = self.path(".git/hooks").join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, format!("#!/bin/sh\n{script}\n")).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    }

    /// What a refused command must leave alone: the commit, the tags, the
    /// files and whether anything is not committed.
    pub fn state(&self) -> [String; 5] {
        [
            self.git(&["rev-parse", "HEAD"]),
            self.git(&["tag", "--list"]),
            self.read("Cargo.toml"),
            self.read("Cargo.lock"),
            self.git(&["status", "--porcelain"]),
        ]
    }
}
