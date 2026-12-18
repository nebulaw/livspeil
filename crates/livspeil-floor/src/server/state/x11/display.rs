// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! X11 displays for the Floor's XWayland: which number is free, the
//! reclaim of displays left by servers that are gone, and the start of a
//! server on a free one.

use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

use rustix::process::Pid;
use smithay::reexports::wayland_server::Client;
use smithay::xwayland::XWayland;

use super::super::ClientKey;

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
    let (lock, socket) = display_paths_at(root, number);
    let stale = match look_at(&lock, &socket) {
        Look::Free => return false,
        Look::Taken => return true,
        Look::Stale(stale) => stale,
    };
    // Reclaim under the right, and only what was looked at: a lock or
    // socket made meanwhile is another server's. Nothing that may block
    // (a connect) runs while the right is held.
    let Some(_reclaiming) = Reclaiming::take(root) else {
        return true;
    };
    if let Some(read) = &stale.lock
        && !remove_stale_lock(&lock, read)
    {
        return true;
    }
    if let Some(file) = stale.socket
        && !remove_if_same(&socket, file)
    {
        return true;
    }
    tracing::info!(x_display = number, "reclaimed stale X11 display");
    false
}

/// What a display's files say, read without the reclaim right.
enum Look {
    Free,
    Taken,
    /// Left by a server that is gone: the lock and socket as they were.
    Stale(Stale),
}

struct Stale {
    lock: Option<LockRead>,
    socket: Option<FileId>,
}

/// A file's device and inode.
type FileId = (u64, u64);

fn file_id(path: &Path) -> Option<FileId> {
    use std::os::unix::fs::MetadataExt as _;
    std::fs::symlink_metadata(path)
        .ok()
        .map(|meta| (meta.dev(), meta.ino()))
}

fn look_at(lock: &Path, socket: &Path) -> Look {
    let read = match read_lock(lock) {
        Ok(read) => read,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            if x11_socket_active(socket) {
                return Look::Taken;
            }
            return match file_id(socket) {
                Some(file) => Look::Stale(Stale {
                    lock: None,
                    socket: Some(file),
                }),
                None => Look::Free,
            };
        }
        Err(_) => return Look::Taken,
    };
    let Some(pid) = std::str::from_utf8(&read.contents)
        .ok()
        .and_then(|contents| contents.trim().parse::<u32>().ok())
    else {
        return Look::Taken;
    };
    // Only after proving both the lock owner and listener are gone. If the
    // PID was reused by an unrelated process, or an active server has a
    // stale lock, the display remains occupied and untouched.
    if lock_owner_alive(pid) || x11_socket_active(socket) {
        return Look::Taken;
    }
    Look::Stale(Stale {
        lock: Some(read),
        socket: file_id(socket),
    })
}

/// Remove `path` only while it is still the file `file`.
fn remove_if_same(path: &Path, file: FileId) -> bool {
    file_id(path) == Some(file) && std::fs::remove_file(path).is_ok()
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
/// while it is still that file, with the same contents. Called with the
/// reclaim right held ([`Reclaiming`]), so no other reclaim replaces it
/// meanwhile.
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
pub(super) fn display_owner_pid(number: u32) -> Option<Pid> {
    let (lock, _) = display_paths_at(Path::new("/tmp"), number);
    let raw = std::fs::read_to_string(lock)
        .ok()?
        .trim()
        .parse::<i32>()
        .ok()?;
    Pid::from_raw(raw)
}

/// Whether a display lock's owner is this process.
pub(super) fn owns_display(owner: Pid) -> bool {
    i32::try_from(std::process::id()).is_ok_and(|me| owner.as_raw_pid() == me)
}

/// Start `Xwayland` on the first free display of [`DISPLAYS`] (one with
/// neither a lock file nor a socket), as a client of `dh` known as
/// `key`. Its environment is only `PATH` and `XDG_RUNTIME_DIR` (Smithay
/// clears the rest, so it never sees the desktop's `DISPLAY` or
/// `WAYLAND_DISPLAY`).
pub(super) fn spawn(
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

    /// Wait until a dropped listener's socket refuses. A child forked by
    /// another test (an XWayland start) holds a copy of every descriptor
    /// until it executes, the listener's too: the socket goes quiet once
    /// that copy is closed.
    fn until_quiet(path: &std::path::Path) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while x11_socket_active(path) {
            assert!(
                std::time::Instant::now() < deadline,
                "a dropped listener still answers"
            );
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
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
        until_quiet(&path);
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
        // nor handed out, and the right is not waited for where there is
        // nothing to reclaim.
        let other = Reclaiming::take(&root).expect("the right");
        assert!(display_taken_at(&root, 6));
        assert!(lock.exists());
        let started = std::time::Instant::now();
        assert!(!display_taken_at(&root, 7), "a free display");
        let (live, _) = display_paths_at(&root, 8);
        std::fs::write(&live, std::process::id().to_string()).expect("live lock");
        assert!(display_taken_at(&root, 8), "a live display");
        assert!(
            started.elapsed() < Reclaiming::WAIT / 2,
            "the right was waited for"
        );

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
        until_quiet(&stale_socket);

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
