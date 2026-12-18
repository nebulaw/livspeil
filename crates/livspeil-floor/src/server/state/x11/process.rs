// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The Floor's XWayland processes: finding the one a display belongs to,
//! and stopping it.

use std::os::fd::OwnedFd;
use std::path::Path;
use std::time::{Duration, Instant};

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

/// Locate the XWayland child Smithay started for `owner`.
pub(super) fn private_xwayland_pid(owner: Pid, number: u32) -> Option<Pid> {
    if is_xwayland(owner, number) {
        return Some(owner);
    }
    let owner_number = owner.as_raw_pid();
    let entries = std::fs::read_dir("/proc").ok()?;
    entries.flatten().find_map(|entry| {
        let pid = Pid::from_raw(entry.file_name().to_str()?.parse::<i32>().ok()?)?;
        (process_parent(pid).is_some_and(|parent| parent.as_raw_pid() == owner_number)
            && is_xwayland(pid, number))
        .then_some(pid)
    })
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

/// This process's own XWayland on display `number`, as a descriptor.
pub(super) fn own_xwayland_process(number: u32) -> Option<OwnedFd> {
    let owner = Pid::from_raw(i32::try_from(std::process::id()).ok()?)?;
    private_xwayland_process(owner, number).map(|(_, pidfd)| pidfd)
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
    let pid_number = pid.as_raw_pid();
    if pidfd_send_signal(&pidfd, Signal::TERM).is_err() {
        return;
    }
    let deadline = Instant::now() + Duration::from_millis(250);
    while Instant::now() < deadline && Path::new("/proc").join(pid_number.to_string()).exists() {
        std::thread::sleep(Duration::from_millis(10));
    }
    if Path::new("/proc").join(pid_number.to_string()).exists() {
        let _ = pidfd_send_signal(&pidfd, Signal::KILL);
        tracing::warn!(
            x_display = number,
            pid = pid_number,
            "private XWayland required forced termination"
        );
    }
}
