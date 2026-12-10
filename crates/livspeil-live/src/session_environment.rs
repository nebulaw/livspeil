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
use std::process::Command;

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

/// The activation environment owned by one physical Livspeil session.
#[derive(Debug)]
pub(crate) struct SessionEnvironment {
    socket: String,
    xwayland_display: Option<u32>,
    previous: Vec<(&'static str, Option<OsString>)>,
    /// Whether at least one publication succeeded and this instance owns the
    /// activation keys it may later restore.
    owned: bool,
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
        };
        environment.publish("start");
        environment
    }

    /// Publish the private XWayland display once the Floor has made it ready.
    /// `None` is also meaningful: it removes a stale outer `DISPLAY` from the
    /// activation environment while the native Wayland path is active.
    pub(crate) fn set_xwayland_display(&mut self, display: Option<u32>) {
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

    fn publish(&mut self, operation: &'static str) {
        let assignments = self.assignments();
        match Command::new("dbus-update-activation-environment")
            .arg("--systemd")
            .args(assignments)
            .status()
        {
            Ok(status) if status.success() => {
                self.owned = true;
                tracing::debug!(operation, "session activation environment updated");
            }
            Ok(status) => {
                tracing::warn!(
                    operation,
                    status = ?status.code(),
                    "session activation environment update was rejected"
                );
            }
            Err(error) => {
                tracing::warn!(
                    operation,
                    error = %error,
                    "session activation environment is unavailable"
                );
            }
        }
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
    use super::{SessionEnvironment, names_display};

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
    fn native_wayland_assignments_exclude_an_outer_display() {
        let mut environment = SessionEnvironment {
            socket: "wayland-17".to_owned(),
            xwayland_display: None,
            previous: Vec::new(),
            owned: false,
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
