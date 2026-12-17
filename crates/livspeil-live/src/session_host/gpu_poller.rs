// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The worker that waits for the session GPU's completion callbacks, off the
//! session and input thread, and latches a lost device or a failed poll for
//! the host loop to end the session on.

use std::sync::mpsc;
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use livspeil_ui_host_winit::wgpu;

#[derive(Debug, Default)]
struct PollSignal {
    stop: bool,
    submitted: bool,
    error: Option<String>,
}

impl PollSignal {
    fn record_failure(&mut self, error: String) {
        if self.error.is_none() {
            self.error = Some(error);
        }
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
    pub(super) fn start(device: &wgpu::Device, wake_tx: mpsc::Sender<()>) -> Result<Self, String> {
        let signal = Arc::new((Mutex::new(PollSignal::default()), Condvar::new()));
        let callback_signal = signal.clone();
        device.set_device_lost_callback(move |reason, message| {
            let (lock, wake) = &*callback_signal;
            if let Ok(mut state) = lock.lock() {
                state.record_failure(format!("GPU device lost ({reason:?}): {message}"));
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
                                    state.record_failure(format!(
                                        "GPU completion polling failed: {error}"
                                    ));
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

    pub(super) fn failure(&self) -> Option<String> {
        let (lock, _) = &*self.signal;
        lock.lock().ok().and_then(|state| state.error.clone())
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

    #[test]
    fn gpu_poll_failure_is_latched_without_replacing_the_first_cause() {
        let mut signal = PollSignal::default();
        signal.record_failure("device lost".to_owned());
        signal.record_failure("poll failed".to_owned());
        assert_eq!(signal.error.as_deref(), Some("device lost"));
    }
}
