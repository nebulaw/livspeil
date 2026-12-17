// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! `livspeil doctor`: read-only hardware and session preflight checks.
//!
//! The doctor deliberately reads sysfs, `/dev` metadata and environment
//! variables only. It never opens a DRM node, starts libseat, changes a mode,
//! or takes a seat.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use crate::usage;

const HELP: &str = "livspeil doctor: read-only checks of this machine

Checks the GPU, driver, connected monitors and modes. Variable refresh is not
probed: the kernel exposes no read-only file for it. A desktop counts as
running only when its display socket accepts a connection (the same probe as
wake). Seat ownership is not claimed or inferred: only a real session start
can verify it.
";
const MAX_ENTRIES: usize = 4096;

/// Run the read-only checks.
pub fn run(args: impl Iterator<Item = String>) -> ExitCode {
    let args = args.collect::<Vec<_>>();
    match args.as_slice() {
        [] => {
            for line in report(Path::new("/sys"), Path::new("/dev"), |key| {
                std::env::var(key).ok()
            }) {
                println!("{line}");
            }
            ExitCode::SUCCESS
        }
        [flag] if flag == "-h" || flag == "--help" => {
            print!("{HELP}");
            ExitCode::SUCCESS
        }
        [other, ..] => usage(&format!("doctor: unexpected '{other}'")),
    }
}

/// Produce the report from injectable roots, without any device access.
fn report(sys: &Path, dev: &Path, env: impl Fn(&str) -> Option<String>) -> Vec<String> {
    let cards = card_nodes(&dev.join("dri"));
    let drm = sys.join("class/drm");
    let connectors = connector_paths(&drm);
    let connected = connectors
        .iter()
        .filter(|path| read_trimmed(&path.join("status")).as_deref() == Some("connected"))
        .collect::<Vec<_>>();
    let drivers = cards
        .iter()
        .filter_map(|card| {
            let name = card.file_name()?.to_string_lossy();
            let link = sys.join("class/drm").join(&*name).join("device/driver");
            fs::read_link(link).ok().and_then(|path| {
                path.file_name()
                    .map(|name| name.to_string_lossy().into_owned())
            })
        })
        .collect::<Vec<_>>();
    let mode_count = connected
        .iter()
        .map(|path| read_trimmed(&path.join("modes")).map_or(0, |modes| modes.lines().count()))
        .sum::<usize>();
    let driver_text = if drivers.is_empty() {
        "not reported".to_owned()
    } else {
        drivers.join(", ")
    };
    let display = crate::display::has_live_display(&env);
    let seat = if display {
        "not applicable: a desktop display is published; use try inside it"
    } else if cfg!(target_os = "linux") {
        "not verified: doctor never acquires the seat; run wake from a local console"
    } else {
        "not applicable on this platform"
    };
    vec![
        format!(
            "GPU: {}",
            if cards.is_empty() {
                "not found in /dev/dri"
            } else {
                "DRM device metadata found"
            }
        ),
        format!("Driver: {driver_text}"),
        format!(
            "Monitor: {}",
            if connected.is_empty() {
                "no connected connector reported".to_owned()
            } else {
                connected
                    .iter()
                    .filter_map(|path| path.file_name())
                    .map(|name| name.to_string_lossy().into_owned())
                    .collect::<Vec<_>>()
                    .join(", ")
            }
        ),
        format!("Modes: {mode_count} mode(s) reported by connected monitors"),
        "Variable refresh: not probed (the kernel publishes no sysfs file for it; it is negotiated when a session starts)".to_owned(),
        format!("Seat access: {seat}"),
    ]
}

fn card_nodes(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    entries
        .take(MAX_ENTRIES)
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| {
            path.file_name()
                .is_some_and(|name| name.to_string_lossy().starts_with("card"))
        })
        .collect()
}

fn connector_paths(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    entries
        .take(MAX_ENTRIES)
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| {
            path.file_name().is_some_and(|name| {
                let name = name.to_string_lossy();
                name.starts_with("card") && name.contains('-')
            })
        })
        .collect()
}

fn read_trimmed(path: &Path) -> Option<String> {
    fs::read_to_string(path)
        .ok()
        .map(|text| text.trim().to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    #[test]
    fn report_reads_metadata_without_opening_devices() {
        let dir = std::env::temp_dir().join(format!("livspeil-doctor-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("tempdir");
        let sys = dir.join("sys");
        let dev = dir.join("dev");
        fs::create_dir_all(sys.join("class/drm/card0/device")).expect("sys");
        fs::create_dir_all(sys.join("class/drm/card0-HDMI-A-1")).expect("connector");
        fs::create_dir_all(dev.join("dri")).expect("dev");
        fs::write(dev.join("dri/card0"), "not a device").expect("card");
        symlink("/drivers/i915", sys.join("class/drm/card0/device/driver")).expect("driver");
        fs::write(sys.join("class/drm/card0-HDMI-A-1/status"), "connected\n").expect("status");
        fs::write(sys.join("class/drm/card0-HDMI-A-1/modes"), "1920x1080\n").expect("modes");
        let lines = report(&sys, &dev, |_| None);
        assert!(lines.iter().any(|line| line == "Driver: i915"));
        assert!(lines.iter().any(|line| line.contains("1 mode(s)")));
        assert!(
            lines
                .iter()
                .any(|l| l.starts_with("Variable refresh: not probed"))
        );
        let _ = fs::remove_dir_all(dir);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_stale_display_name_does_not_hide_the_seat_note() {
        let dir =
            std::env::temp_dir().join(format!("livspeil-doctor-stale-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("tempdir");
        let runtime = dir.to_string_lossy().into_owned();
        let lines = report(&dir, &dir, |key| match key {
            "WAYLAND_DISPLAY" => Some("wayland-9".to_owned()),
            "XDG_RUNTIME_DIR" => Some(runtime.clone()),
            _ => None,
        });
        assert!(
            lines
                .iter()
                .any(|l| l.starts_with("Seat access: not verified"))
        );
        let _ = fs::remove_dir_all(dir);
    }
}
