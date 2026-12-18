// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The process's open-files limit (A75): raised for the session, which
//! holds descriptors for every app it serves, and given back to every
//! program the session starts.
//!
//! The usual soft limit is 1024 under a hard one of 524288 (systemd's
//! default). A compositor needs more than 1024, but some programs break
//! with a large limit (`select` cannot watch a descriptor past 1023, and
//! some close every descriptor up to the limit when they start), so a
//! program started from the session gets the soft limit the session itself
//! was given, as it would after a normal login.
//!
//! The limit is a child's own business once it runs, and setting it between
//! `fork` and `exec` needs `pre_exec`, which is `unsafe`. So a program is
//! started through `sh`, which sets the limit and `exec`s the program in
//! its place (the same process, so stopping the child stops the program):
//! [`program_command`] and [`shell_command`] are the only ways the session
//! builds a child's command. Two kinds are left alone:
//!
//! - Xwayland: Smithay starts it with no hook, so it keeps the raised
//!   limit, which an X server (built on `epoll`) takes without harm; the
//!   X11 apps are started by the session.
//! - The helpers of `livspeil-live`'s `session_environment.rs`
//!   (`systemctl --user import-environment`,
//!   `dbus-update-activation-environment`): they run to completion, open a
//!   handful of descriptors, and start nothing themselves; what the service
//!   managers they talk to start gets those managers' limits, not ours.

use std::{
    ffi::OsStr,
    io,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::Command,
    sync::OnceLock,
};

use rustix::process::{Resource, Rlimit, getrlimit, setrlimit};

/// The soft limit before [`raise_limit`] raised it; unset when it did not.
static ORIGINAL: OnceLock<u64> = OnceLock::new();

/// Raise the soft open-files limit to the hard one, once, at the start of
/// a process that serves clients; remember the old one for its children.
/// Nothing happens when it is already as high, or cannot be raised (then
/// the session runs with the old limit, and says so).
pub fn raise_limit() {
    let limit = getrlimit(Resource::Nofile);
    let (Some(soft), Some(hard)) = (limit.current, limit.maximum) else {
        return;
    };
    if soft >= hard || ORIGINAL.get().is_some() {
        return;
    }
    let raised = Rlimit {
        current: Some(hard),
        maximum: Some(hard),
    };
    match setrlimit(Resource::Nofile, raised) {
        Ok(()) => {
            let _ = ORIGINAL.set(soft);
            tracing::info!(from = soft, to = hard, "open files: soft limit raised");
        }
        Err(e) => tracing::warn!(soft, hard, error = %e, "open files: cannot raise the soft limit"),
    }
}

/// The soft limit the process started with, when [`raise_limit`] raised it.
#[must_use]
pub fn original_limit() -> Option<u64> {
    ORIGINAL.get().copied()
}

/// The soft limit of the descriptors the process may have open now.
#[must_use]
pub fn current_limit() -> Option<u64> {
    getrlimit(Resource::Nofile).current
}

/// A command for `program` (its arguments are added to it as to
/// [`Command::new`]'s) that runs with the process's original limit.
///
/// `program` is looked for here, with this process's `PATH` and working
/// directory, so that a missing one is an error now; `sh` then looks for it
/// again with the child's. Do not change the returned command's `PATH` or
/// working directory: the program run would still be the one
/// [`Command::new`] would run, but the error could be wrong.
///
/// # Errors
/// `NotFound` or `PermissionDenied` when the limit was raised and
/// `program` is not an executable file, by itself or on `PATH`: what
/// [`Command::spawn`] would say, which through `sh` it could not.
pub fn program_command(program: impl AsRef<OsStr>) -> io::Result<Command> {
    command_under(program.as_ref(), original_limit(), &search_path())
}

/// `sh -c -- script`, with the process's original limit. The `--` keeps a
/// script that starts with `-` from being taken for an option.
#[must_use]
pub fn shell_command(script: &str) -> Command {
    let mut command = match command_under(OsStr::new("sh"), original_limit(), &search_path()) {
        Ok(command) => command,
        // Without `sh` neither command starts; the plain one says so when
        // it is spawned.
        Err(_) => Command::new("sh"),
    };
    command.args(["-c", "--", script]);
    command
}

/// `program`, or `sh` setting the soft limit to `limit` and `exec`ing it
/// once found on `search`. The program is `$0` and its arguments `"$@"`,
/// never part of the script; `exec --` keeps a name that starts with `-`
/// from being taken for an option.
fn command_under(program: &OsStr, limit: Option<u64>, search: &OsStr) -> io::Result<Command> {
    let Some(limit) = limit else {
        return Ok(Command::new(program));
    };
    find_program(program, search)?;
    let mut command = Command::new("sh");
    command
        .arg("-c")
        .arg(format!(
            "ulimit -S -n {limit} 2>/dev/null; exec -- \"$0\" \"$@\""
        ))
        .arg(program);
    Ok(command)
}

/// This process's `PATH`, or `/bin:/usr/bin` without one, as `execvp`.
fn search_path() -> std::ffi::OsString {
    std::env::var_os("PATH").unwrap_or_else(|| "/bin:/usr/bin".into())
}

/// Where `exec` will find `program`: itself when it has a `/`, else the
/// first executable file of that name in the directories of `search`.
fn find_program(program: &OsStr, search: &OsStr) -> io::Result<PathBuf> {
    let path = Path::new(program);
    if program.is_empty() {
        return Err(io::Error::new(io::ErrorKind::NotFound, "no program"));
    }
    if program.as_encoded_bytes().contains(&b'/') {
        return executable(path).map(|()| path.to_path_buf());
    }
    let mut denied = false;
    for dir in std::env::split_paths(search) {
        let candidate = dir.join(path);
        match executable(&candidate) {
            Ok(()) => return Ok(candidate),
            Err(e) if e.kind() == io::ErrorKind::PermissionDenied => denied = true,
            Err(_) => {}
        }
    }
    Err(if denied {
        io::Error::from(io::ErrorKind::PermissionDenied)
    } else {
        io::Error::new(io::ErrorKind::NotFound, "not found on PATH")
    })
}

/// Whether `path` is a file someone may execute.
fn executable(path: &Path) -> io::Result<()> {
    let meta = std::fs::metadata(path)?;
    if meta.is_file() && meta.permissions().mode() & 0o111 != 0 {
        Ok(())
    } else {
        Err(io::Error::from(io::ErrorKind::PermissionDenied))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The soft "Max open files" of `/proc/self/limits` as `cat` saw it.
    fn soft_of(limits: &[u8]) -> Option<u64> {
        String::from_utf8_lossy(limits)
            .lines()
            .find(|line| line.starts_with("Max open files"))?
            .split_whitespace()
            .nth(3)?
            .parse()
            .ok()
    }

    #[test]
    fn a_program_gets_the_given_soft_limit() {
        let out = command_under(OsStr::new("cat"), Some(77), &search_path())
            .expect("cat")
            .arg("/proc/self/limits")
            .output()
            .expect("run cat");
        assert!(out.status.success());
        assert_eq!(soft_of(&out.stdout), Some(77));
    }

    #[test]
    fn without_a_raised_limit_the_command_is_the_program_itself() {
        let command = command_under(OsStr::new("cat"), None, &search_path()).expect("cat");
        assert_eq!(command.get_program(), "cat");
        assert_eq!(command.get_args().count(), 0);
    }

    #[test]
    fn the_program_replaces_the_shell_so_stopping_the_child_stops_it() {
        let mut child = command_under(OsStr::new("sleep"), Some(77), &search_path())
            .expect("sleep")
            .arg("5")
            .spawn()
            .expect("start");
        let comm = format!("/proc/{}/comm", child.id());
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        let mut name = String::new();
        while std::time::Instant::now() < deadline {
            name = std::fs::read_to_string(&comm).unwrap_or_default();
            if name.trim() == "sleep" {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let _ = child.kill();
        let _ = child.wait();
        assert_eq!(name.trim(), "sleep");
    }

    #[test]
    fn arguments_are_never_read_as_script() {
        let out = command_under(OsStr::new("echo"), Some(77), &search_path())
            .expect("echo")
            .args(["$(false)", "; exit 3", "\"quoted\""])
            .output()
            .expect("run echo");
        assert!(out.status.success());
        assert_eq!(
            String::from_utf8_lossy(&out.stdout),
            "$(false) ; exit 3 \"quoted\"\n"
        );
    }

    #[test]
    fn a_program_whose_name_starts_with_a_dash_is_run() {
        let dir = std::env::temp_dir().join(format!("livspeil-dash-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("dir");
        let echo = find_program(OsStr::new("echo"), &search_path()).expect("echo");
        let dashed = dir.join("-a75-echo");
        let _ = std::fs::remove_file(&dashed);
        std::os::unix::fs::symlink(echo, &dashed).expect("link");
        let search = std::env::join_paths(
            std::iter::once(dir.clone()).chain(std::env::split_paths(&search_path())),
        )
        .expect("search path");
        let out = command_under(OsStr::new("-a75-echo"), Some(77), &search)
            .expect("found")
            .arg("ran")
            .env("PATH", &search)
            .output()
            .expect("run");
        let _ = std::fs::remove_dir_all(&dir);
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert_eq!(String::from_utf8_lossy(&out.stdout), "ran\n");
    }

    #[test]
    fn a_missing_program_is_an_error_before_it_is_started() {
        let missing = command_under(
            OsStr::new("livspeil-no-such-program"),
            Some(77),
            &search_path(),
        );
        assert_eq!(
            missing.err().map(|e| e.kind()),
            Some(io::ErrorKind::NotFound)
        );
        let empty = command_under(OsStr::new(""), Some(77), &search_path());
        assert_eq!(empty.err().map(|e| e.kind()), Some(io::ErrorKind::NotFound));
        let not_executable =
            command_under(OsStr::new("/proc/self/limits"), Some(77), &search_path());
        assert_eq!(
            not_executable.err().map(|e| e.kind()),
            Some(io::ErrorKind::PermissionDenied)
        );
    }

    #[test]
    fn a_script_keeps_a_leading_dash() {
        let command = shell_command("--not-a-shell-option");
        let args: Vec<_> = command.get_args().collect();
        assert_eq!(
            &args[args.len() - 3..],
            [
                OsStr::new("-c"),
                OsStr::new("--"),
                OsStr::new("--not-a-shell-option")
            ]
        );
    }
}
