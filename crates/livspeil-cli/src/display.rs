// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The one display-liveness probe, shared by `wake` and `doctor`: a display
//! counts only when its socket accepts a connection, so a stale
//! `WAYLAND_DISPLAY` left over from a restart is not mistaken for a desktop.

/// Environment variables can survive a compositor restart or a TTY handoff.
/// Only a live local display endpoint should prevent `wake` from taking the
/// seat; a stale name is harmless and should not strand the owner on a TTY.
pub(crate) fn has_live_display(env: &impl Fn(&str) -> Option<String>) -> bool {
    #[cfg(unix)]
    {
        if let Some(display) = env("WAYLAND_DISPLAY").filter(|value| !value.trim().is_empty()) {
            let path = if display.starts_with('/') {
                Some(std::path::PathBuf::from(display))
            } else {
                env("XDG_RUNTIME_DIR")
                    .filter(|value| !value.trim().is_empty())
                    .map(|runtime| std::path::Path::new(&runtime).join(display))
            };
            if path.is_some_and(|path| std::os::unix::net::UnixStream::connect(path).is_ok()) {
                return true;
            }
        }

        if let Some(display) = env("DISPLAY").filter(|value| !value.trim().is_empty())
            && let Some(number) = display
                .strip_prefix(':')
                .and_then(|value| value.split('.').next())
                .and_then(|value| value.parse::<u32>().ok())
        {
            let path = std::path::Path::new("/tmp/.X11-unix").join(format!("X{number}"));
            if std::os::unix::net::UnixStream::connect(path).is_ok() {
                return true;
            }
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::has_live_display;
    use std::os::unix::net::UnixListener;

    fn temp(tag: &str) -> std::path::PathBuf {
        let dir =
            std::env::temp_dir().join(format!("livspeil-display-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("tempdir");
        dir
    }

    #[test]
    fn a_stale_name_is_not_a_display_and_a_listening_socket_is() {
        let dir = temp("probe");
        let runtime = dir.to_string_lossy().into_owned();
        let env = |key: &str| match key {
            "WAYLAND_DISPLAY" => Some("wayland-9".to_owned()),
            "XDG_RUNTIME_DIR" => Some(runtime.clone()),
            _ => None,
        };
        assert!(!has_live_display(&env), "no socket yet");
        std::fs::write(dir.join("wayland-9"), "").expect("stale file");
        assert!(!has_live_display(&env), "a plain file is stale");
        std::fs::remove_file(dir.join("wayland-9")).expect("rm");
        let _listener = UnixListener::bind(dir.join("wayland-9")).expect("bind");
        assert!(has_live_display(&env));
        let _ = std::fs::remove_dir_all(dir);
    }
}
