// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! How many `wl_shm` pool files each client makes the Floor hold (A75).
//!
//! A pool keeps its client's file open for as long as the pool or one of
//! its buffers lives, one descriptor each, so without a bound one client
//! could take every descriptor of the session. A [`PoolFile`] is the only
//! way to hold one of a client's places and dropping it the only way to
//! give it back, so the count is exact whatever becomes of the pool, its
//! buffers or its client. Kept apart from the byte [`super::budget`]:
//! this counts descriptors, not memory.

use std::{
    collections::HashMap,
    sync::{Arc, Weak},
};

use smithay::reexports::wayland_server::backend::ClientId;

/// Pool files one client may hold. Toolkits keep one pool for all their
/// buffers (SCTK, Qt) or one per buffer (GTK 4, Firefox and Chromium
/// without GPU), about three per window and its menus and cursor; a client
/// with 50 windows holds some 200. Five times that is left for spikes.
const PER_CLIENT: usize = 1024;

/// Pool files Xwayland may hold. Without glamor (no GPU) it makes a pool
/// for each pixmap of every X11 app, all as one client.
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
            "open files: the limit is low; each client may hold only per_client shm pools, \
             and all X11 apps together only xwayland (past it every X11 app closes at once); \
             raise the hard limit (LimitNOFILE)"
        );
    });
}

/// The pool files of every client.
#[derive(Debug)]
pub(super) struct PoolFiles {
    per_client: usize,
    per_xwayland: usize,
    /// Only clients that held a file; one strong count per file held.
    by_client: HashMap<ClientId, Weak<Holder>>,
}

#[derive(Debug)]
struct Holder;

/// One pool file of a client, given back when dropped.
#[derive(Debug)]
pub(crate) struct PoolFile {
    _held: Arc<Holder>,
}

/// The client holds as many pool files as it may.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PoolsFull {
    pub(crate) cap: usize,
}

impl PoolFiles {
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

    /// One more pool file for `client` (Xwayland when `xwayland`), unless
    /// it holds its cap.
    pub(super) fn take(&mut self, client: ClientId, xwayland: bool) -> Result<PoolFile, PoolsFull> {
        let cap = if xwayland {
            self.per_xwayland
        } else {
            self.per_client
        };
        if let Some(holder) = self.by_client.get(&client).and_then(Weak::upgrade) {
            if Arc::strong_count(&holder) > cap {
                return Err(PoolsFull { cap });
            }
            return Ok(PoolFile { _held: holder });
        }
        if cap == 0 {
            return Err(PoolsFull { cap });
        }
        // A client that holds none is forgotten when another one comes.
        self.by_client.retain(|_, held| held.strong_count() > 0);
        let holder = Arc::new(Holder);
        self.by_client.insert(client, Arc::downgrade(&holder));
        Ok(PoolFile { _held: holder })
    }

    /// The pool files `client` holds.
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
        let mut files = PoolFiles::new(Some(32));
        let held: Vec<PoolFile> = (0..8)
            .map(|_| files.take(a.clone(), false).expect("under the cap"))
            .collect();
        assert_eq!(
            files.take(a.clone(), false).err(),
            Some(PoolsFull { cap: 8 })
        );
        assert!(files.take(b.clone(), false).is_ok());
        drop(held);
        assert_eq!(files.held(&a), 0);
        assert!(files.take(a, false).is_ok());
    }

    #[test]
    fn caps_follow_the_limit_and_xwayland_gets_more() {
        let unlimited = PoolFiles::new(None);
        assert_eq!((unlimited.per_client, unlimited.per_xwayland), (1024, 8192));
        let raised = PoolFiles::new(Some(524_288));
        assert_eq!((raised.per_client, raised.per_xwayland), (1024, 8192));
        let usual = PoolFiles::new(Some(1024));
        assert_eq!((usual.per_client, usual.per_xwayland), (256, 256));
        let mut none = PoolFiles::new(Some(3));
        let (a, _, _ends) = two_clients();
        assert_eq!(none.take(a, true).err(), Some(PoolsFull { cap: 0 }));
    }

    #[test]
    fn clients_that_hold_nothing_are_forgotten() {
        let (a, b, _ends) = two_clients();
        let mut files = PoolFiles::new(None);
        drop(files.take(a, false));
        let _kept = files.take(b, false);
        assert_eq!(files.by_client.len(), 1);
    }
}
