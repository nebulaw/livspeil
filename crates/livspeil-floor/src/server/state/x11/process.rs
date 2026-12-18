// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The Floor's XWayland processes: finding the one a display belongs to,
//! and stopping it.

use std::os::fd::OwnedFd;
use std::time::{Duration, Instant};

use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::process::{Pid, PidfdFlags, Signal, pidfd_open, pidfd_send_signal};

use super::display::{display_owner_pid, owns_display};

/// Read a process's direct parent from procfs.
fn process_parent(pid: Pid) -> Option<Pid> {
    let status = std::fs::read_to_string(format!("/proc/{}/status", pid.as_raw_pid())).ok()?;
    let raw = status
        .lines()
        .find_map(|line| line.strip_prefix("PPid:"))?
        .trim()
        .parse::<i32>()
        .ok()?;
    Pid::from_raw(raw)
}

/// Whether `pid` is the exact XWayland process for `number`.
fn is_xwayland(pid: Pid, number: u32) -> bool {
    let cmdline = std::fs::read(format!("/proc/{}/cmdline", pid.as_raw_pid())).unwrap_or_default();
    let expected_display = format!(":{number}").into_bytes();
    cmdline
        .split(|byte| *byte == 0)
        .any(|arg| arg == b"Xwayland" || arg.ends_with(b"/Xwayland"))
        && cmdline
            .split(|byte| *byte == 0)
            .any(|arg| arg == expected_display.as_slice())
}

/// Locate the XWayland child Smithay started for `owner`: the newest, if
/// an old one on the same display has not yet exited.
pub(super) fn private_xwayland_pid(owner: Pid, number: u32) -> Option<Pid> {
    if is_xwayland(owner, number) {
        return Some(owner);
    }
    let owner_number = owner.as_raw_pid();
    let entries = std::fs::read_dir("/proc").ok()?;
    entries
        .flatten()
        .filter_map(|entry| {
            let pid = Pid::from_raw(entry.file_name().to_str()?.parse::<i32>().ok()?)?;
            (process_parent(pid).is_some_and(|parent| parent.as_raw_pid() == owner_number)
                && is_xwayland(pid, number))
            .then(|| (started_at(pid), pid))
        })
        .max_by_key(|(started, _)| *started)
        .map(|(_, pid)| pid)
}

/// When a process started, in clock ticks since boot (field 22 of its
/// `stat`); 0 if unreadable.
fn started_at(pid: Pid) -> u64 {
    std::fs::read_to_string(format!("/proc/{}/stat", pid.as_raw_pid()))
        .ok()
        .and_then(|stat| {
            // The command (field 2) may hold spaces; fields after it are
            // counted from its closing parenthesis.
            let after = &stat[stat.rfind(')')? + 1..];
            after.split_whitespace().nth(19)?.parse().ok()
        })
        .unwrap_or(0)
}

/// The process of this process's own XWayland on display `number` (tests).
#[cfg(test)]
pub(in crate::server::state) fn xwayland_pid(number: u32) -> Option<Pid> {
    let owner = display_owner_pid(number).filter(|owner| owns_display(*owner))?;
    private_xwayland_pid(owner, number)
}

/// The XWayland process `owner` started for display `number`, and a
/// descriptor that names that process and no other.
fn private_xwayland_process(owner: Pid, number: u32) -> Option<(Pid, OwnedFd)> {
    let pid = private_xwayland_pid(owner, number)?;
    match pidfd_open(pid, PidfdFlags::empty()) {
        Ok(pidfd) => Some((pid, pidfd)),
        Err(e) => {
            tracing::debug!(
                x_display = number,
                "private XWayland pidfd unavailable: {e}"
            );
            None
        }
    }
}

/// This process's own XWayland on display `number`, and a descriptor
/// that names it and no other.
pub(super) fn own_xwayland_process(number: u32) -> Option<(Pid, OwnedFd)> {
    let owner = Pid::from_raw(i32::try_from(std::process::id()).ok()?)?;
    private_xwayland_process(owner, number)
}

/// Stop the XWayland process owned by a private display.
///
/// Smithay's X11 event source owns an extra connection reference, so closing
/// the compositor-side WM value is not by itself a sufficient process
/// lifetime boundary. The X11 lock identifies the candidate; a pidfd makes
/// the signal race-resistant; and `/proc/<pid>/cmdline` is checked before any
/// signal is sent so a stale or reused lock can never target an unrelated
/// process. This is intentionally best-effort: the server is already
/// shutting down, and an unavailable pidfd leaves the unknown process alone.
pub(in crate::server::state) fn stop_private_xwayland(number: u32) {
    let Some(owner) = display_owner_pid(number) else {
        return;
    };
    // Smithay writes this process's PID into the lock of every display it
    // starts. A lock that names another process is not ours to act on,
    // whatever its number: never signal another session's XWayland.
    if !owns_display(owner) {
        tracing::warn!(
            x_display = number,
            "X11 lock names another process; leaving it"
        );
        return;
    }
    let Some((pid, pidfd)) = private_xwayland_process(owner, number) else {
        return;
    };
    if pidfd_send_signal(&pidfd, Signal::TERM).is_err() {
        return;
    }
    if !exits_within(&pidfd, Duration::from_millis(250)) {
        let _ = pidfd_send_signal(&pidfd, Signal::KILL);
        tracing::warn!(
            x_display = number,
            pid = pid.as_raw_pid(),
            "private XWayland required forced termination"
        );
    }
}

/// Whether the process exits within `limit`. Its pidfd is readable once
/// it has exited, reaped or not (a zombie keeps its `/proc` entry, so
/// that entry says nothing).
fn exits_within(pidfd: &OwnedFd, limit: Duration) -> bool {
    let timeout = Timespec {
        tv_sec: i64::try_from(limit.as_secs()).unwrap_or(i64::MAX),
        tv_nsec: i64::from(limit.subsec_nanos()),
    };
    let deadline = Instant::now() + limit;
    loop {
        let mut fds = [PollFd::new(pidfd, PollFlags::IN)];
        match poll(&mut fds, Some(&timeout)) {
            Ok(0) => return false,
            Ok(_) => return true,
            Err(rustix::io::Errno::INTR) if Instant::now() < deadline => {}
            Err(_) => return false,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use rustix::process::{Pid, PidfdFlags, pidfd_open};

    use super::{exits_within, started_at};

    #[test]
    fn an_exited_process_is_seen_at_once_even_before_it_is_reaped() {
        let mut child = std::process::Command::new("true").spawn().expect("true");
        let pid = Pid::from_raw(i32::try_from(child.id()).expect("pid")).expect("pid");
        let pidfd = pidfd_open(pid, PidfdFlags::empty()).expect("pidfd");
        let started = Instant::now();
        assert!(exits_within(&pidfd, Duration::from_secs(5)));
        assert!(started.elapsed() < Duration::from_secs(1));
        // Not reaped yet: its /proc entry is still there.
        assert!(std::path::Path::new(&format!("/proc/{}", child.id())).exists());
        child.wait().expect("reaped");
    }

    #[test]
    fn a_running_process_is_waited_for_no_longer_than_asked() {
        let mut child = std::process::Command::new("sleep")
            .arg("5")
            .spawn()
            .expect("sleep");
        let pid = Pid::from_raw(i32::try_from(child.id()).expect("pid")).expect("pid");
        let pidfd = pidfd_open(pid, PidfdFlags::empty()).expect("pidfd");
        assert!(started_at(pid) > 0);
        let started = Instant::now();
        assert!(!exits_within(&pidfd, Duration::from_millis(50)));
        assert!(started.elapsed() < Duration::from_millis(500));
        child.kill().expect("killed");
        child.wait().expect("reaped");
    }
}
