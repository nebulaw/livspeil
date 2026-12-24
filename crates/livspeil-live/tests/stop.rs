// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! N231 (A100): Live told to stop from outside, by real signals to a process of
//! its own (this test binary, started again).
#![cfg(target_os = "linux")]

use std::io::{BufRead, BufReader, Write};
use std::os::unix::process::ExitStatusExt;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use livspeil_live::stop;
use rustix::process::{Pid, Signal, kill_process};

const HOST: &str = "LIVSPEIL_TEST_STOP_HOST";

/// The process told: says when it listens and when it was told, then, as a
/// desktop whose programs are still saving, goes on for longer than the test.
#[test]
#[ignore = "started by the test below"]
fn host() {
    if std::env::var_os(HOST).is_none() {
        return;
    }
    stop::listen(|| {
        say(if stop::asked() {
            "told"
        } else {
            "woken, not told"
        })
    });
    say("listening");
    std::thread::sleep(Duration::from_secs(20));
}

fn say(line: &str) {
    let mut err = std::io::stderr();
    writeln!(err, "{line}").expect("the test reads it");
}

#[test]
fn n231_told_once_live_ends_by_itself_and_told_again_later_at_once() {
    for signal in [Signal::INT, Signal::TERM, Signal::HUP] {
        let mut child = Command::new(std::env::current_exe().expect("this binary"))
            .args(["--exact", "host", "--ignored", "--nocapture"])
            .env(HOST, "1")
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .expect("started");
        let mut lines = BufReader::new(child.stderr.take().expect("piped")).lines();
        let mut next = || lines.next().expect("a line").expect("read");
        let pid = Pid::from_child(&child);
        assert_eq!(next(), "listening");
        kill_process(pid, signal).expect("sent");
        assert_eq!(next(), "told", "{signal:?}");
        // As systemd and a closing terminal do: one request, two signals.
        kill_process(pid, Signal::HUP).expect("sent");
        assert_eq!(next(), "told", "{signal:?}, then HUP");
        std::thread::sleep(Duration::from_millis(1_200));
        assert!(child.try_wait().expect("asked").is_none(), "it goes on");
        let start = Instant::now();
        kill_process(pid, signal).expect("sent");
        let status = child.wait().expect("ended");
        assert!(start.elapsed() < Duration::from_secs(5), "{signal:?}");
        assert_eq!(status.code(), Some(stop::EXIT_CODE.into()), "{signal:?}");
        assert_eq!(status.signal(), None);
    }
}
