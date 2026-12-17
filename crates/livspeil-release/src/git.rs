// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! [`Git`]: the one place that runs `git`. Arguments go to the program as
//! they are, never through a shell; it never asks a question; and what it
//! says is made safe to show.

use std::ffi::OsString;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use crate::text::one_line;
use crate::{ReleaseError, SourceError};

/// Variables that point Git at another repository than the folder it is run
/// in (a Git hook sets them, for one).
const REDIRECTS: [&str; 8] = [
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_COMMON_DIR",
    "GIT_OBJECT_DIRECTORY",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_NAMESPACE",
    "GIT_PREFIX",
];

/// The most of Git's own words an error repeats, in characters.
const MAX_MESSAGE: usize = 600;

/// How to run Git.
#[derive(Clone, Debug)]
pub struct Git {
    program: PathBuf,
    env: Vec<(OsString, OsString)>,
}

impl Default for Git {
    /// The `git` in `PATH`.
    fn default() -> Git {
        Git::at("git")
    }
}

impl Git {
    /// The Git at `program`.
    pub fn at(program: impl Into<PathBuf>) -> Git {
        Git {
            program: program.into(),
            env: Vec::new(),
        }
    }

    /// Run it with `key` set to `value`.
    #[must_use]
    pub fn env(mut self, key: impl Into<OsString>, value: impl Into<OsString>) -> Git {
        self.env.push((key.into(), value.into()));
        self
    }

    /// Run `git <args>` in `dir`, whatever it answers.
    pub(crate) fn run(&self, dir: &Path, args: &[&str]) -> Result<Output, ReleaseError> {
        let mut command = Command::new(&self.program);
        command.arg("-C").arg(dir).args(args);
        for name in REDIRECTS {
            command.env_remove(name);
        }
        command
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_LITERAL_PATHSPECS", "1")
            .envs(self.env.iter().map(|(k, v)| (k, v)))
            .stdin(Stdio::null());
        command.output().map_err(|source| {
            if source.kind() == ErrorKind::NotFound {
                SourceError::GitMissing.into()
            } else {
                failed(args, &source.to_string())
            }
        })
    }

    /// What `git <args>` in `dir` prints, without the last newline.
    pub(crate) fn text(&self, dir: &Path, args: &[&str]) -> Result<String, ReleaseError> {
        let output = self.run(dir, args)?;
        if !output.status.success() {
            return Err(refused(args, &output));
        }
        Ok(String::from_utf8_lossy(&output.stdout)
            .trim_end()
            .to_owned())
    }
}

/// `git <args>` ended with an error.
pub(crate) fn refused(args: &[&str], output: &Output) -> ReleaseError {
    let said = String::from_utf8_lossy(&output.stderr);
    if said.trim().is_empty() {
        failed(args, &output.status.to_string())
    } else {
        failed(args, &said)
    }
}

fn failed(args: &[&str], message: &str) -> ReleaseError {
    let message: Vec<String> = message
        .lines()
        .map(one_line)
        .filter(|line| !line.is_empty())
        .collect();
    SourceError::Git {
        command: args.first().copied().unwrap_or_default().to_owned(),
        message: message.join("; ").chars().take(MAX_MESSAGE).collect(),
    }
    .into()
}
