// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The session's log: one file per session, numbered and dated, that the
//! session writes itself (a pipe or a restart cannot lose it).
//!
//! Logs live in `$XDG_STATE_HOME/livspeil/logs` (default
//! `~/.local/state/livspeil/logs`) as `session-0042-2026-12-10T16-19-03Z.log`:
//! the session's number, one more than the highest there, and its start in
//! UTC (the time the log's lines are stamped in). A file is created new and
//! never written again by a later session. `latest.log` links to the newest,
//! and only the newest [`KEEP`] session logs are kept.
//!
//! The session's standard error goes to its log ([`capture_stderr`]), so
//! the apps it starts, which inherit it, write there too: Live's and the
//! Floor's lines, the apps' own output and any panic report are in one file,
//! in order.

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

/// Create the log of a session starting at `now` in `dir` (made if
/// missing): the next number, never an existing file. `latest.log` then
/// links to it, and the session logs past the newest [`KEEP`] are removed
/// (failing either is not an error: the log is what matters).
///
/// # Errors
///
/// When `dir` cannot be made or read, or no new file can be created in it.
pub fn create(dir: &Path, now: SystemTime) -> io::Result<SessionLog> {
    fs::create_dir_all(dir)?;
    let names = session_logs(dir)?;
    let mut number = names
        .iter()
        .filter_map(|n| number_of(n))
        .max()
        .map_or(1, |n| n + 1);
    // Another session starting at the same moment may take a number: the
    // next one is tried.
    for _ in 0..64 {
        let path = dir.join(file_name(number, now));
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(file) => {
                link_latest(dir, &path);
                prune(dir, KEEP);
                return Ok(SessionLog { path, number, file });
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => number += 1,
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "no free session log number",
    ))
}

/// The name of session `number`'s log, started at `now`:
/// `session-0042-2026-12-10T16-19-03Z.log`.
#[must_use]
pub fn file_name(number: u64, now: SystemTime) -> String {
    let secs = now.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let (year, month, day) = civil_from_days(secs / 86_400);
    let rest = secs % 86_400;
    let (hour, minute, second) = (rest / 3600, rest % 3600 / 60, rest % 60);
    format!(
        "{PREFIX}{number:04}-{year:04}-{month:02}-{day:02}T{hour:02}-{minute:02}-{second:02}Z{SUFFIX}"
    )
}

/// The session number in a session log's name, if it is one.
#[must_use]
pub fn number_of(name: &str) -> Option<u64> {
    let rest = name.strip_prefix(PREFIX)?.strip_suffix(SUFFIX)?;
    let (number, _) = rest.split_once('-')?;
    if number.is_empty() || !number.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    number.parse().ok()
}

/// The session logs among `names` past the newest `keep`, oldest first.
#[must_use]
pub fn stale(names: &[String], keep: usize) -> Vec<String> {
    let mut logs: Vec<(u64, &String)> = names
        .iter()
        .filter_map(|n| number_of(n).map(|number| (number, n)))
        .collect();
    logs.sort_unstable();
    let excess = logs.len().saturating_sub(keep);
    logs.into_iter()
        .take(excess)
        .map(|(_, n)| n.clone())
        .collect()
}

/// The names of the session logs in `dir`.
fn session_logs(dir: &Path) -> io::Result<Vec<String>> {
    Ok(fs::read_dir(dir)?
        .filter_map(Result::ok)
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| number_of(n).is_some())
        .collect())
}

/// Point `latest.log` in `dir` at `path` (a relative link; a file of that
/// name that is not a link is left alone).
fn link_latest(dir: &Path, path: &Path) {
    let link = dir.join(LATEST);
    if fs::symlink_metadata(&link).is_ok_and(|m| m.file_type().is_symlink()) {
        let _ = fs::remove_file(&link);
    }
    #[cfg(unix)]
    if let Some(name) = path.file_name() {
        let _ = std::os::unix::fs::symlink(name, &link);
    }
}

/// Remove the session logs in `dir` past the newest `keep`.
fn prune(dir: &Path, keep: usize) {
    let Ok(names) = session_logs(dir) else {
        return;
    };
    for name in stale(&names, keep) {
        let _ = fs::remove_file(dir.join(name));
    }
}

/// The civil date (year, month, day) of `days` since 1970-01-01, in the
/// proleptic Gregorian calendar (Howard Hinnant's `civil_from_days`).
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

/// Make this process's standard error the log `file`: every later write to
/// stderr, this process's and its children's, goes there.
///
/// # Errors
///
/// When the descriptor cannot be duplicated.
#[cfg(target_os = "linux")]
pub fn capture_stderr(file: &File) -> io::Result<()> {
    rustix::stdio::dup2_stderr(file).map_err(io::Error::from)
}

/// Log every panic (its message, place, thread and backtrace) through
/// `tracing` before the usual report, so it lands in the session log.
pub fn log_panics() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let payload = info.payload();
        let message = payload
            .downcast_ref::<&str>()
            .map(|s| (*s).to_owned())
            .or_else(|| payload.downcast_ref::<String>().cloned())
            .unwrap_or_default();
        let location = info
            .location()
            .map(|l| format!("{}:{}", l.file(), l.line()))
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn at(secs: u64) -> SystemTime {
        UNIX_EPOCH + Duration::from_secs(secs)
    }

    #[test]
    fn a_log_is_named_by_its_number_and_start_in_utc() {
        // 2026-12-10T16:19:03Z.
        assert_eq!(
            file_name(42, at(1_796_919_543)),
            "session-0042-2026-12-10T16-19-03Z.log"
        );
        assert_eq!(file_name(1, at(0)), "session-0001-1970-01-01T00-00-00Z.log");
        // A leap day, and a number past four digits.
        assert_eq!(
            file_name(12_345, at(951_782_400)),
            "session-12345-2000-02-29T00-00-00Z.log"
        );
    }

    #[test]
    fn only_session_logs_have_a_number() {
        assert_eq!(number_of("session-0042-2026-12-10T16-19-03Z.log"), Some(42));
        assert_eq!(
            number_of("session-12345-2000-02-29T00-00-00Z.log"),
            Some(12_345)
        );
        assert_eq!(number_of("latest.log"), None);
        assert_eq!(number_of("session.log"), None);
        assert_eq!(number_of("session--x.log"), None);
        assert_eq!(number_of("session-4x-y.log"), None);
        assert_eq!(number_of("session-0042-2026.txt"), None);
    }

    #[test]
    fn the_oldest_logs_past_the_kept_ones_are_stale() {
        let names: Vec<String> = [3, 1, 10, 2]
            .into_iter()
            .map(|n| file_name(n, at(0)))
            .chain(["latest.log".to_owned(), "notes.txt".to_owned()])
            .collect();
        assert_eq!(
            stale(&names, 2),
            vec![file_name(1, at(0)), file_name(2, at(0))]
        );
        assert!(stale(&names, 10).is_empty());
    }

    #[test]
    fn each_session_gets_a_new_file_and_latest_follows() {
        let dir = std::env::temp_dir().join(format!("livspeil-session-log-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let first = create(&dir, at(10)).expect("first");
        let second = create(&dir, at(10)).expect("second");
        assert_eq!((first.number, second.number), (1, 2));
        assert_ne!(first.path, second.path);
        assert_eq!(
            fs::read_link(dir.join(LATEST)).expect("link"),
            PathBuf::from(second.path.file_name().expect("name"))
        );
        // The kept count holds.
        for _ in 0..KEEP {
            create(&dir, at(20)).expect("more");
        }
        let left = session_logs(&dir).expect("read");
        assert_eq!(left.len(), KEEP);
        assert!(!left.iter().any(|n| number_of(n) == Some(1)));
        let _ = fs::remove_dir_all(&dir);
    }
}
