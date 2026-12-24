// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! How many files each client makes the Floor hold (A75, A94).
//!
//! A client hands files over with `wl_shm` pools, the planes of DMA-BUFs and
//! the timelines of explicit sync, and the Floor keeps each open for as long
//! as something needs it, one descriptor each, so without a bound one client
//! could take every descriptor of the session. A [`HeldFile`] is the only
//! way to hold one of a client's places and dropping it the only way to
//! give it back, so whoever keeps a file (or may be the last to) owns a
//! place with it and nobody counts. Kept apart from the byte
//! [`super::budget`]: this counts descriptors, not memory.

use std::{
    collections::HashMap,
    sync::{Arc, Weak},
};

use smithay::reexports::wayland_server::backend::ClientId;

/// Files one client may hold. Toolkits that draw on the CPU keep one pool
/// for all their buffers (SCTK, Qt) or one per buffer (GTK 4, Firefox and
/// Chromium without GPU), about three per window and its menus and cursor;
/// on the GPU a window has up to four buffers of one or two planes, and a
/// timeline. A client with 50 windows holds some 400. Five times that is left
/// for spikes.
const PER_CLIENT: usize = 2048;

/// Files Xwayland may hold: every X11 app's, as one client, and without
/// glamor (no GPU) a pool for each of their pixmaps.
const PER_XWAYLAND: usize = 8192;

/// No client may hold more than this share of the process's descriptors,
/// so the session and the other clients keep the rest whatever the limit.
const LIMIT_SHARE: u64 = 4;

/// Say once per process that the open-files limit cuts the caps: the hard
/// limit was too low to raise the soft one far enough.
fn warn_low_limit(limit: Option<u64>, share: usize) {
    static SAID: std::sync::Once = std::sync::Once::new();
    SAID.call_once(|| {
        tracing::error!(
            limit,
            per_client = PER_CLIENT.min(share),
            xwayland = share,
            "open files: the limit is low; each client may hold only per_client files, \
             and all X11 apps together only xwayland (past it every X11 app closes at once); \
             raise the hard limit (LimitNOFILE)"
        );
    });
}

/// The files of every client.
#[derive(Debug)]
pub(super) struct ClientFiles {
    per_client: usize,
    per_xwayland: usize,
    /// Only clients that held a file; one strong count per file held.
    by_client: HashMap<ClientId, Weak<Holder>>,
}

#[derive(Debug)]
struct Holder;

/// One of a client's places, given back when dropped.
#[derive(Debug)]
pub(crate) struct HeldFile {
    _held: Arc<Holder>,
}

/// The client holds as many files as it may.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct FilesFull {
    pub(crate) cap: usize,
}

impl std::fmt::Display for FilesFull {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "too many files: a client may have {} held", self.cap)
    }
}

impl ClientFiles {
    /// Caps for a process that may have `limit` descriptors open (`None`:
    /// no limit).
    pub(super) fn new(limit: Option<u64>) -> Self {
        let share = limit.map_or(usize::MAX, |limit| {
            usize::try_from(limit / LIMIT_SHARE).unwrap_or(usize::MAX)
        });
        if share < PER_XWAYLAND {
            warn_low_limit(limit, share);
        }
        Self {
            per_client: PER_CLIENT.min(share),
            per_xwayland: PER_XWAYLAND.min(share),
            by_client: HashMap::new(),
        }
    }

    /// One more file for `client` (Xwayland when `xwayland`), unless
    /// it holds its cap.
    pub(super) fn take(&mut self, client: ClientId, xwayland: bool) -> Result<HeldFile, FilesFull> {
        let cap = if xwayland {
            self.per_xwayland
        } else {
            self.per_client
        };
        if let Some(holder) = self.by_client.get(&client).and_then(Weak::upgrade) {
            if Arc::strong_count(&holder) > cap {
                return Err(FilesFull { cap });
            }
            return Ok(HeldFile { _held: holder });
        }
        if cap == 0 {
            return Err(FilesFull { cap });
        }
        // A client that holds none is forgotten when another one comes.
        self.by_client.retain(|_, held| held.strong_count() > 0);
        let holder = Arc::new(Holder);
        self.by_client.insert(client, Arc::downgrade(&holder));
        Ok(HeldFile { _held: holder })
    }

    /// The files `client` holds.
    #[cfg(test)]
    fn held(&self, client: &ClientId) -> usize {
        self.by_client.get(client).map_or(0, Weak::strong_count)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use smithay::reexports::wayland_server::{Display, backend::ClientData};
    use std::os::unix::net::UnixStream;

    struct Data;
    impl ClientData for Data {}

    /// Two clients of a display that is never served, and what keeps them.
    fn two_clients() -> (ClientId, ClientId, (Display<()>, Vec<UnixStream>)) {
        let display = Display::<()>::new().expect("display");
        let mut handle = display.handle();
        let mut ends = Vec::new();
        let mut id = || {
            let (a, b) = UnixStream::pair().expect("pair");
            ends.push(b);
            handle
                .insert_client(a, Arc::new(Data))
                .expect("client")
                .id()
        };
        let (a, b) = (id(), id());
        (a, b, (display, ends))
    }

    #[test]
    fn a_client_holds_its_cap_and_no_more_and_others_are_not_touched() {
        let (a, b, _ends) = two_clients();
        let mut files = ClientFiles::new(Some(32));
        let held: Vec<HeldFile> = (0..8)
            .map(|_| files.take(a.clone(), false).expect("under the cap"))
            .collect();
        assert_eq!(
            files.take(a.clone(), false).err(),
            Some(FilesFull { cap: 8 })
        );
        assert!(files.take(b.clone(), false).is_ok());
        drop(held);
        assert_eq!(files.held(&a), 0);
        assert!(files.take(a, false).is_ok());
    }

    #[test]
    fn caps_follow_the_limit_and_xwayland_gets_more() {
        let unlimited = ClientFiles::new(None);
        assert_eq!((unlimited.per_client, unlimited.per_xwayland), (2048, 8192));
        let raised = ClientFiles::new(Some(524_288));
        assert_eq!((raised.per_client, raised.per_xwayland), (2048, 8192));
        let usual = ClientFiles::new(Some(1024));
        assert_eq!((usual.per_client, usual.per_xwayland), (256, 256));
        let mut none = ClientFiles::new(Some(3));
        let (a, _, _ends) = two_clients();
        assert_eq!(none.take(a, true).err(), Some(FilesFull { cap: 0 }));
    }

    #[test]
    fn clients_that_hold_nothing_are_forgotten() {
        let (a, b, _ends) = two_clients();
        let mut files = ClientFiles::new(None);
        drop(files.take(a, false));
        let _kept = files.take(b, false);
        assert_eq!(files.by_client.len(), 1);
    }
}
