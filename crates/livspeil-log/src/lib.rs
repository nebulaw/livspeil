// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The one ledger for Livspeil session logs.
//!
//! A session creates one numbered, dated file and owns all writes to it.
//! Readers use [`files`], [`latest`] or [`for_number`] without opening a
//! seat, GPU or compositor. The directory follows the same platform rules as
//! Live's other state logs.

use std::fs::{self, File, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// How many session logs are kept; older ones are removed when a session
/// starts.
pub const KEEP: usize = 50;

/// The name of the link to the newest session log.
pub const LATEST: &str = "latest.log";

const PREFIX: &str = "session-";
const SUFFIX: &str = ".log";
const MAX_FILES: usize = 4096;

/// One session's log file, created new.
#[derive(Debug)]
pub struct SessionLog {
    /// Where it is.
    pub path: PathBuf,
    /// The session's number.
    pub number: u64,
    /// The file, open for writing.
    pub file: File,
}

/// A numbered log found in a log directory.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LogFile {
    /// The session number from its name.
    pub number: u64,
    /// Its path.
    pub path: PathBuf,
}

/// Where `livspeil` keeps state on this platform.
#[must_use]
pub fn state_dir(env: impl Fn(&str) -> Option<String>) -> Option<PathBuf> {
    let non_empty = |key: &str| env(key).filter(|value| !value.is_empty());
    if cfg!(target_os = "macos") {
        return Some(PathBuf::from(non_empty("HOME")?).join("Library/Logs"));
    }
    if cfg!(windows) {
        return Some(PathBuf::from(non_empty("LOCALAPPDATA")?));
    }
    match non_empty("XDG_STATE_HOME") {
        Some(path) if Path::new(&path).is_absolute() => Some(PathBuf::from(path)),
        _ => Some(PathBuf::from(non_empty("HOME")?).join(".local/state")),
    }
}

/// The session-log directory for an environment.
#[must_use]
pub fn logs_dir(env: impl Fn(&str) -> Option<String>) -> Option<PathBuf> {
    Some(state_dir(env)?.join("livspeil/logs"))
}

/// The session-log directory for this process.
#[must_use]
pub fn default_logs_dir() -> Option<PathBuf> {
    logs_dir(|key| std::env::var(key).ok())
}

/// Create the log of a session starting at `now` in `dir` (made if
/// missing): the next number, never an existing file. `latest.log` then
/// links to it, and old session logs are removed.
pub fn create(dir: &Path, now: SystemTime) -> io::Result<SessionLog> {
    create_private_dir(dir)?;
    remove_stray_staging(dir);
    let mut number =
        files(dir)?
            .into_iter()
            .map(|log| log.number)
            .max()
            .map_or(Ok(1), |number| {
                number.checked_add(1).ok_or_else(|| {
                    io::Error::new(
                        io::ErrorKind::InvalidData,
                        "session log number is exhausted",
                    )
                })
            })?;
    for _ in 0..64 {
        let path = dir.join(file_name(number, now));
        match open_private(&path) {
            Ok(file) => {
                link_latest(dir, &path);
                prune(dir, KEEP);
                return Ok(SessionLog { path, number, file });
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => number += 1,
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "no free session log number",
    ))
}

/// The name of session `number`'s log, started at `now`, in UTC.
#[must_use]
pub fn file_name(number: u64, now: SystemTime) -> String {
    let secs = now
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_secs());
    let (year, month, day) = civil_from_days(secs / 86_400);
    let rest = secs % 86_400;
    let (hour, minute, second) = (rest / 3600, rest % 3600 / 60, rest % 60);
    format!(
        "{PREFIX}{number:04}-{year:04}-{month:02}-{day:02}T{hour:02}-{minute:02}-{second:02}Z{SUFFIX}"
    )
}

/// The session number in a session-log name, if it is one.
#[must_use]
pub fn number_of(name: &str) -> Option<u64> {
    let rest = name.strip_prefix(PREFIX)?.strip_suffix(SUFFIX)?;
    let (number, _) = rest.split_once('-')?;
    if number.is_empty() || !number.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    number.parse().ok()
}

/// The session-log names past the newest `keep`, oldest first.
#[must_use]
pub fn stale(names: &[String], keep: usize) -> Vec<String> {
    let mut logs = names
        .iter()
        .filter_map(|name| number_of(name).map(|number| (number, name)))
        .collect::<Vec<_>>();
    logs.sort_unstable_by_key(|(number, _)| *number);
    let excess = logs.len().saturating_sub(keep);
    logs.into_iter()
        .take(excess)
        .map(|(_, name)| name.clone())
        .collect()
}

/// The numbered session logs in `dir`, oldest first.
pub fn files(dir: &Path) -> io::Result<Vec<LogFile>> {
    let names = session_names(dir)?;
    let mut logs = names
        .into_iter()
        .filter_map(|name| {
            number_of(&name).map(|number| LogFile {
                number,
                path: dir.join(name),
            })
        })
        .collect::<Vec<_>>();
    logs.sort_unstable_by_key(|log| log.number);
    Ok(logs)
}

/// The newest numbered log in `dir`, if any.
pub fn latest(dir: &Path) -> io::Result<Option<PathBuf>> {
    Ok(files(dir)?.pop().map(|log| log.path))
}

/// Session `number`'s log in `dir`, if any.
pub fn for_number(dir: &Path, number: u64) -> io::Result<Option<PathBuf>> {
    Ok(files(dir)?
        .into_iter()
        .find(|log| log.number == number)
        .map(|log| log.path))
}

#[cfg(target_os = "linux")]
/// Make this process's standard error the log `file`.
pub fn capture_stderr(file: &File) -> io::Result<()> {
    rustix::stdio::dup2_stderr(file).map_err(io::Error::from)
}

/// Log every panic through `tracing` before the usual report.
pub fn log_panics() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let payload = info.payload();
        let message = payload
            .downcast_ref::<&str>()
            .map(|value| (*value).to_owned())
            .or_else(|| payload.downcast_ref::<String>().cloned())
            .unwrap_or_default();
        let location = info
            .location()
            .map(|place| format!("{}:{}", place.file(), place.line()))
            .unwrap_or_default();
        let thread = std::thread::current()
            .name()
            .unwrap_or("unnamed")
            .to_owned();
        let backtrace = std::backtrace::Backtrace::force_capture();
        tracing::error!(%message, %location, %thread, %backtrace, "panic");
        previous(info);
    }));
}

/// Create the log directory (and missing parents) readable by its owner only.
fn create_private_dir(dir: &Path) -> io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(dir)
}

/// Remove `.latest.log.<pid>` links a crash left between the symlink and the
/// rename (at most [`MAX_FILES`] entries are looked at).
fn remove_stray_staging(dir: &Path) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let prefix = format!(".{LATEST}.");
    for entry in entries.take(MAX_FILES).flatten() {
        let stray = entry.file_name().to_string_lossy().starts_with(&prefix)
            && entry.file_type().is_ok_and(|kind| kind.is_symlink());
        if stray {
            let _ = fs::remove_file(entry.path());
        }
    }
}

/// Create a new session log readable by its owner only (it holds app stderr).
fn open_private(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(path)
}

/// Point `latest.log` at `path`. The link is built beside it and renamed over
/// it, so a reader never sees it missing; a `latest.log` that is not a
/// symlink is left alone.
fn link_latest(dir: &Path, path: &Path) {
    let link = dir.join(LATEST);
    if fs::symlink_metadata(&link).is_ok_and(|metadata| !metadata.file_type().is_symlink()) {
        return;
    }
    #[cfg(unix)]
    if let Some(name) = path.file_name() {
        let staging = dir.join(format!(".{LATEST}.{}", std::process::id()));
        let _ = fs::remove_file(&staging);
        if std::os::unix::fs::symlink(name, &staging).is_ok()
            && fs::rename(&staging, &link).is_err()
        {
            let _ = fs::remove_file(&staging);
        }
    }
}

fn prune(dir: &Path, keep: usize) {
    let Ok(names) = session_names(dir) else {
        return;
    };
    for name in stale(&names, keep) {
        let _ = fs::remove_file(dir.join(name));
    }
}

fn session_names(dir: &Path) -> io::Result<Vec<String>> {
    let mut entries = fs::read_dir(dir)?;
    let mut names = Vec::new();
    for _ in 0..MAX_FILES {
        let Some(entry) = entries.next() else { break };
        let Ok(entry) = entry else { continue };
        if let Some(name) = entry.file_name().to_str() {
            names.push(name.to_owned());
        }
    }
    if entries.next().is_some() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "session log directory has too many entries",
        ));
    }
    Ok(names)
}

fn civil_from_days(days: u64) -> (u64, u64, u64) {
    let z = days + 719_468;
    let era = z / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + u64::from(month <= 2);
    (year, month, day)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::Duration;

    static NEXT_TEMP_DIR: AtomicU64 = AtomicU64::new(0);

    fn at(seconds: u64) -> SystemTime {
        UNIX_EPOCH + Duration::from_secs(seconds)
    }

    #[test]
    fn names_are_numbered_and_utc() {
        assert_eq!(
            file_name(42, at(1_796_919_543)),
            "session-0042-2026-12-10T16-19-03Z.log"
        );
        assert_eq!(file_name(1, at(0)), "session-0001-1970-01-01T00-00-00Z.log");
        assert_eq!(
            file_name(12_345, at(951_782_400)),
            "session-12345-2000-02-29T00-00-00Z.log"
        );
        assert_eq!(number_of("session-0042-2026-12-10T16-19-03Z.log"), Some(42));
        assert_eq!(
            number_of("session-12345-2000-02-29T00-00-00Z.log"),
            Some(12_345)
        );
        assert_eq!(number_of(LATEST), None);
        assert_eq!(number_of("session.log"), None);
        assert_eq!(number_of("session--x.log"), None);
        assert_eq!(number_of("session-4x-y.log"), None);
        assert_eq!(number_of("session-0042-2026.txt"), None);
    }

    #[test]
    fn paths_follow_the_platform_rule() {
        let env = |key: &str| match key {
            "XDG_STATE_HOME" => Some("relative".to_owned()),
            "HOME" => Some("/home/test".to_owned()),
            "LOCALAPPDATA" => Some("C:/state".to_owned()),
            _ => None,
        };
        // XDG, which ignores a relative `XDG_STATE_HOME`; macOS keeps logs
        // in `~/Library/Logs`.
        let expected = if cfg!(target_os = "macos") {
            "/home/test/Library/Logs/livspeil/logs"
        } else if cfg!(windows) {
            "C:/state/livspeil/logs"
        } else {
            "/home/test/.local/state/livspeil/logs"
        };
        assert_eq!(logs_dir(env), Some(PathBuf::from(expected)));
    }

    #[test]
    fn stale_names_are_oldest_first() {
        let names = [
            file_name(3, at(0)),
            file_name(1, at(0)),
            file_name(4, at(0)),
            file_name(2, at(0)),
            "latest.log".to_owned(),
            "notes.txt".to_owned(),
        ];
        assert_eq!(stale(&names, 2), vec![names[1].clone(), names[3].clone()]);
        assert!(stale(&names, 10).is_empty());
    }

    #[test]
    fn creation_links_latest_and_prunes_old_logs() {
        let dir = std::env::temp_dir().join(format!(
            "livspeil-log-test-{}-{}",
            std::process::id(),
            NEXT_TEMP_DIR.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        #[cfg(unix)]
        {
            fs::create_dir_all(&dir).unwrap();
            std::os::unix::fs::symlink("gone", dir.join(".latest.log.99999")).unwrap();
        }

        let first = create(&dir, at(0)).unwrap();
        let second = create(&dir, at(0)).unwrap();
        let mut last = second.path.clone();
        for _ in 0..KEEP {
            last = create(&dir, at(0)).unwrap().path;
        }

        let logs = files(&dir).unwrap();
        assert_eq!(logs.len(), KEEP);
        assert_eq!(logs.first().unwrap().number, 3);
        assert_eq!(latest(&dir).unwrap(), Some(last.clone()));
        assert_eq!(for_number(&dir, first.number).unwrap(), None);
        #[cfg(unix)]
        assert_eq!(
            fs::read_link(dir.join(LATEST)).unwrap(),
            last.file_name().unwrap()
        );

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&last).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600, "session logs are private");
        }
        assert!(
            fs::symlink_metadata(dir.join(".latest.log.99999")).is_err(),
            "a staging link a crash left is removed"
        );
        assert!(
            fs::read_dir(&dir).unwrap().all(|entry| !entry
                .unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with(".latest")),
            "no staging link is left behind"
        );

        drop(first);
        drop(second);
        let _ = fs::remove_dir_all(dir);
    }

    #[cfg(unix)]
    #[test]
    fn the_log_directory_is_created_private() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!(
            "livspeil-log-dir-{}-{}",
            std::process::id(),
            NEXT_TEMP_DIR.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        let nested = dir.join("a/logs");
        drop(create(&nested, at(0)).unwrap());
        for made in [&nested, &dir.join("a")] {
            let mode = fs::metadata(made).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o700, "{}", made.display());
        }
        let _ = fs::remove_dir_all(dir);
    }
}
