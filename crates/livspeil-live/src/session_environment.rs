// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Session-owned activation environment for Linux `--session`.
//!
//! Explicitly spawned clients receive their environment from the Floor
//! launcher. D-Bus-activated services do not: the user bus and systemd user
//! manager keep their own activation environment. This module synchronizes
//! only the variables that describe the Livspeil session, and best-effort
//! restores the values inherited by this process when the session ends.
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
        if self.owned {
            self.restore();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::SessionEnvironment;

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
