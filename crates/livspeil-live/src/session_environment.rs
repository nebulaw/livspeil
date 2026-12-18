// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Session-owned activation environment for Linux `--session`.
//!
//! Explicitly spawned clients receive their environment from the Floor
//! launcher. D-Bus-activated services do not: the user bus and systemd user
//! manager keep their own activation environment. This module synchronizes
//! only the variables that describe the Livspeil session: at start, and
//! again each time the seat comes back from another console (another
//! session there, such as Hyprland, publishes its own). When the session
//! ends it best-effort restores the values inherited by this process, but
//! only while the environment still names this session: one that took over
//! keeps its own.
//! Nested mode never constructs this type, so an outer compositor's
//! activation environment is not modified by nested Live.

use std::ffi::OsString;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

const WAYLAND_DISPLAY: &str = "WAYLAND_DISPLAY";
const DISPLAY: &str = "DISPLAY";
const SESSION_TYPE: &str = "XDG_SESSION_TYPE";
const CURRENT_DESKTOP: &str = "XDG_CURRENT_DESKTOP";
const SESSION_DESKTOP: &str = "XDG_SESSION_DESKTOP";

const ACTIVATION_KEYS: [&str; 5] = [
    WAYLAND_DISPLAY,
    DISPLAY,
    SESSION_TYPE,
    CURRENT_DESKTOP,
    SESSION_DESKTOP,
];

/// The longest a publication is waited for (before the next one, and at
/// the end of the session); a stuck bus does not hold the session.
const PUBLISH_WAIT: Duration = Duration::from_secs(2);

/// Wait for `child` at most `limit`; past it, kill and reap it.
fn wait_at_most(child: &mut Child, limit: Duration) -> std::io::Result<Option<ExitStatus>> {
    let deadline = Instant::now() + limit;
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(Some(status));
        }
        if Instant::now() >= deadline {
            child.kill()?;
            return child.wait().map(Some);
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// The activation environment owned by one physical Livspeil session.
#[derive(Debug)]
pub(crate) struct SessionEnvironment {
    socket: String,
    xwayland_display: Option<u32>,
    previous: Vec<(&'static str, Option<OsString>)>,
    /// Whether at least one publication succeeded and this instance owns the
    /// activation keys it may later restore.
    owned: bool,
    /// A publication still running: it runs beside the session host's pump
    /// and is reaped by a later one.
    publishing: Option<(Child, &'static str)>,
}

impl SessionEnvironment {
    /// Start publishing the session's native Wayland identity.
    pub(crate) fn start(socket: &str) -> Self {
        let previous = ACTIVATION_KEYS
            .into_iter()
            .map(|key| (key, std::env::var_os(key)))
            .collect();
        let mut environment = Self {
            socket: socket.to_owned(),
            xwayland_display: None,
            previous,
            owned: false,
            publishing: None,
        };
        environment.publish("start");
        environment
    }

    /// Publish the private XWayland display once the Floor has made it ready.
    /// `None` is also meaningful: it removes a stale outer `DISPLAY` from the
    /// activation environment while the native Wayland path is active.
    pub(crate) fn set_xwayland_display(&mut self, display: Option<u32>) {
        self.reap(false);
        if self.xwayland_display == display {
            return;
        }
        self.xwayland_display = display;
        self.publish("xwayland readiness");
    }

    /// The seat came back from another console, whose session may have
    /// published its own display: this session's is published again.
    pub(crate) fn resumed(&mut self) {
        self.publish("resume");
    }

    /// Whether the user manager's activation environment still names this
    /// session's Wayland display; `None` when it cannot be read.
    fn still_published(&self) -> Option<bool> {
        let output = Command::new("systemctl")
            .args(["--user", "show-environment"])
            .output()
            .ok()
            .filter(|output| output.status.success())?;
        Some(names_display(
            &String::from_utf8_lossy(&output.stdout),
            &self.socket,
        ))
    }

    fn assignments(&self) -> [String; 5] {
        [
            format!("{WAYLAND_DISPLAY}={}", self.socket),
            format!(
                "{DISPLAY}={}",
                self.xwayland_display
                    .map_or_else(String::new, |display| format!(":{display}"))
            ),
            format!("{SESSION_TYPE}=wayland"),
            format!("{CURRENT_DESKTOP}=Livspeil"),
            format!("{SESSION_DESKTOP}=livspeil"),
        ]
    }

    /// Start publishing this session's assignments; the update runs beside
    /// the pump (a publication still running is waited for first, so they
    /// apply in order).
    fn publish(&mut self, operation: &'static str) {
        self.reap(true);
        let assignments = self.assignments();
        match Command::new("dbus-update-activation-environment")
            .arg("--systemd")
            .args(assignments)
            .stdin(Stdio::null())
            .spawn()
        {
            Ok(child) => self.publishing = Some((child, operation)),
            Err(error) => {
                tracing::warn!(
                    operation,
                    error = %error,
                    "session activation environment is unavailable"
                );
            }
        }
    }

    /// Reap a finished publication (waiting for it, at most
    /// [`PUBLISH_WAIT`], if `wait`), and record how it went.
    fn reap(&mut self, wait: bool) {
        let Some((child, operation)) = &mut self.publishing else {
            return;
        };
        let operation = *operation;
        let finished: std::io::Result<Option<ExitStatus>> = if wait {
            wait_at_most(child, PUBLISH_WAIT)
        } else {
            child.try_wait()
        };
        match finished {
            Ok(None) => return,
            Ok(Some(status)) if status.success() => {
                self.owned = true;
                tracing::debug!(operation, "session activation environment updated");
            }
            Ok(Some(status)) => {
                tracing::warn!(
                    operation,
                    status = ?status.code(),
                    "session activation environment update was rejected"
                );
            }
            Err(error) => {
                tracing::warn!(operation, error = %error, "session activation environment update lost");
            }
        }
        self.publishing = None;
    }

    fn restore(&self) {
        let assignments = self.previous.iter().map(|(key, value)| {
            let value = value
                .as_ref()
                .map_or_else(String::new, |value| value.to_string_lossy().into_owned());
            format!("{key}={value}")
        });
        match Command::new("dbus-update-activation-environment")
            .arg("--systemd")
            .args(assignments)
            .status()
        {
            Ok(status) if status.success() => {
                tracing::debug!("session activation environment restored");
            }
            Ok(status) => tracing::warn!(
                status = ?status.code(),
                "session activation environment restoration was rejected"
            ),
            Err(error) => {
                tracing::debug!(error = %error, "session activation environment restoration unavailable")
            }
        }
    }
}

impl Drop for SessionEnvironment {
    fn drop(&mut self) {
        self.reap(true);
        if !self.owned {
            return;
        }
        if self.still_published() == Some(false) {
            tracing::debug!("another session owns the activation environment; not restored");
            return;
        }
        self.restore();
    }
}

/// Whether `environment` (`systemctl --user show-environment` output: one
/// `KEY=value` per line) sets `WAYLAND_DISPLAY` to `socket`.
fn names_display(environment: &str, socket: &str) -> bool {
    environment
        .lines()
        .filter_map(|line| line.split_once('='))
        .any(|(key, value)| key == WAYLAND_DISPLAY && value == socket)
}

#[cfg(test)]
mod tests {
    use std::process::Command;
    use std::time::{Duration, Instant};

    use super::{SessionEnvironment, names_display, wait_at_most};

    #[test]
    fn the_environment_names_a_session_only_by_its_own_display() {
        let ours = "HOME=/home/a\nWAYLAND_DISPLAY=wayland-17\nXDG_CURRENT_DESKTOP=Livspeil\n";
        assert!(names_display(ours, "wayland-17"));
        // Another session (Hyprland on another console) took over.
        let theirs = "WAYLAND_DISPLAY=wayland-1\nXDG_CURRENT_DESKTOP=Hyprland\n";
        assert!(!names_display(theirs, "wayland-17"));
        // A prefix is not the same display.
        assert!(!names_display(
            "WAYLAND_DISPLAY=wayland-170\n",
            "wayland-17"
        ));
        assert!(!names_display("", "wayland-17"));
    }

    #[test]
    fn a_publication_is_waited_for_no_longer_than_its_limit() {
        let mut child = Command::new("sleep").arg("30").spawn().expect("sleep");
        let started = Instant::now();
        let status = wait_at_most(&mut child, Duration::from_millis(100)).expect("reaped");
        assert!(status.is_some_and(|s| !s.success()), "killed");
        assert!(started.elapsed() < Duration::from_secs(2));
        let mut quick = Command::new("true").spawn().expect("true");
        let status = wait_at_most(&mut quick, Duration::from_secs(2)).expect("reaped");
        assert!(status.is_some_and(|s| s.success()));
    }

    #[test]
    fn native_wayland_assignments_exclude_an_outer_display() {
        let mut environment = SessionEnvironment {
            socket: "wayland-17".to_owned(),
            xwayland_display: None,
            previous: Vec::new(),
            owned: false,
            publishing: None,
        };
        assert_eq!(
            environment.assignments(),
            [
                "WAYLAND_DISPLAY=wayland-17",
                "DISPLAY=",
                "XDG_SESSION_TYPE=wayland",
                "XDG_CURRENT_DESKTOP=Livspeil",
                "XDG_SESSION_DESKTOP=livspeil",
            ]
        );

        environment.xwayland_display = Some(3);
        assert_eq!(environment.assignments()[1], "DISPLAY=:3");
    }
}
