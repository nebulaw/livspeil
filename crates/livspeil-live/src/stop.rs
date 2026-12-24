// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Being told to stop from outside: Ctrl+C in the terminal, a closed terminal,
//! the machine shutting down (`SIGINT`, `SIGHUP`, `SIGTERM`). Live then ends as
//! when the person leaves, so that its programs are asked to stop first; told
//! again later, it ends at once.

use std::sync::OnceLock;
use std::time::{Duration, Instant};

/// What a program stopped by a signal exits with, as shells know it.
pub const EXIT_CODE: u8 = 130;

/// Signals this close to the first are the same request: systemd ends a login
/// session with `SIGTERM` and `SIGHUP` together, and a closing terminal's
/// `SIGHUP` can come from the kernel and from the shell.
const SAME_REQUEST: Duration = Duration::from_secs(1);

/// When Live was first told.
static ASKED: OnceLock<Instant> = OnceLock::new();

/// Listen from now on; `wake` is called from another thread when Live is told.
/// Without this, or when it fails (the log says so), a signal ends the process
/// where it is.
pub fn listen(wake: impl Fn() + Send + 'static) {
    let told = move || {
        let first = *ASKED.get_or_init(Instant::now);
        if first.elapsed() > SAME_REQUEST {
            std::process::exit(EXIT_CODE.into());
        }
        wake();
    };
    if let Err(error) = ctrlc::set_handler(told) {
        tracing::warn!(%error, "cannot listen for being told to stop");
    }
}

/// Whether Live was told to stop.
#[must_use]
pub fn asked() -> bool {
    ASKED.get().is_some()
}
