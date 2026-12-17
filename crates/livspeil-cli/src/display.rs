// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The one display-liveness probe, shared by `wake` and `doctor`: a display
//! counts only when its socket accepts a connection, so a stale
//! `WAYLAND_DISPLAY` left over from a restart is not mistaken for a desktop.

/// How long a connect may take before the display counts as busy, not absent.
const CONNECT_DEADLINE: std::time::Duration = std::time::Duration::from_millis(200);

/// Environment variables can survive a compositor restart or a TTY handoff.
/// Only a live local display endpoint should prevent `wake` from taking the
/// seat; a stale name is harmless and should not strand the owner on a TTY.
///
/// The probe only trusts a socket the current user owns, reached by a
/// relative `WAYLAND_DISPLAY` without leaving `XDG_RUNTIME_DIR`, and it never
/// waits more than [`CONNECT_DEADLINE`]: a listener whose backlog is full (a
/// hung compositor) is alive but busy, which counts as live.
pub(crate) fn has_live_display(env: &impl Fn(&str) -> Option<String>) -> bool {
    #[cfg(unix)]
    {
        let set = |key: &str| env(key).filter(|value| !value.trim().is_empty());
        if let Some(display) = set("WAYLAND_DISPLAY")
            && let Some(path) = wayland_socket(&display, set("XDG_RUNTIME_DIR").as_deref())
            && own_socket_answers(&path)
        {
            return true;
        }
        if let Some(display) = set("DISPLAY")
            && let Some(number) = display
                .strip_prefix(':')
                .and_then(|value| value.split('.').next())
                .and_then(|value| value.parse::<u32>().ok())
        {
            let path = std::path::Path::new("/tmp/.X11-unix").join(format!("X{number}"));
            if own_socket_answers(&path) {
                return true;
            }
        }
    }
    false
}

/// Where `WAYLAND_DISPLAY` points: an absolute path as it is, a name inside
/// `runtime` (an absolute directory) only when it is plain components.
#[cfg(unix)]
fn wayland_socket(display: &str, runtime: Option<&str>) -> Option<std::path::PathBuf> {
    use std::path::{Component, Path, PathBuf};
    if display.starts_with('/') {
        return Some(PathBuf::from(display));
    }
    let runtime = Path::new(runtime?);
    let plain = Path::new(display)
        .components()
        .all(|part| matches!(part, Component::Normal(_)));
    (runtime.is_absolute() && plain).then(|| runtime.join(display))
}

/// Whether `path` is a socket (not a link to one) owned by the current user
/// and something answers on it, or the listener is too busy to answer in time.
#[cfg(unix)]
fn own_socket_answers(path: &std::path::Path) -> bool {
    use std::os::unix::fs::{FileTypeExt, MetadataExt};
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return false;
    };
    let me = rustix::process::getuid().as_raw();
    if !meta.file_type().is_socket() || meta.uid() != me {
        return false;
    }
    let (send, receive) = std::sync::mpsc::channel();
    let target = path.to_owned();
    // The connect may block for good on a full backlog: it runs on a thread
    // that is left behind when the deadline passes (the tool exits soon).
    let spawned = std::thread::Builder::new()
        .name("display-probe".into())
        .spawn(move || {
            let _ = send.send(std::os::unix::net::UnixStream::connect(target).is_ok());
        });
    match spawned {
        Ok(_) => receive.recv_timeout(CONNECT_DEADLINE).unwrap_or(true),
        Err(_) => false,
    }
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

    #[test]
    fn a_planted_file_a_link_and_a_dotdot_name_are_not_a_display() {
        let dir = temp("hostile");
        let runtime = dir.join("run");
        std::fs::create_dir_all(&runtime).expect("runtime");
        let outside = dir.join("outside");
        let _outside_listener = UnixListener::bind(&outside).expect("bind outside");
        let runtime_text = runtime.to_string_lossy().into_owned();
        let name = |value: &'static str| {
            let runtime_text = runtime_text.clone();
            move |key: &str| match key {
                "WAYLAND_DISPLAY" => Some(value.to_owned()),
                "XDG_RUNTIME_DIR" => Some(runtime_text.clone()),
                _ => None,
            }
        };
        std::fs::write(runtime.join("planted"), "").expect("file");
        assert!(!has_live_display(&name("planted")), "a regular file");
        std::os::unix::fs::symlink(&outside, runtime.join("linked")).expect("link");
        assert!(
            !has_live_display(&name("linked")),
            "a link to a live socket"
        );
        assert!(
            !has_live_display(&name("../outside")),
            "a name leaving the runtime dir"
        );
        assert!(!has_live_display(&name("sub/../../outside")));
        // The same socket by an absolute path is a display the user chose.
        let absolute = outside.to_string_lossy().into_owned();
        let env = move |key: &str| (key == "WAYLAND_DISPLAY").then(|| absolute.clone());
        assert!(has_live_display(&env));
        let _ = std::fs::remove_dir_all(dir);
    }

    // Linux blocks a connect to a full backlog; BSD and macOS refuse it at
    // once, as they refuse a stale socket, so the two cannot be told apart.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_listener_with_a_full_backlog_is_busy_not_hung_and_counts_as_live() {
        let dir = temp("busy");
        let path = dir.join("wayland-1");
        let listener = UnixListener::bind(&path).expect("bind");
        // Never accepted: connect until further connects block.
        let (send, receive) = std::sync::mpsc::channel();
        for _ in 0..400 {
            let send = send.clone();
            let path = path.clone();
            std::thread::spawn(move || {
                let _ = send.send(std::os::unix::net::UnixStream::connect(path));
            });
        }
        std::thread::sleep(std::time::Duration::from_millis(500));
        let absolute = path.to_string_lossy().into_owned();
        let env = move |key: &str| (key == "WAYLAND_DISPLAY").then(|| absolute.clone());
        let started = std::time::Instant::now();
        assert!(has_live_display(&env));
        assert!(started.elapsed() < std::time::Duration::from_secs(2));
        drop(listener);
        drop(receive);
        let _ = std::fs::remove_dir_all(dir);
    }
}
