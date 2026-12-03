// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: MPL-2.0

//! Waking the host from another thread.
//!
//! Something that runs beside the UI (a server on a thread of its own, a
//! file loader) hands its results over by messages and calls
//! [`Waker::wake`]. The host then runs the app's wake hook
//! ([`HostOptions::on_wake`](crate::HostOptions::on_wake)) on the UI
//! thread, where it reads the messages and changes the app. Wakes that
//! come while one is pending are one wake.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use livspeil_ui_core::App;
use winit::event_loop::EventLoopProxy;

use crate::HostEvent;

/// Wakes the host's event loop from any thread. Cheap to clone; made
/// before [`run`](crate::run), it works from the moment the host starts
/// (a wake before that is kept and delivered then).
#[derive(Clone, Default)]
pub struct Waker(Arc<Shared>);

#[derive(Default)]
struct Shared {
    proxy: Mutex<Option<EventLoopProxy<HostEvent>>>,
    pending: AtomicBool,
}

impl std::fmt::Debug for Waker {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Waker")
            .field("pending", &self.0.pending.load(Ordering::Relaxed))
            .finish_non_exhaustive()
    }
}

impl Waker {
    /// A waker not yet tied to a host.
    #[must_use]
    pub fn new() -> Self {
        Waker::default()
    }

    /// Ask the host to run its wake hook soon. Never blocks for long and
    /// never fails; after the host is gone it does nothing.
    pub fn wake(&self) {
        if self.0.pending.swap(true, Ordering::AcqRel) {
            return;
        }
        self.send();
    }

    /// Whether a wake is waiting to be handled.
    #[must_use]
    pub fn is_pending(&self) -> bool {
        self.0.pending.load(Ordering::Acquire)
    }

    fn send(&self) {
        let Ok(proxy) = self.0.proxy.lock() else {
            return;
        };
        if let Some(proxy) = proxy.as_ref() {
            let _ = proxy.send_event(HostEvent::Wake);
        }
    }

    /// Tie the waker to the host's event loop; a wake made before is sent
    /// now.
    pub(crate) fn connect(&self, proxy: EventLoopProxy<HostEvent>) {
        if let Ok(mut slot) = self.0.proxy.lock() {
            *slot = Some(proxy);
        }
        if self.is_pending() {
            self.send();
        }
    }

    /// The host is about to run the hook: wakes from now on are new.
    pub(crate) fn woken(&self) {
        self.0.pending.store(false, Ordering::Release);
    }
}

/// Run on the UI thread after [`Waker::wake`].
pub struct WakeHook {
    pub(crate) waker: Waker,
    pub(crate) hook: Box<dyn FnMut(&mut App)>,
}

impl WakeHook {
    /// `hook` runs after `waker` was woken.
    pub fn new(waker: &Waker, hook: impl FnMut(&mut App) + 'static) -> Self {
        WakeHook {
            waker: waker.clone(),
            hook: Box::new(hook),
        }
    }

    /// Run the hook (the host does this; public for custom event loops
    /// and tests).
    pub fn run(&mut self, app: &mut App) {
        self.waker.woken();
        (self.hook)(app);
    }
}

impl std::fmt::Debug for WakeHook {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WakeHook")
            .field("waker", &self.waker)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wakes_coalesce_until_the_hook_runs() {
        let waker = Waker::new();
        assert!(!waker.is_pending());
        // Before the host runs, a wake is kept.
        waker.wake();
        waker.wake();
        assert!(waker.is_pending());
        let count = std::rc::Rc::new(std::cell::Cell::new(0));
        let seen = count.clone();
        let mut hook = WakeHook::new(&waker, move |_| seen.set(seen.get() + 1));
        let mut app = App::new();
        hook.run(&mut app);
        assert_eq!(count.get(), 1);
        assert!(!waker.is_pending());
        // From another thread.
        let other = waker.clone();
        std::thread::spawn(move || other.wake())
            .join()
            .expect("thread");
        assert!(waker.is_pending());
    }
}
