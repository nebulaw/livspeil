// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later
#![cfg(target_os = "linux")]

//! The process's file descriptors (A75). Each case changes the process's
//! open-files limit, so it runs alone in a child process of this test
//! binary (its `…_alone` half, ignored in a normal run), with its own
//! `XDG_RUNTIME_DIR` for the server's socket.

use std::{
    fs::File,
    os::unix::{fs::FileExt, net::UnixStream},
    path::PathBuf,
    process::Command,
    sync::mpsc::{self, Receiver},
    thread,
    time::Duration,
};

use livspeil_floor::{
    open_files,
    server::{FromFloor, Server, ServerOptions},
};
use rustix::process::{Resource, Rlimit, getrlimit, setrlimit};
use wayland_client::Connection;

/// Set in the child process that runs one case alone.
const ALONE: &str = "LIVSPEIL_DESCRIPTORS_ALONE";

/// Run the ignored test `case` alone in a child process with a runtime
/// directory of its own, and fail with its output if it failed.
fn run_alone(case: &str) {
    let dir = std::env::temp_dir().join(format!("livspeil-{case}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("runtime dir");
    let exe = std::env::current_exe().expect("test binary");
    let out = Command::new(exe)
        .args([
            case,
            "--exact",
            "--ignored",
            "--nocapture",
            "--test-threads=1",
        ])
        .env(ALONE, "1")
        .env("XDG_RUNTIME_DIR", &dir)
        .env_remove("WAYLAND_DISPLAY")
        .env_remove("WAYLAND_SOCKET")
        .env_remove("DISPLAY")
        .output()
        .expect("run the case alone");
    let _ = std::fs::remove_dir_all(&dir);
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        out.status.success() && stdout.contains("1 passed"),
        "{case} failed alone:\n{stdout}\n{stderr}"
    );
}

/// The case runs only in the child [`run_alone`] starts.
fn alone() -> bool {
    std::env::var_os(ALONE).is_some()
}

fn set_soft_limit(soft: u64) {
    let hard = getrlimit(Resource::Nofile).maximum;
    setrlimit(
        Resource::Nofile,
        Rlimit {
            current: Some(soft),
            maximum: hard,
        },
    )
    .expect("lower the soft limit");
}

fn listening_server() -> (Server, Receiver<FromFloor>, PathBuf) {
    let (server, rx) = Server::start(
        ServerOptions {
            output: (1280, 800),
            scale: 1.0,
            listen: true,
            xwayland: false,
            presentation: false,
            layer_shell: false,
            text_input: false,
            unrefreshed_answer: Duration::from_secs(600),
        },
        || {},
    )
    .expect("server");
    let runtime = std::env::var_os("XDG_RUNTIME_DIR").expect("runtime dir");
    let path = PathBuf::from(runtime).join(server.socket_name().expect("listening"));
    (server, rx, path)
}

/// Open files until the process has none left, then give one back.
fn exhaust_but_one() -> Vec<File> {
    let mut held = Vec::new();
    loop {
        match File::open("/dev/null") {
            Ok(file) => held.push(file),
            Err(e) if e.raw_os_error() == Some(rustix::io::Errno::MFILE.raw_os_error()) => break,
            Err(e) => panic!("unexpected error while exhausting: {e}"),
        }
    }
    held.pop();
    held
}

/// The process's CPU time in clock ticks, read from a file opened before
/// the descriptors run out.
struct CpuTime(File);

impl CpuTime {
    fn open() -> Self {
        Self(File::open("/proc/self/stat").expect("/proc/self/stat"))
    }

    fn ticks(&self) -> u64 {
        let mut buf = [0u8; 1024];
        let n = self.0.read_at(&mut buf, 0).expect("read stat");
        let stat = String::from_utf8_lossy(&buf[..n]);
        // After the command's `)`: state is field 3, utime 14, stime 15.
        let rest = &stat[stat.rfind(')').expect("comm") + 2..];
        let fields: Vec<&str> = rest.split_whitespace().collect();
        fields[11].parse::<u64>().expect("utime") + fields[12].parse::<u64>().expect("stime")
    }
}

/// A round trip on `conn`, or `None` when it did not finish within `limit`.
fn roundtrip_within(conn: Connection, limit: Duration) -> Option<Result<usize, String>> {
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let _ = tx.send(conn.roundtrip().map_err(|e| e.to_string()));
    });
    rx.recv_timeout(limit).ok()
}

/// N175: with every descriptor in use, an app that connects waits; the
/// server goes on, does not spin, and lets the app in once some are free.
#[test]
fn n175_out_of_descriptors_an_app_waits_and_the_session_goes_on() {
    run_alone("n175_alone");
}

#[test]
#[ignore = "run by n175_… in a process of its own"]
fn n175_alone() {
    if !alone() {
        return;
    }
    set_soft_limit(128);
    let (server, rx, path) = listening_server();
    let cpu = CpuTime::open();

    let held = exhaust_but_one();
    let stream = UnixStream::connect(&path).expect("connect");
    let before = cpu.ticks();
    thread::sleep(Duration::from_millis(800));
    let spent = cpu.ticks() - before;
    let stopped: Vec<String> = rx
        .try_iter()
        .filter_map(|m| match m {
            FromFloor::Stopped(why) => Some(why),
            _ => None,
        })
        .collect();
    assert!(stopped.is_empty(), "the server stopped: {stopped:?}");
    // Retrying with a backoff, not a busy loop: well under a quarter of
    // the 0.8 s (80 ticks at the usual 100 Hz).
    assert!(spent < 20, "the server spun: {spent} ticks in 0.8 s");

    drop(held);
    let conn = Connection::from_socket(stream).expect("connection");
    let answer = roundtrip_within(conn, Duration::from_secs(10));
    assert!(
        matches!(answer, Some(Ok(_))),
        "the waiting app was not let in: {answer:?}"
    );
    drop(server);
}

/// The soft "Max open files" in a `/proc/<pid>/limits` text.
fn soft_limit_in(limits: &str) -> Option<u64> {
    limits
        .lines()
        .find(|line| line.starts_with("Max open files"))?
        .split_whitespace()
        .nth(3)?
        .parse()
        .ok()
}

/// N176: the session raises its soft limit to the hard one; a program it
/// starts, directly or through a shell, gets the one it was given.
#[test]
fn n176_the_session_raises_its_limit_and_its_programs_get_the_old_one() {
    run_alone("n176_alone");
}

#[test]
#[ignore = "run by n176_… in a process of its own"]
fn n176_alone() {
    if !alone() {
        return;
    }
    let hard = getrlimit(Resource::Nofile).maximum.expect("a hard limit");
    assert!(hard > 200, "the hard limit {hard} leaves nothing to raise");
    set_soft_limit(200);

    open_files::raise_limit();
    assert_eq!(getrlimit(Resource::Nofile).current, Some(hard));
    assert_eq!(open_files::original_limit(), Some(200));

    let direct = open_files::program_command("cat")
        .expect("cat")
        .arg("/proc/self/limits")
        .output()
        .expect("run cat");
    let shell = open_files::shell_command("cat /proc/self/limits")
        .output()
        .expect("run sh");
    for out in [direct, shell] {
        assert!(out.status.success());
        assert_eq!(
            soft_limit_in(&String::from_utf8_lossy(&out.stdout)),
            Some(200)
        );
    }
    // Once is enough: a second call changes nothing.
    open_files::raise_limit();
    assert_eq!(open_files::original_limit(), Some(200));
}
