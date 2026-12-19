// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The worker that waits for the session GPU's completion callbacks, off the
//! session and input thread, and latches a lost device or a failed poll for
//! the host loop to end the session on.

use std::sync::mpsc;
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use livspeil_ui_host_winit::wgpu;

use super::end::GpuFailure;

#[derive(Debug, Default)]
struct PollSignal {
    stop: bool,
    submitted: bool,
    failure: Option<GpuFailure>,
}

impl PollSignal {
    /// Keep the first failure: later ones follow from it.
    fn record_failure(&mut self, failure: GpuFailure) {
        self.failure.get_or_insert(failure);
    }
}

/// A GPU that stays busy, for the probes ([`Output::Headless`]): the worker
/// does not look for completions between these times after the session
/// started, so none of its callbacks runs until then.
///
/// [`Output::Headless`]: super::Output::Headless
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CompletionHold {
    /// When the completions stop.
    pub from: Duration,
    /// When they come again.
    pub until: Duration,
}

impl CompletionHold {
    /// How much of the hold is left, `at` this long after the start: nothing
    /// outside it.
    fn left(self, at: Duration) -> Duration {
        if at < self.from {
            return Duration::ZERO;
        }
        self.until.saturating_sub(at)
    }
}

/// Drives wgpu completion callbacks away from the session/input thread.
///
/// wgpu callbacks are delivered by `Device::poll`, but waiting for them on
/// the UI thread couples input latency to GPU execution time. This worker is
/// submission-driven: it sleeps on a condition variable while idle, then
/// waits for submitted queue work and lets the existing callbacks wake the
/// normal session loop.
pub(super) struct GpuPoller {
    signal: Arc<(Mutex<PollSignal>, Condvar)>,
    thread: Option<JoinHandle<()>>,
}

impl GpuPoller {
    /// Start the worker. `hold` is a probe's, with when its session started;
    /// the seat has none.
    pub(super) fn start(
        device: &wgpu::Device,
        wake_tx: mpsc::Sender<()>,
        hold: Option<(Instant, CompletionHold)>,
    ) -> Result<Self, String> {
        let signal = Arc::new((Mutex::new(PollSignal::default()), Condvar::new()));
        let callback_signal = signal.clone();
        device.set_device_lost_callback(move |reason, message| {
            let (lock, wake) = &*callback_signal;
            if let Ok(mut state) = lock.lock() {
                state.record_failure(GpuFailure::Lost(format!("({reason:?}): {message}")));
                wake.notify_one();
            }
            let _ = wake_tx.send(());
        });
        let worker_signal = signal.clone();
        let worker_device = device.clone();
        let thread = std::thread::Builder::new()
            .name("livspeil-gpu-poller".into())
            .spawn(move || {
                loop {
                    let (lock, wake) = &*worker_signal;
                    let mut state = match lock.lock() {
                        Ok(state) => state,
                        Err(_) => return,
                    };
                    while !state.stop && !state.submitted {
                        state = match wake.wait(state) {
                            Ok(state) => state,
                            Err(_) => return,
                        };
                    }
                    if let Some((started, hold)) = hold {
                        let left = hold.left(started.elapsed());
                        state = match wake.wait_timeout_while(state, left, |s| !s.stop) {
                            Ok((state, _)) => state,
                            Err(_) => return,
                        };
                    }
                    if state.stop {
                        return;
                    }
                    state.submitted = false;
                    drop(state);

                    loop {
                        let result = worker_device.poll(wgpu::PollType::Wait {
                            submission_index: None,
                            timeout: Some(Duration::from_millis(100)),
                        });
                        match result {
                            Ok(_) => break,
                            Err(wgpu::PollError::Timeout) => {
                                let stop = lock.lock().map(|state| state.stop).unwrap_or(true);
                                if stop {
                                    return;
                                }
                            }
                            Err(error) => {
                                if let Ok(mut state) = lock.lock() {
                                    state.record_failure(GpuFailure::Poll(error.to_string()));
                                    wake.notify_one();
                                }
                                return;
                            }
                        }
                    }
                }
            })
            .map_err(|error| format!("cannot start GPU completion poller: {error}"))?;
        Ok(Self {
            signal,
            thread: Some(thread),
        })
    }

    /// Why the GPU can no longer be waited for, if it cannot: the first
    /// failure recorded, else that the worker itself is gone (it only ends
    /// with a failure or with the poller), which would leave every frame
    /// unpresented.
    pub(super) fn failure(&self) -> Option<GpuFailure> {
        // Read before the signal: a worker records why before it ends.
        let ended = self.thread.as_ref().is_none_or(JoinHandle::is_finished);
        let (lock, _) = &*self.signal;
        let (recorded, poisoned) = match lock.lock() {
            Ok(state) => (state.failure.clone(), false),
            Err(poisoned) => (poisoned.into_inner().failure.clone(), true),
        };
        recorded
            .or_else(|| (ended || poisoned).then(|| GpuFailure::Poll("its thread died".to_owned())))
    }

    pub(super) fn submitted(&self) {
        Self::wake(&self.signal);
    }

    /// A callback that has the worker poll the device, for the code that
    /// holds the completion callbacks.
    pub(super) fn waker(&self) -> impl Fn() + 'static {
        let signal = self.signal.clone();
        move || Self::wake(&signal)
    }

    /// Have the worker poll the device: work was submitted, or a
    /// completion callback waits for it.
    fn wake(signal: &(Mutex<PollSignal>, Condvar)) {
        let (lock, wake) = signal;
        if let Ok(mut state) = lock.lock() {
            state.submitted = true;
            wake.notify_one();
        }
    }
}

impl Drop for GpuPoller {
    fn drop(&mut self) {
        let (lock, wake) = &*self.signal;
        if let Ok(mut state) = lock.lock() {
            state.stop = true;
            wake.notify_one();
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A poller whose thread runs `body` on its signal, then ends.
    fn ended(body: impl FnOnce(&Mutex<PollSignal>) + Send + 'static) -> GpuPoller {
        let signal = Arc::new((Mutex::new(PollSignal::default()), Condvar::new()));
        let shared = signal.clone();
        let thread = std::thread::spawn(move || body(&shared.0));
        while !thread.is_finished() {
            std::thread::yield_now();
        }
        GpuPoller {
            signal,
            thread: Some(thread),
        }
    }

    #[test]
    fn a_poller_whose_thread_ended_is_a_failure() {
        assert!(matches!(ended(|_| {}).failure(), Some(GpuFailure::Poll(_))));
    }

    #[test]
    fn a_poisoned_poller_is_a_failure_and_keeps_the_first_cause() {
        let poisoned = ended(|signal| {
            let _held = signal.lock();
            panic!("the poller's own panic, expected by this test");
        });
        assert!(matches!(poisoned.failure(), Some(GpuFailure::Poll(_))));
        let lost = GpuFailure::Lost("(Unknown): hung".to_owned());
        let first = lost.clone();
        let poisoned = ended(move |signal| {
            let mut held = signal.lock().expect("not poisoned yet");
            held.record_failure(first);
            panic!("the poller's own panic, expected by this test");
        });
        assert_eq!(poisoned.failure(), Some(lost));
    }

    #[test]
    fn a_hold_lasts_from_its_start_to_its_end() {
        let ms = Duration::from_millis;
        let hold = CompletionHold {
            from: ms(500),
            until: ms(700),
        };
        let left = [0, 499, 500, 650, 700, 900].map(|at| hold.left(ms(at)));
        assert_eq!(left, [0, 0, 200, 50, 0, 0].map(ms));
    }

    #[test]
    fn gpu_poll_failure_is_latched_without_replacing_the_first_cause() {
        let mut signal = PollSignal::default();
        let lost = GpuFailure::Lost("(Unknown): hung".to_owned());
        signal.record_failure(lost.clone());
        signal.record_failure(GpuFailure::Poll("no device".to_owned()));
        assert_eq!(signal.failure, Some(lost));
    }
}
