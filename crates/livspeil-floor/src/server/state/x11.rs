// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! XWayland (desk spec slice X1): the Floor starts `Xwayland` when Live
//! asks ([`ToFloor::StartXwayland`]) and is its X11 window manager
//! (Smithay's `X11Wm`). X11 windows go to Live as Wayland toplevels do,
//! through the surface XWayland associates with each; override-redirect
//! windows (menus, tooltips) go as overlays ([`FromFloor::Overlay`]).

use std::os::fd::OwnedFd;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

use rustix::process::{Pid, PidfdFlags, Signal, pidfd_open, pidfd_send_signal};
use smithay::{
    desktop::PopupKind,
    input::{
        Seat,
        keyboard::{KeyboardTarget, KeysymHandle, ModifiersState},
    },
    reexports::wayland_server::{Client, Resource, protocol::wl_surface::WlSurface},
    utils::{IsAlive, Logical, Rectangle, Serial},
    wayland::{
        compositor::{BufferAssignment, get_role},
        seat::WaylandFocus,
        selection::SelectionTarget,
        xwayland_shell::{XWAYLAND_SHELL_ROLE, XWaylandShellHandler, XWaylandShellState},
    },
    xwayland::{
        X11Surface, X11Wm, XWayland, XWaylandClientData, XwmHandler,
        xwm::{Reorder, ResizeEdge, WmWindowProperty, X11Window, XwmId},
    },
};

mod deadline;
mod life;
mod reader;
mod watchdog;

pub(super) use self::life::Keeper;
use super::super::picture::Area;
use super::super::xwayland::XwaylandExit;
use super::{
    ClientKey, Data, FromFloor, ServerState, Shell, Window, WindowId, clamp_size, signal,
    take_commit,
};
use smithay::backend::input::KeyState;
use smithay::wayland::drm_syncobj::DrmSyncPoint;

/// The display numbers tried for XWayland, first first. `:0` is left to
/// a desktop's own X server.
const DISPLAYS: std::ops::RangeInclusive<u32> = 1..=32;

/// Return whether a process named by an X11 lock file still exists.
///
/// X servers normally remove both the lock and socket on exit, but a killed
/// compositor can leave them behind. Treating their mere existence as an
/// active server eventually exhausts the small display range. A PID reused
/// by an unrelated process is kept occupied too: the lock is authoritative
/// while its PID exists, regardless of that process's command line.
fn lock_owner_alive(pid: u32) -> bool {
    Path::new("/proc").join(pid.to_string()).exists()
}

fn display_paths_at(root: &Path, number: u32) -> (PathBuf, PathBuf) {
    (
        root.join(format!(".X{number}-lock")),
        root.join(".X11-unix").join(format!("X{number}")),
    )
}

/// Whether the X11 socket still accepts a connection. A socket without a
/// listener is a stale filesystem entry; other errors are treated as active
/// because removing an entry whose state is uncertain is unsafe.
fn x11_socket_active(socket: &Path) -> bool {
    match UnixStream::connect(socket) {
        Ok(_) => true,
        Err(error)
            if matches!(
                error.kind(),
                std::io::ErrorKind::ConnectionRefused | std::io::ErrorKind::NotFound
            ) =>
        {
            false
        }
        Err(_) => true,
    }
}

/// Check a display and reclaim artifacts left by a dead XWayland owner.
fn display_taken(number: u32) -> bool {
    display_taken_at(Path::new("/tmp"), number)
}

fn display_taken_at(root: &Path, number: u32) -> bool {
    let Some(_reclaiming) = Reclaiming::take(root) else {
        return true;
    };
    let (lock, socket) = display_paths_at(root, number);
    let stale = match read_lock(&lock) {
        Ok(read) => read,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            if x11_socket_active(&socket) {
                return true;
            }
            if socket.exists() {
                let _ = std::fs::remove_file(&socket);
                tracing::info!(x_display = number, "reclaimed stale X11 socket");
            }
            return false;
        }
        Err(_) => return true,
    };
    let Some(pid) = std::str::from_utf8(&stale.contents)
        .ok()
        .and_then(|contents| contents.trim().parse::<u32>().ok())
    else {
        return true;
    };
    if lock_owner_alive(pid) || x11_socket_active(&socket) {
        return true;
    }

    // Only remove the socket after proving both the lock owner and listener
    // are gone. If the PID was reused by an unrelated process, or an active
    // server has a stale lock, the display remains occupied and untouched.
    if !remove_stale_lock(&lock, &stale) {
        return true;
    }
    let _ = std::fs::remove_file(socket);
    tracing::info!(
        x_display = number,
        owner_pid = pid,
        "reclaimed stale X11 display"
    );
    false
}

/// A lock file as it was read: what it said, and which file it was.
#[derive(Debug, PartialEq, Eq)]
struct LockRead {
    contents: Vec<u8>,
    /// Its device and inode.
    file: (u64, u64),
}

/// Read a lock file (its first bytes: a lock holds a PID and a newline).
fn read_lock(path: &Path) -> std::io::Result<LockRead> {
    use std::io::Read as _;
    use std::os::unix::fs::MetadataExt as _;
    let file = std::fs::File::open(path)?;
    let meta = file.metadata()?;
    let mut contents = Vec::new();
    file.take(64).read_to_end(&mut contents)?;
    Ok(LockRead {
        contents,
        file: (meta.dev(), meta.ino()),
    })
}

/// Remove the lock that was read as `stale`, and never another: only
/// while it is still that file. Called with the reclaim held
/// ([`Reclaiming`]), so no other reclaim replaces it meanwhile.
fn remove_stale_lock(lock: &Path, stale: &LockRead) -> bool {
    read_lock(lock).is_ok_and(|now| now == *stale) && std::fs::remove_file(lock).is_ok()
}

/// The right to reclaim displays, held by one compositor at a time (A78).
/// Two compositors reclaiming the same stale display at once could each
/// remove the lock the other just made, and both start a server on it;
/// the second one's failure then removed the first one's lock and socket.
/// The right is an advisory lock on the sockets' directory, which every
/// user can open and which the kernel releases if its holder dies.
struct Reclaiming(Option<std::fs::File>);

impl Reclaiming {
    /// How long to wait for another compositor's reclaim (which takes
    /// microseconds) before the display is counted as taken.
    const WAIT: Duration = Duration::from_millis(200);

    /// Take the right under `root`; `None` if another holds it for longer
    /// than [`Self::WAIT`]. Without a sockets' directory there is nothing
    /// to serialise against (Smithay makes it when it opens a socket).
    fn take(root: &Path) -> Option<Self> {
        let Ok(dir) = std::fs::File::open(root.join(".X11-unix")) else {
            return Some(Reclaiming(None));
        };
        let deadline = Instant::now() + Self::WAIT;
        loop {
            match dir.try_lock() {
                Ok(()) => return Some(Reclaiming(Some(dir))),
                Err(std::fs::TryLockError::WouldBlock) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(1));
                }
                Err(std::fs::TryLockError::WouldBlock) => return None,
                // A file system without advisory locks: as before A78.
                Err(std::fs::TryLockError::Error(_)) => return Some(Reclaiming(None)),
            }
        }
    }
}

impl Drop for Reclaiming {
    fn drop(&mut self) {
        if let Some(dir) = &self.0 {
            let _ = dir.unlock();
        }
    }
}

/// Return the PID recorded for a private XWayland display, if it is a valid
/// positive process identifier. Smithay writes the compositor PID here; the
/// actual XWayland child is located from that owner below.
fn display_owner_pid(number: u32) -> Option<Pid> {
    let (lock, _) = display_paths_at(Path::new("/tmp"), number);
    let raw = std::fs::read_to_string(lock)
        .ok()?
        .trim()
        .parse::<i32>()
        .ok()?;
    Pid::from_raw(raw)
}

/// Whether a display lock's owner is this process.
fn owns_display(owner: Pid) -> bool {
    i32::try_from(std::process::id()).is_ok_and(|me| owner.as_raw_pid() == me)
}

/// Read a process's direct parent from procfs.
fn process_parent(pid: Pid) -> Option<Pid> {
    let status = std::fs::read_to_string(format!("/proc/{}/status", pid.as_raw_pid())).ok()?;
    let raw = status
        .lines()
        .find_map(|line| line.strip_prefix("PPid:"))?
        .trim()
        .parse::<i32>()
        .ok()?;
    Pid::from_raw(raw)
}

/// Whether `pid` is the exact XWayland process for `number`.
fn is_xwayland(pid: Pid, number: u32) -> bool {
    let cmdline = std::fs::read(format!("/proc/{}/cmdline", pid.as_raw_pid())).unwrap_or_default();
    let expected_display = format!(":{number}").into_bytes();
    cmdline
        .split(|byte| *byte == 0)
        .any(|arg| arg == b"Xwayland" || arg.ends_with(b"/Xwayland"))
        && cmdline
            .split(|byte| *byte == 0)
            .any(|arg| arg == expected_display.as_slice())
}

/// Locate the XWayland child Smithay started for `owner`.
fn private_xwayland_pid(owner: Pid, number: u32) -> Option<Pid> {
    if is_xwayland(owner, number) {
        return Some(owner);
    }
    let owner_number = owner.as_raw_pid();
    let entries = std::fs::read_dir("/proc").ok()?;
    entries.flatten().find_map(|entry| {
        let pid = Pid::from_raw(entry.file_name().to_str()?.parse::<i32>().ok()?)?;
        (process_parent(pid).is_some_and(|parent| parent.as_raw_pid() == owner_number)
            && is_xwayland(pid, number))
        .then_some(pid)
    })
}

/// The process of this process's own XWayland on display `number` (tests).
#[cfg(test)]
pub(super) fn xwayland_pid(number: u32) -> Option<Pid> {
    let owner = display_owner_pid(number).filter(|owner| owns_display(*owner))?;
    private_xwayland_pid(owner, number)
}

/// The XWayland process `owner` started for display `number`, and a
/// descriptor that names that process and no other.
fn private_xwayland_process(owner: Pid, number: u32) -> Option<(Pid, OwnedFd)> {
    let pid = private_xwayland_pid(owner, number)?;
    match pidfd_open(pid, PidfdFlags::empty()) {
        Ok(pidfd) => Some((pid, pidfd)),
        Err(e) => {
            tracing::debug!(
                x_display = number,
                "private XWayland pidfd unavailable: {e}"
            );
            None
        }
    }
}

/// This process's own XWayland on display `number`, as a descriptor.
pub(super) fn own_xwayland_process(number: u32) -> Option<OwnedFd> {
    let owner = Pid::from_raw(i32::try_from(std::process::id()).ok()?)?;
    private_xwayland_process(owner, number).map(|(_, pidfd)| pidfd)
}

/// Stop the XWayland process owned by a private display.
///
/// Smithay's X11 event source owns an extra connection reference, so closing
/// the compositor-side WM value is not by itself a sufficient process
/// lifetime boundary. The X11 lock identifies the candidate; a pidfd makes
/// the signal race-resistant; and `/proc/<pid>/cmdline` is checked before any
/// signal is sent so a stale or reused lock can never target an unrelated
/// process. This is intentionally best-effort: the server is already
/// shutting down, and an unavailable pidfd leaves the unknown process alone.
pub(super) fn stop_private_xwayland(number: u32) {
    let Some(owner) = display_owner_pid(number) else {
        return;
    };
    // Smithay writes this process's PID into the lock of every display it
    // starts. A lock that names another process is not ours to act on,
    // whatever its number: never signal another session's XWayland.
    if !owns_display(owner) {
        tracing::warn!(
            x_display = number,
            "X11 lock names another process; leaving it"
        );
        return;
    }
    let Some((pid, pidfd)) = private_xwayland_process(owner, number) else {
        return;
    };
    let pid_number = pid.as_raw_pid();
    if pidfd_send_signal(&pidfd, Signal::TERM).is_err() {
        return;
    }
    let deadline = Instant::now() + Duration::from_millis(250);
    while Instant::now() < deadline && Path::new("/proc").join(pid_number.to_string()).exists() {
        std::thread::sleep(Duration::from_millis(10));
    }
    if Path::new("/proc").join(pid_number.to_string()).exists() {
        let _ = pidfd_send_signal(&pidfd, Signal::KILL);
        tracing::warn!(
            x_display = number,
            pid = pid_number,
            "private XWayland required forced termination"
        );
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::net::UnixListener;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use rustix::process::Pid;

    use super::{
        Reclaiming, display_paths_at, display_taken_at, lock_owner_alive, owns_display, read_lock,
        remove_stale_lock, x11_socket_active,
    };

    #[test]
    fn lock_ownership_is_based_on_pid_liveness_not_process_name() {
        assert!(lock_owner_alive(std::process::id()));
        assert!(!lock_owner_alive(u32::MAX));
    }

    #[test]
    fn only_a_lock_naming_this_process_may_be_torn_down() {
        let me = Pid::from_raw(i32::try_from(std::process::id()).expect("pid")).expect("pid");
        assert!(owns_display(me));
        let init = Pid::from_raw(1).expect("pid 1");
        assert!(!owns_display(init));
    }

    #[test]
    fn socket_probe_only_calls_a_listener_active() {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "livspeil-x11-socket-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        assert!(!x11_socket_active(&path));
        let listener = UnixListener::bind(&path).expect("test socket");
        assert!(x11_socket_active(&path));
        drop(listener);
        assert!(!x11_socket_active(&path));
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn reclaiming_a_stale_lock_never_removes_one_made_after_it_was_read() {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let root = std::env::temp_dir().join(format!(
            "livspeil-x11-reclaim-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&root).expect("test directory");
        let (lock, _) = display_paths_at(&root, 6);

        // Read as stale; then another compositor reclaims the display and
        // makes its own lock before this one removes it.
        std::fs::write(&lock, u32::MAX.to_string()).expect("stale lock");
        let stale = read_lock(&lock).expect("read");
        std::fs::remove_file(&lock).expect("reclaimed by the other");
        std::fs::write(&lock, std::process::id().to_string()).expect("its lock");
        assert!(!remove_stale_lock(&lock, &stale));
        let theirs = std::fs::read_to_string(&lock).expect("still there");
        assert_eq!(theirs, std::process::id().to_string());

        // The stale lock itself is removed.
        std::fs::write(&lock, u32::MAX.to_string()).expect("stale lock");
        let stale = read_lock(&lock).expect("read");
        assert!(remove_stale_lock(&lock, &stale));
        assert!(!lock.exists());

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_display_another_compositor_is_reclaiming_is_taken() {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let root = std::env::temp_dir().join(format!(
            "livspeil-x11-reclaiming-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(root.join(".X11-unix")).expect("test directory");
        let (lock, _) = display_paths_at(&root, 6);
        std::fs::write(&lock, u32::MAX.to_string()).expect("stale lock");

        // Another holds the right: the stale display is neither touched
        // nor handed out.
        let other = Reclaiming::take(&root).expect("the right");
        assert!(display_taken_at(&root, 6));
        assert!(lock.exists());

        // Once it is free, the stale display is reclaimed.
        drop(other);
        assert!(!display_taken_at(&root, 6));
        assert!(!lock.exists());

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn display_recovery_preserves_active_state_and_reclaims_only_dead_artifacts() {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let root = std::env::temp_dir().join(format!(
            "livspeil-x11-display-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(root.join(".X11-unix")).expect("test X11 directory");

        // A lock owned by a live process remains occupied even without a
        // listener: the PID is authoritative while it exists.
        let (live_lock, live_socket) = display_paths_at(&root, 1);
        std::fs::write(&live_lock, std::process::id().to_string()).expect("live lock");
        assert!(display_taken_at(&root, 1));
        assert!(live_lock.exists());
        assert!(!live_socket.exists());

        // A live listener remains occupied even when its lock is missing.
        let (_, active_socket) = display_paths_at(&root, 2);
        let active_listener = UnixListener::bind(&active_socket).expect("active listener");
        assert!(display_taken_at(&root, 2));
        assert!(active_socket.exists());
        drop(active_listener);

        // A dead owner with an active listener is also preserved: the
        // socket is stronger evidence than a stale PID record.
        let (stale_lock, stale_socket) = display_paths_at(&root, 3);
        std::fs::write(&stale_lock, u32::MAX.to_string()).expect("stale lock");
        let stale_listener = UnixListener::bind(&stale_socket).expect("stale listener");
        assert!(display_taken_at(&root, 3));
        assert!(stale_lock.exists());
        assert!(stale_socket.exists());
        drop(stale_listener);

        // Once both the owner and listener are gone, both artifacts are
        // reclaimed and the display becomes available.
        assert!(!display_taken_at(&root, 3));
        assert!(!stale_lock.exists());
        assert!(!stale_socket.exists());

        // A lockless dead socket is stale and is removed, while malformed
        // lock contents remain occupied because their owner is unknown.
        let (_, dead_socket) = display_paths_at(&root, 4);
        std::fs::write(&dead_socket, []).expect("dead socket marker");
        assert!(!display_taken_at(&root, 4));
        assert!(!dead_socket.exists());

        let (bad_lock, _) = display_paths_at(&root, 5);
        std::fs::write(&bad_lock, b"not-a-pid").expect("malformed lock");
        assert!(display_taken_at(&root, 5));
        assert!(bad_lock.exists());

        let _ = std::fs::remove_dir_all(root);
    }
}

/// The keyboard focus: a Wayland surface, or an X11 window (which is
/// given the X11 input focus as well as its surface's keyboard).
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Focus {
    /// A Wayland client's surface.
    Surface(WlSurface),
    /// An X11 window.
    X11(X11Surface),
}

impl IsAlive for Focus {
    fn alive(&self) -> bool {
        match self {
            Focus::Surface(s) => s.alive(),
            Focus::X11(x) => IsAlive::alive(x),
        }
    }
}

impl WaylandFocus for Focus {
    fn wl_surface(&self) -> Option<std::borrow::Cow<'_, WlSurface>> {
        match self {
            Focus::Surface(s) => Some(std::borrow::Cow::Borrowed(s)),
            Focus::X11(x) => WaylandFocus::wl_surface(x),
        }
    }
}

impl From<Focus> for WlSurface {
    fn from(focus: Focus) -> Self {
        match focus {
            Focus::Surface(surface) => surface,
            Focus::X11(surface) => WaylandFocus::wl_surface(&surface)
                .expect("XWayland focus always has a Wayland surface")
                .into_owned(),
        }
    }
}

impl From<PopupKind> for Focus {
    fn from(popup: PopupKind) -> Self {
        Focus::Surface(popup.wl_surface().clone())
    }
}

impl KeyboardTarget<ServerState> for Focus {
    fn enter(
        &self,
        seat: &Seat<ServerState>,
        data: &mut ServerState,
        keys: Vec<KeysymHandle<'_>>,
        serial: Serial,
    ) {
        match self {
            Focus::Surface(s) => KeyboardTarget::enter(s, seat, data, keys, serial),
            Focus::X11(x) => KeyboardTarget::enter(x, seat, data, keys, serial),
        }
    }

    fn leave(&self, seat: &Seat<ServerState>, data: &mut ServerState, serial: Serial) {
        match self {
            Focus::Surface(s) => KeyboardTarget::leave(s, seat, data, serial),
            Focus::X11(x) => KeyboardTarget::leave(x, seat, data, serial),
        }
    }

    fn key(
        &self,
        seat: &Seat<ServerState>,
        data: &mut ServerState,
        key: KeysymHandle<'_>,
        state: KeyState,
        serial: Serial,
        time: u32,
    ) {
        match self {
            Focus::Surface(s) => KeyboardTarget::key(s, seat, data, key, state, serial, time),
            Focus::X11(x) => KeyboardTarget::key(x, seat, data, key, state, serial, time),
        }
    }

    fn modifiers(
        &self,
        seat: &Seat<ServerState>,
        data: &mut ServerState,
        modifiers: ModifiersState,
        serial: Serial,
    ) {
        match self {
            Focus::Surface(s) => KeyboardTarget::modifiers(s, seat, data, modifiers, serial),
            Focus::X11(x) => KeyboardTarget::modifiers(x, seat, data, modifiers, serial),
        }
    }
}

/// A buffer an XWayland surface committed before it was associated with
/// its X11 window, kept (the newest only) until it is.
#[derive(Debug)]
pub(super) struct Unpaired {
    buffer: smithay::reexports::wayland_server::protocol::wl_buffer::WlBuffer,
    release: Option<DrmSyncPoint>,
}

impl Unpaired {
    /// Give the buffer back and signal its release point.
    pub(super) fn drop_now(self) {
        if self.buffer.is_alive() {
            self.buffer.release();
        }
        signal(self.release);
    }
}

/// Start `Xwayland` on the first free display of [`DISPLAYS`] (one with
/// neither a lock file nor a socket), as a client of `dh` known as
/// `key`. Its environment is only `PATH` and `XDG_RUNTIME_DIR` (Smithay
/// clears the rest, so it never sees the desktop's `DISPLAY` or
/// `WAYLAND_DISPLAY`).
fn spawn(
    dh: &smithay::reexports::wayland_server::DisplayHandle,
    key: ClientKey,
) -> std::io::Result<(XWayland, Client)> {
    let mut last = std::io::Error::new(std::io::ErrorKind::AddrInUse, "no free X11 display");
    for display in DISPLAYS {
        if display_taken(display) {
            continue;
        }
        match XWayland::spawn(
            dh,
            display,
            std::iter::empty::<(String, String)>(),
            true,
            Stdio::null(),
            Stdio::null(),
            |data| {
                data.insert_if_missing_threadsafe(|| key);
            },
        ) {
            Ok(started) => return Ok(started),
            // Taken meanwhile (another server got its lock first).
            Err(e) if e.kind() == std::io::ErrorKind::AddrInUse => last = e,
            Err(e) => return Err(e),
        }
    }
    Err(last)
}

/// The client key of `client` if it is XWayland.
pub(super) fn xwayland_key(client: &Client) -> Option<ClientKey> {
    client
        .get_data::<XWaylandClientData>()
        .and_then(|d| d.user_data().get::<ClientKey>().copied())
}

/// What tells Live an X11 window is open.
pub(super) fn opened_x11(
    window: WindowId,
    client: ClientKey,
    x: &X11Surface,
    size: (u32, u32),
    new_app: bool,
) -> FromFloor {
    let side = |s: Option<smithay::utils::Size<i32, Logical>>| {
        s.map_or((0, 0), |s| {
            (s.w.max(0).unsigned_abs(), s.h.max(0).unsigned_abs())
        })
    };
    FromFloor::Opened {
        window,
        client,
        title: x.title(),
        app_id: x.class(),
        size,
        min: side(x.min_size()),
        max: side(x.max_size()),
        new_app,
    }
}

impl ServerState {
    /// What a mapping X11 window asked for before (EWMH's initial
    /// `_NET_WM_STATE`): a fullscreen wish is Live's once the window is
    /// open, as an xdg window's from before its first commit is.
    pub(super) fn read_initial_state(&mut self, window: &X11Surface) {
        let Some(reader) = self.xwayland.reader() else {
            return;
        };
        match reader.initial(window.window_id()) {
            Ok(initial) if initial.fullscreen => {}
            Ok(_) => return,
            Err(reader::Unresponsive) => return self.xwayland.cut_off(),
        }
        // Smithay's copy of the state follows the client's property, so
        // Live's answer (fullscreen or refused) rewrites it.
        if let Err(e) = window.set_fullscreen(true) {
            tracing::debug!("floor server: cannot note an X11 window's state: {e}");
        }
        if let Some(index) = self.x11_index(window) {
            self.windows[index].wants_fullscreen = Some(true);
        }
    }

    /// Whether X11 window `index` is the only shown window of its app: the
    /// app's first, as a Wayland client's first window is. False without
    /// the Floor's connection (every X11 window is XWayland's then).
    pub(super) fn x11_new_app(&self, index: usize) -> bool {
        let Some(reader) = self.xwayland.reader() else {
            return false;
        };
        let app = |w: &Window| w.x11().map(|x| reader.app(x.window_id()));
        let Some(this) = self.windows.get(index).and_then(app) else {
            return false;
        };
        !self
            .windows
            .iter()
            .enumerate()
            .any(|(i, w)| i != index && w.mapped && !w.overlay && app(w) == Some(this))
    }

    /// The window that is X11 window `x`, by its X11 id: one window's at a
    /// time, as an id is free again only once its window is destroyed, and
    /// a session has one XWayland. Smithay calls no two surfaces equal once
    /// the window is destroyed, so by its equality a destroyed window was
    /// never found and stayed for good (A46).
    fn x11_index(&self, x: &X11Surface) -> Option<usize> {
        let id = x.window_id();
        self.windows
            .iter()
            .position(|w| w.x11().is_some_and(|mine| mine.window_id() == id))
    }

    fn xwayland_key(&self) -> Option<ClientKey> {
        self.xwayland.key()
    }

    /// Note where Live shows window `id`'s content; an X11 window is
    /// moved there with its next configure.
    pub(super) fn position(&mut self, id: WindowId, x: i32, y: i32) {
        if let Some(w) = self.windows.iter_mut().find(|w| w.id == id) {
            w.position = (x.clamp(-32_768, 32_767), y.clamp(-32_768, 32_767));
        }
        if let Some(index) = self.windows.iter().position(|w| w.id == id) {
            self.reconstrain_popups(index);
        }
        self.reposition_input_method_popups();
    }

    /// Configure X11 window `id`: its place ([`ToFloor::Position`]) and
    /// `size`, and its states.
    pub(super) fn configure_x11(
        &mut self,
        id: WindowId,
        size: (u32, u32),
        (activated, maximized, fullscreen): (bool, bool, bool),
    ) {
        let Some(w) = self.window(id).filter(|w| !w.overlay) else {
            return;
        };
        let Some(x) = w.x11().cloned() else {
            return;
        };
        let rect = Rectangle::new(
            w.position.into(),
            (clamp_size(size.0), clamp_size(size.1)).into(),
        );
        let done = x
            .configure(rect)
            .map_err(|e| e.to_string())
            .and_then(|()| x.set_activated(activated).map_err(|e| e.to_string()))
            .and_then(|()| x.set_maximized(maximized).map_err(|e| e.to_string()))
            .and_then(|()| x.set_fullscreen(fullscreen).map_err(|e| e.to_string()));
        if let Err(e) = done {
            tracing::debug!("floor server: cannot configure an X11 window: {e}");
        }
        // The focused window is on top of X11's stack too, so its menus
        // and the windows it opens come above the others.
        if activated
            && let Some(wm) = self.xwayland.wm_mut()
            && let Err(e) = wm.raise_window(&x)
        {
            tracing::debug!("floor server: cannot raise an X11 window: {e}");
        }
    }

    /// Tell Live where overlay `index` is, at `size` if X11 has none.
    pub(super) fn tell_overlay(&mut self, index: usize, size: (u32, u32)) {
        let w = &self.windows[index];
        let Some(x) = w.x11() else {
            return;
        };
        let g = x.geometry();
        let size = if g.size.w > 0 && g.size.h > 0 {
            (g.size.w.unsigned_abs(), g.size.h.unsigned_abs())
        } else {
            size
        };
        self.out.send(FromFloor::Overlay {
            window: w.id,
            client: w.client,
            x: g.loc.x,
            y: g.loc.y,
            size,
        });
    }

    /// A commit of XWayland surface `root` before its X11 window is
    /// known: its buffer is kept (the newest only) until it is. Returns
    /// false for any other surface.
    pub(super) fn keep_unpaired(&mut self, root: &WlSurface) -> bool {
        let ours = root
            .client()
            .is_some_and(|c| c.get_data::<XWaylandClientData>().is_some());
        if !ours || get_role(root) != Some(XWAYLAND_SHELL_ROLE) {
            return false;
        }
        let release = smithay::wayland::compositor::with_states(root, super::release_of);
        match take_commit(root).0 {
            Some(BufferAssignment::NewBuffer(buffer)) => {
                let older = self
                    .unpaired
                    .insert(root.id(), Unpaired { buffer, release });
                if let Some(older) = older {
                    older.drop_now();
                }
            }
            Some(BufferAssignment::Removed) => {
                signal(release);
                if let Some(older) = self.unpaired.remove(&root.id()) {
                    older.drop_now();
                }
            }
            None => signal(release),
        }
        true
    }

    /// Make window `index` the X11 window `x`'s, as XWayland associated
    /// `surface` with it: what the surface committed before is shown.
    fn associate(&mut self, index: usize, surface: WlSurface) {
        let window = &mut self.windows[index];
        let replaced = window.surface.replace(surface.clone());
        if let Some(replaced) = replaced.filter(|replaced| replaced != &surface) {
            self.output.leave(&replaced);
        }
        if window.mapped {
            // Open already: this surface is the window's content from now.
            self.output.enter(&surface);
        }
        if let Some(kept) = self.unpaired.remove(&surface.id()) {
            let whole = Area::whole(u32::MAX, u32::MAX);
            self.apply(
                index,
                &surface,
                Some(BufferAssignment::NewBuffer(kept.buffer)),
                whole,
                kept.release,
            );
        }
    }

    fn new_x11(&mut self, x: X11Surface, overlay: bool) {
        let Some(client) = self.xwayland_key() else {
            return;
        };
        if self.x11_index(&x).is_some() {
            return;
        }
        let id = WindowId(self.next_window);
        self.next_window += 1;
        let loc = x.geometry().loc;
        let mut w = Window::new(id, client, Shell::X11(x));
        w.overlay = overlay;
        w.position = (loc.x, loc.y);
        self.windows.push(w);
    }

    /// X11 window `x` is unmapped (or gone, with `destroyed`): Live is
    /// told it closed, once, whichever comes first.
    fn unmapped_x11(&mut self, x: &X11Surface, destroyed: bool) {
        let Some(index) = self.x11_index(x) else {
            return;
        };
        self.close_window(index);
        let surface = self.windows[index].surface.take();
        if let Some(kept) = surface.and_then(|surface| self.unpaired.remove(&surface.id())) {
            kept.drop_now();
        }
        if destroyed {
            self.remove_window(index);
            self.update_keyboard_focus();
        }
        self.update_constraint();
    }
}

impl XWaylandShellHandler for ServerState {
    fn xwayland_shell_state(&mut self) -> &mut XWaylandShellState {
        &mut self.xwayland_shell
    }

    fn surface_associated(&mut self, _xwm: XwmId, surface: WlSurface, window: X11Surface) {
        if let Some(index) = self.x11_index(&window) {
            self.associate(index, surface);
        }
    }
}

impl XwmHandler for ServerState {
    #[allow(clippy::expect_used)]
    fn xwm_state(&mut self, xwm: XwmId) -> &mut X11Wm {
        // Smithay asks from a window manager's own events: the manager
        // exists from before its first event and is kept until its last
        // (see `Keeper::retire`).
        self.xwayland
            .wm_for(xwm)
            .expect("an X11 window manager lives until its last event")
    }

    fn new_window(&mut self, _xwm: XwmId, window: X11Surface) {
        self.new_x11(window, false);
    }

    fn new_override_redirect_window(&mut self, _xwm: XwmId, window: X11Surface) {
        self.new_x11(window, true);
    }

    fn map_window_request(&mut self, _xwm: XwmId, window: X11Surface) {
        // A map request is never an override-redirect window's.
        match self.x11_index(&window) {
            Some(index) => self.windows[index].overlay = false,
            None => self.new_x11(window.clone(), false),
        }
        self.read_initial_state(&window);
        let geometry = window.geometry();
        let done = window
            .set_mapped(true)
            .map_err(|e| e.to_string())
            .and_then(|()| window.configure(geometry).map_err(|e| e.to_string()));
        if let Err(e) = done {
            tracing::debug!("floor server: cannot map an X11 window: {e}");
        }
    }

    fn mapped_override_redirect_window(&mut self, _xwm: XwmId, window: X11Surface) {
        match self.x11_index(&window) {
            Some(index) => self.windows[index].overlay = true,
            None => self.new_x11(window, true),
        }
    }

    fn unmapped_window(&mut self, _xwm: XwmId, window: X11Surface) {
        self.unmapped_x11(&window, false);
    }

    fn destroyed_window(&mut self, _xwm: XwmId, window: X11Surface) {
        self.unmapped_x11(&window, true);
    }

    fn configure_request(
        &mut self,
        _xwm: XwmId,
        window: X11Surface,
        x: Option<i32>,
        y: Option<i32>,
        w: Option<u32>,
        h: Option<u32>,
        _reorder: Option<Reorder>,
    ) {
        let Some(index) = self.x11_index(&window) else {
            return;
        };
        let win = &self.windows[index];
        if win.overlay {
            return;
        }
        let g = window.geometry();
        let size = (
            w.map_or(g.size.w, clamp_size),
            h.map_or(g.size.h, clamp_size),
        );
        if !win.mapped {
            // Before it opens it chooses its place and size; Live places
            // it once it is open.
            let loc = (x.unwrap_or(g.loc.x), y.unwrap_or(g.loc.y));
            let rect = Rectangle::new(loc.into(), size.into());
            if let Err(e) = window.configure(rect) {
                tracing::debug!("floor server: cannot configure an X11 window: {e}");
            }
            self.windows[index].position = loc;
            return;
        }
        // Open: Live decides. It keeps what it has (Smithay tells it so
        // after this), and Live hears what it would like.
        if size != (g.size.w, g.size.h) {
            self.out.send(FromFloor::AskSize {
                window: win.id,
                size: (size.0.unsigned_abs(), size.1.unsigned_abs()),
            });
        }
    }

    fn configure_notify(
        &mut self,
        _xwm: XwmId,
        window: X11Surface,
        _geometry: Rectangle<i32, Logical>,
        _above: Option<X11Window>,
    ) {
        // An overlay moves or changes size by itself.
        if let Some(index) = self.x11_index(&window)
            && self.windows[index].overlay
            && self.windows[index].mapped
        {
            self.tell_overlay(index, (1, 1));
        }
    }

    fn property_notify(&mut self, _xwm: XwmId, window: X11Surface, property: WmWindowProperty) {
        let Some(w) = self
            .x11_index(&window)
            .map(|i| &self.windows[i])
            .filter(|w| w.mapped && !w.overlay)
        else {
            return;
        };
        let id = w.id;
        match property {
            WmWindowProperty::Title => self.out.send(FromFloor::Retitled {
                window: id,
                title: window.title(),
            }),
            WmWindowProperty::Class => self.out.send(FromFloor::AppId {
                window: id,
                app_id: window.class(),
            }),
            WmWindowProperty::Hints if window.hints().is_some_and(|h| h.urgent) => {
                self.out.send(FromFloor::Attention(id));
            }
            _ => {}
        }
    }

    fn fullscreen_request(&mut self, _xwm: XwmId, window: X11Surface) {
        self.ask_fullscreen(&Shell::X11(window), true);
    }

    fn unfullscreen_request(&mut self, _xwm: XwmId, window: X11Surface) {
        self.ask_fullscreen(&Shell::X11(window), false);
    }

    fn resize_request(
        &mut self,
        _xwm: XwmId,
        _window: X11Surface,
        _button: u32,
        _resize_edge: ResizeEdge,
    ) {
        // Interactive moves and resizes asked by a client are not taken
        // (as for Wayland windows): Live's frame does them.
    }

    fn move_request(&mut self, _xwm: XwmId, _window: X11Surface, _button: u32) {}

    fn disconnected(&mut self, xwm: XwmId) {
        // XWayland is gone: it is buried at the end of the turn, its
        // windows close as any gone client's do, and Live hears whether a
        // new one comes. An ended server's manager just goes.
        if self.xwayland.source_closed(xwm) {
            self.xwayland_died(XwaylandExit::Exited);
        }
    }
}

// The loop's data runs the X11 window manager's events (Smithay's
// `X11Wm` takes the loop's data type): every call goes to the state, if it
// comes from the running server's manager and not from one that ended.
impl XWaylandShellHandler for Data {
    fn xwayland_shell_state(&mut self) -> &mut XWaylandShellState {
        self.state.xwayland_shell_state()
    }

    fn surface_associated(&mut self, xwm: XwmId, surface: WlSurface, window: X11Surface) {
        if self.state.xwayland.serves(xwm) {
            self.state.surface_associated(xwm, surface, window);
        }
    }
}

impl XwmHandler for Data {
    fn xwm_state(&mut self, xwm: XwmId) -> &mut X11Wm {
        self.state.xwm_state(xwm)
    }
    fn new_window(&mut self, xwm: XwmId, window: X11Surface) {
        if self.state.xwayland.serves(xwm) {
            self.state.new_window(xwm, window);
        }
    }
    fn new_override_redirect_window(&mut self, xwm: XwmId, window: X11Surface) {
        if self.state.xwayland.serves(xwm) {
            self.state.new_override_redirect_window(xwm, window);
        }
    }
    fn map_window_request(&mut self, xwm: XwmId, window: X11Surface) {
        if self.state.xwayland.serves(xwm) {
            self.state.map_window_request(xwm, window);
        }
    }
    fn map_window_notify(&mut self, xwm: XwmId, window: X11Surface) {
        if self.state.xwayland.serves(xwm) {
            self.state.map_window_notify(xwm, window);
        }
    }
    fn mapped_override_redirect_window(&mut self, xwm: XwmId, window: X11Surface) {
        if self.state.xwayland.serves(xwm) {
            self.state.mapped_override_redirect_window(xwm, window);
        }
    }
    fn unmapped_window(&mut self, xwm: XwmId, window: X11Surface) {
        if self.state.xwayland.serves(xwm) {
            self.state.unmapped_window(xwm, window);
        }
    }
    fn destroyed_window(&mut self, xwm: XwmId, window: X11Surface) {
        if self.state.xwayland.serves(xwm) {
            self.state.destroyed_window(xwm, window);
        }
    }
    fn configure_request(
        &mut self,
        xwm: XwmId,
        window: X11Surface,
        x: Option<i32>,
        y: Option<i32>,
        w: Option<u32>,
        h: Option<u32>,
        reorder: Option<Reorder>,
    ) {
        if self.state.xwayland.serves(xwm) {
            self.state
                .configure_request(xwm, window, x, y, w, h, reorder);
        }
    }
    fn configure_notify(
        &mut self,
        xwm: XwmId,
        window: X11Surface,
        geometry: Rectangle<i32, Logical>,
        above: Option<X11Window>,
    ) {
        if self.state.xwayland.serves(xwm) {
            self.state.configure_notify(xwm, window, geometry, above);
        }
    }
    fn property_notify(&mut self, xwm: XwmId, window: X11Surface, property: WmWindowProperty) {
        if self.state.xwayland.serves(xwm) {
            self.state.property_notify(xwm, window, property);
        }
    }
    fn maximize_request(&mut self, xwm: XwmId, window: X11Surface) {
        if self.state.xwayland.serves(xwm) {
            self.state.maximize_request(xwm, window);
        }
    }
    fn unmaximize_request(&mut self, xwm: XwmId, window: X11Surface) {
        if self.state.xwayland.serves(xwm) {
            self.state.unmaximize_request(xwm, window);
        }
    }
    fn fullscreen_request(&mut self, xwm: XwmId, window: X11Surface) {
        if self.state.xwayland.serves(xwm) {
            self.state.fullscreen_request(xwm, window);
        }
    }
    fn unfullscreen_request(&mut self, xwm: XwmId, window: X11Surface) {
        if self.state.xwayland.serves(xwm) {
            self.state.unfullscreen_request(xwm, window);
        }
    }
    fn minimize_request(&mut self, xwm: XwmId, window: X11Surface) {
        if self.state.xwayland.serves(xwm) {
            self.state.minimize_request(xwm, window);
        }
    }
    fn unminimize_request(&mut self, xwm: XwmId, window: X11Surface) {
        if self.state.xwayland.serves(xwm) {
            self.state.unminimize_request(xwm, window);
        }
    }
    fn resize_request(
        &mut self,
        xwm: XwmId,
        window: X11Surface,
        button: u32,
        resize_edge: ResizeEdge,
    ) {
        if self.state.xwayland.serves(xwm) {
            self.state.resize_request(xwm, window, button, resize_edge);
        }
    }
    fn move_request(&mut self, xwm: XwmId, window: X11Surface, button: u32) {
        if self.state.xwayland.serves(xwm) {
            self.state.move_request(xwm, window, button);
        }
    }
    fn allow_selection_access(&mut self, xwm: XwmId, selection: SelectionTarget) -> bool {
        self.state.xwayland.serves(xwm) && self.state.allow_selection_access(xwm, selection)
    }
    fn send_selection(
        &mut self,
        xwm: XwmId,
        selection: SelectionTarget,
        mime_type: String,
        fd: std::os::fd::OwnedFd,
    ) {
        // Never asked: selection access is refused (no clipboard between
        // X11 and Wayland apps yet); the fd closes.
        let _ = (xwm, selection, mime_type, fd);
    }
    fn new_selection(&mut self, xwm: XwmId, selection: SelectionTarget, mime_types: Vec<String>) {
        if self.state.xwayland.serves(xwm) {
            self.state.new_selection(xwm, selection, mime_types);
        }
    }
    fn cleared_selection(&mut self, xwm: XwmId, selection: SelectionTarget) {
        if self.state.xwayland.serves(xwm) {
            self.state.cleared_selection(xwm, selection);
        }
    }
    fn randr_primary_output_change(&mut self, xwm: XwmId, output_name: Option<String>) {
        if self.state.xwayland.serves(xwm) {
            self.state.randr_primary_output_change(xwm, output_name);
        }
    }
    fn disconnected(&mut self, xwm: XwmId) {
        self.state.disconnected(xwm);
    }
}
