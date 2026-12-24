// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later
#![cfg(target_os = "linux")]

//! The process's file descriptors (A75). Each case changes the process's
//! open-files limit, so it runs alone in a child process of this test
//! binary (its `…_alone` half, ignored in a normal run), with its own
//! `XDG_RUNTIME_DIR` for the server's socket.

use std::{
    fs::File,
    os::{
        fd::AsFd,
        unix::{fs::FileExt, net::UnixStream},
    },
    path::PathBuf,
    process::Command,
    sync::mpsc::{self, Receiver},
    thread,
    time::Duration,
};

use livspeil_floor::{
    DmabufLayout, open_files,
    server::{FromFloor, Server, ServerOptions, ToFloor},
};
use rustix::process::{Resource, Rlimit, getrlimit, setrlimit};
use smithay_client_toolkit::reexports::protocols::wp::{
    linux_dmabuf::zv1::client::{
        zwp_linux_buffer_params_v1::{self, ZwpLinuxBufferParamsV1},
        zwp_linux_dmabuf_v1::ZwpLinuxDmabufV1,
    },
    linux_drm_syncobj::v1::client::{
        wp_linux_drm_syncobj_manager_v1::WpLinuxDrmSyncobjManagerV1,
        wp_linux_drm_syncobj_timeline_v1::WpLinuxDrmSyncobjTimelineV1,
    },
};
use wayland_client::{
    Connection, Dispatch, DispatchError, EventQueue, QueueHandle,
    backend::WaylandError,
    delegate_noop,
    globals::{GlobalListContents, registry_queue_init},
    protocol::{
        wl_buffer::WlBuffer,
        wl_registry::{self, WlRegistry},
        wl_shm::{self, WlShm},
        wl_shm_pool::WlShmPool,
    },
};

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
    for skipped in stderr.lines().filter(|line| line.starts_with("SKIPPING")) {
        eprintln!("{skipped}");
    }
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
            xwayland_policy: livspeil_floor::server::XwaylandPolicy::default(),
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

/// A client that only uses `wl_shm`.
struct ShmUser;

impl Dispatch<WlRegistry, GlobalListContents> for ShmUser {
    fn event(
        _: &mut Self,
        _: &WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

delegate_noop!(ShmUser: ignore WlShm);
delegate_noop!(ShmUser: ignore WlShmPool);
delegate_noop!(ShmUser: ignore WlBuffer);
delegate_noop!(ShmUser: ignore ZwpLinuxDmabufV1);
delegate_noop!(ShmUser: ignore ZwpLinuxBufferParamsV1);
delegate_noop!(ShmUser: ignore WpLinuxDrmSyncobjManagerV1);
delegate_noop!(ShmUser: ignore WpLinuxDrmSyncobjTimelineV1);

/// A client of `server` with its `wl_shm`.
fn shm_client(server: &Server) -> (EventQueue<ShmUser>, WlShm) {
    let (ours, theirs) = UnixStream::pair().expect("socket pair");
    server.send(ToFloor::AddClient(ours));
    let conn = Connection::from_socket(theirs).expect("connection");
    let (globals, queue) = registry_queue_init::<ShmUser>(&conn).expect("globals");
    let shm = globals
        .bind::<WlShm, _, _>(&queue.handle(), 1..=1, ())
        .expect("wl_shm");
    (queue, shm)
}

/// The descriptors this process has open.
fn open_descriptors() -> usize {
    std::fs::read_dir("/proc/self/fd")
        .expect("/proc/self/fd")
        .count()
}

/// N177: a client that makes more pools than it may hold gets a protocol
/// error and gives them all back; another client goes on.
#[test]
fn n177_a_client_with_too_many_pools_is_cut_off_and_others_go_on() {
    run_alone("n177_alone");
}

#[test]
#[ignore = "run by n177_… in a process of its own"]
fn n177_alone() {
    if !alone() {
        return;
    }
    // A quarter of 256: each client may hold 64 pool files.
    set_soft_limit(256);
    let (server, _rx) = Server::start(
        ServerOptions {
            output: (1280, 800),
            scale: 1.0,
            listen: false,
            xwayland: false,
            xwayland_policy: livspeil_floor::server::XwaylandPolicy::default(),
            presentation: false,
            layer_shell: false,
            text_input: false,
            unrefreshed_answer: Duration::from_secs(600),
        },
        || {},
    )
    .expect("server");
    let runtime = PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR").expect("runtime dir"));
    let file = File::create(runtime.join("pool")).expect("pool file");
    file.set_len(4096).expect("pool size");

    let (mut hostile, hostile_shm) = shm_client(&server);
    let (mut other, other_shm) = shm_client(&server);
    let before = open_descriptors();
    let pools: Vec<WlShmPool> = (0..64)
        .map(|_| hostile_shm.create_pool(file.as_fd(), 4096, &hostile.handle(), ()))
        .collect();
    hostile
        .roundtrip(&mut ShmUser)
        .expect("64 pools are allowed");
    assert!(
        open_descriptors() >= before + 64,
        "the server holds the pools"
    );

    let _one_too_many = hostile_shm.create_pool(file.as_fd(), 4096, &hostile.handle(), ());
    let refused = hostile.roundtrip(&mut ShmUser);
    let Err(DispatchError::Backend(WaylandError::Protocol(error))) = refused else {
        panic!("the 65th pool was not refused: {refused:?}");
    };
    assert_eq!(error.object_interface, "wl_shm");
    assert_eq!(error.code, wl_shm::Error::InvalidFd as u32);
    drop(pools);

    // The other client goes on: a pool, a buffer and a round trip.
    let pool = other_shm.create_pool(file.as_fd(), 4096, &other.handle(), ());
    let _buffer = pool.create_buffer(0, 16, 16, 64, wl_shm::Format::Argb8888, &other.handle(), ());
    other
        .roundtrip(&mut ShmUser)
        .expect("the other client goes on");
    // The cut-off client's files are given back.
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while open_descriptors() > before + 8 && std::time::Instant::now() < deadline {
        other
            .roundtrip(&mut ShmUser)
            .expect("the other client goes on");
        thread::sleep(Duration::from_millis(20));
    }
    assert!(
        open_descriptors() <= before + 8,
        "the pools were kept: {} open, {before} before",
        open_descriptors()
    );
    drop(server);
}

/// ARGB8888, linear: the one layout the servers here offer.
const ARGB: u32 = 0x3432_5241;
const LINEAR: u64 = 0;

/// A server whose clients may hold 64 files each, offering DMA-BUF on render
/// node 226:128 (which need not be there).
fn gpu_server() -> Server {
    set_soft_limit(256);
    let (server, _rx) = Server::start(
        ServerOptions {
            output: (1280, 800),
            scale: 1.0,
            listen: false,
            xwayland: false,
            xwayland_policy: livspeil_floor::server::XwaylandPolicy::default(),
            presentation: false,
            layer_shell: false,
            text_input: false,
            unrefreshed_answer: Duration::from_secs(600),
        },
        || {},
    )
    .expect("server");
    server.send(ToFloor::Dmabuf {
        render_node: (226 << 8) | 128,
        layouts: vec![DmabufLayout {
            format: ARGB,
            modifier: LINEAR,
            plane_count: 1,
            max_width: 4096,
            max_height: 4096,
        }],
        memory: None,
    });
    server
}

/// A client of `server` with the global `I`, if it is offered.
fn client_with<I>(server: &Server, version: u32) -> (EventQueue<ShmUser>, Option<I>)
where
    I: wayland_client::Proxy + 'static,
    ShmUser: Dispatch<I, ()>,
{
    let (ours, theirs) = UnixStream::pair().expect("socket pair");
    server.send(ToFloor::AddClient(ours));
    let conn = Connection::from_socket(theirs).expect("connection");
    let (globals, queue) = registry_queue_init::<ShmUser>(&conn).expect("globals");
    let global = globals
        .bind::<I, _, _>(&queue.handle(), version..=version, ())
        .ok();
    (queue, global)
}

/// A file standing in for a plane of 16 by 16 pixels.
fn plane_file() -> File {
    let runtime = PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR").expect("runtime dir"));
    let path = runtime.join("plane");
    let file = File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)
        .expect("plane file");
    file.set_len(16 * 64).expect("plane size");
    file
}

/// Parameters of a DMA-BUF with `plane` as their only one.
fn params_with(
    queue: &EventQueue<ShmUser>,
    dmabuf: &ZwpLinuxDmabufV1,
    plane: &File,
) -> ZwpLinuxBufferParamsV1 {
    let params = dmabuf.create_params(&queue.handle(), ());
    params.add(plane.as_fd(), 0, 0, 64, 0, 0);
    params
}

/// The descriptors open come down to `most` within 5 s.
fn descriptors_fall_to(most: usize) {
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while open_descriptors() > most && std::time::Instant::now() < deadline {
        thread::sleep(Duration::from_millis(20));
    }
    assert!(open_descriptors() <= most, "{} open", open_descriptors());
}

/// N198 (A94): the planes of a client's DMA-BUFs are files it makes the Floor
/// hold, counted from the request that hands them over: buffers destroyed give
/// theirs back, and a client past its cap is cut off.
#[test]
fn n198_a_client_with_too_many_planes_is_cut_off_and_others_go_on() {
    run_alone("n198_alone");
}

#[test]
#[ignore = "run by n198_… in a process of its own"]
fn n198_alone() {
    if !alone() {
        return;
    }
    let server = gpu_server();
    let plane = plane_file();
    let (mut other, _shm) = shm_client(&server);
    let (mut hostile, dmabuf) = client_with::<ZwpLinuxDmabufV1>(&server, 3);
    let dmabuf = dmabuf.expect("linux-dmabuf");
    let before = open_descriptors();

    // Three times its cap, but never more than its cap at once.
    for _ in 0..3 {
        let buffers: Vec<(ZwpLinuxBufferParamsV1, WlBuffer)> = (0..64)
            .map(|_| {
                let params = params_with(&hostile, &dmabuf, &plane);
                let flags = zwp_linux_buffer_params_v1::Flags::empty();
                let buffer = params.create_immed(16, 16, ARGB, flags, &hostile.handle(), ());
                (params, buffer)
            })
            .collect();
        hostile
            .roundtrip(&mut ShmUser)
            .expect("64 planes are allowed");
        assert!(open_descriptors() >= before + 64, "the server holds them");
        for (params, buffer) in buffers {
            params.destroy();
            buffer.destroy();
        }
        hostile.roundtrip(&mut ShmUser).expect("destroyed");
    }

    // Planes of buffers never made count too.
    let _kept: Vec<ZwpLinuxBufferParamsV1> = (0..64)
        .map(|_| params_with(&hostile, &dmabuf, &plane))
        .collect();
    hostile
        .roundtrip(&mut ShmUser)
        .expect("64 planes are allowed");
    let _one_too_many = params_with(&hostile, &dmabuf, &plane);
    assert!(
        hostile.roundtrip(&mut ShmUser).is_err(),
        "the 65th plane was not refused"
    );
    descriptors_fall_to(before + 8);
    other
        .roundtrip(&mut ShmUser)
        .expect("the other client goes on");
    drop(server);
}

struct RenderNode(File);

impl AsFd for RenderNode {
    fn as_fd(&self) -> std::os::fd::BorrowedFd<'_> {
        self.0.as_fd()
    }
}
impl drm::Device for RenderNode {}
impl drm::control::Device for RenderNode {}

/// N199 (A94): as N198, for the timelines of explicit sync.
#[test]
fn n199_a_client_with_too_many_timelines_is_cut_off_and_others_go_on() {
    run_alone("n199_alone");
}

#[test]
#[ignore = "run by n199_… in a process of its own"]
fn n199_alone() {
    use drm::control::Device;
    if !alone() {
        return;
    }
    let server = gpu_server();
    let (mut other, _shm) = shm_client(&server);
    let (mut hostile, manager) = client_with::<WpLinuxDrmSyncobjManagerV1>(&server, 1);
    let node = File::options()
        .read(true)
        .write(true)
        .open("/dev/dri/renderD128");
    let (Some(manager), Ok(node)) = (manager, node) else {
        eprintln!("SKIPPING n199: no explicit sync on render node 226:128");
        return;
    };
    let node = RenderNode(node);
    let syncobj = node.create_syncobj(false).expect("syncobj");
    let fd = node.syncobj_to_fd(syncobj, false).expect("syncobj fd");
    let before = open_descriptors();
    let import =
        |hostile: &EventQueue<ShmUser>| manager.import_timeline(fd.as_fd(), &hostile.handle(), ());

    for _ in 0..3 {
        let timelines: Vec<_> = (0..64).map(|_| import(&hostile)).collect();
        hostile
            .roundtrip(&mut ShmUser)
            .expect("64 timelines are allowed");
        timelines.iter().for_each(|timeline| timeline.destroy());
        hostile.roundtrip(&mut ShmUser).expect("destroyed");
    }
    let _kept: Vec<_> = (0..65).map(|_| import(&hostile)).collect();
    assert!(
        hostile.roundtrip(&mut ShmUser).is_err(),
        "the 65th timeline was not refused"
    );
    descriptors_fall_to(before + 8);
    other
        .roundtrip(&mut ShmUser)
        .expect("the other client goes on");
    drop(server);
}
