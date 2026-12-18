// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The Floor on bare metal (DRM/KMS). Build with
//! `cargo build -p livspeil-floor --features tty --bin floor-tty`, run from
//! a text TTY (Ctrl+Alt+F3), not from inside another compositor.
//!
//! `--list` only reads (no DRM master, no seat) and is safe anywhere.
//! `--try-screen` is the first check of the session's screen (desk spec
//! slice T1): the screen path Live will use, with a test picture.

#[cfg(target_os = "linux")]
mod list;
#[cfg(target_os = "linux")]
mod screen;

#[cfg(not(target_os = "linux"))]
fn main() {
    eprintln!("The Floor is Linux only.");
    std::process::exit(2);
}

#[cfg(target_os = "linux")]
const HELP: &str = "\
floor-tty: the Livspeil Floor on DRM/KMS (spike, untested on hardware)

USAGE: floor-tty [OPTIONS]      (run from a text TTY)

  --list               print GPUs, connectors, modes, planes and the
                       layouts both the primary plane and Live's GPU
                       take, then exit (safe: reads only, no DRM master)
  --try-screen SECS    the session's screen with a test picture for SECS
                       (default 10, at most 120), then a frame report;
                       no input is read, so the way back is the timeout
  --connector NAME     with --try-screen: light NAME (DP-1)
  --timeout SECS       exit by itself after SECS (default 120; 0 = never)
  --spawn CMD          start CMD as a client (repeatable)
  --no-blur --no-shadow --no-round --no-panel   disable effects
  --log PATH           log file (default /tmp/floor-tty.log)
  -h, --help           this text

Ctrl+Alt+Q quits, Ctrl+Alt+F1..F12 switch VT. RUST_LOG=debug for detail.
";

#[cfg(target_os = "linux")]
fn main() {
    use std::{fs::File, sync::Mutex, time::Duration};

    use livspeil_floor::tty::{Options, run};
    use tracing_subscriber::EnvFilter;

    let mut o = Options::default();
    let mut log_path = String::from("/tmp/floor-tty.log");
    let mut try_screen: Option<u64> = None;
    let mut connector: Option<String> = None;
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        let mut value = |name: &str| {
            args.next().unwrap_or_else(|| {
                eprintln!("floor-tty: {name} needs a value");
                std::process::exit(2);
            })
        };
        match a.as_str() {
            "-h" | "--help" => {
                print!("{HELP}");
                return;
            }
            "--list" => o.list_only = true,
            "--try-screen" => {
                let secs: u64 = value("--try-screen").parse().unwrap_or_else(|_| {
                    eprintln!("floor-tty: bad --try-screen");
                    std::process::exit(2);
                });
                try_screen = Some(secs.clamp(1, 120));
            }
            "--connector" => connector = Some(value("--connector")),
            "--timeout" => {
                let secs: u64 = value("--timeout").parse().unwrap_or_else(|_| {
                    eprintln!("floor-tty: bad --timeout");
                    std::process::exit(2);
                });
                o.timeout = (secs > 0).then(|| Duration::from_secs(secs));
            }
            "--spawn" => o.spawn.push(value("--spawn")),
            "--log" => log_path = value("--log"),
            "--no-blur" => o.fx.blur = false,
            "--no-shadow" => o.fx.shadows = false,
            "--no-round" => o.fx.rounded = false,
            "--no-panel" => o.panel = None,
            other => {
                eprintln!("floor-tty: unknown option {other} (try --help)");
                std::process::exit(2);
            }
        }
    }

    if o.list_only {
        std::process::exit(list::run());
    }
    // Inside a desktop the seat is taken; refuse before trying.
    for var in ["WAYLAND_DISPLAY", "DISPLAY"] {
        if std::env::var_os(var).is_some() {
            eprintln!("floor-tty: {var} is set: run from a text console (Ctrl+Alt+F3)");
            std::process::exit(2);
        }
    }

    // On a bare TTY stderr is the console the Floor is drawing over, so log
    // to a file the owner can send back.
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    match File::create(&log_path) {
        Ok(file) => tracing_subscriber::fmt()
            .with_env_filter(filter)
            .with_ansi(false)
            .with_writer(Mutex::new(file))
            .init(),
        Err(e) => {
            tracing_subscriber::fmt().with_env_filter(filter).init();
            tracing::error!(path = %log_path, error = %e, "floor-tty: cannot create log file");
        }
    }
    if let Some(secs) = try_screen {
        match screen::run(Duration::from_secs(secs), connector) {
            Ok(report) => println!("{report}"),
            Err(e) => {
                tracing::error!(error = %e, "floor-tty: test screen failed");
                std::process::exit(1);
            }
        }
        return;
    }
    livspeil_floor::open_files::raise_limit();
    if let Err(e) = run(o) {
        tracing::error!(error = %e, "floor-tty: session failed");
        std::process::exit(1);
    }
}
