// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Video memory for a window's content (D109): the one way a client's
//! pixels become GPU memory.
//!
//! Every texture a window's content needs (its picture, a surface part, a
//! GPU buffer's snapshot, crop copy or import) and every upload into one is
//! made through [`Pictures::client_gpu`], inside error scopes. The GPU's
//! refusal becomes a typed [`Refused`] instead of reaching wgpu's default
//! handler, which panics on the UI thread and ends the session. The caller
//! keeps what the window had: its last picture, or none if it had none yet.
//! A validation or internal error a client's odd buffer causes is caught the
//! same way, so it touches only that window (F7.1).
//!
//! What survives on wgpu 30 (`wgpu-core` 30.0.2): only the allocation of a
//! texture's own memory is a recoverable out-of-memory
//! (`device/resource.rs:1671`, `handle_hal_error_with_nonfatal_oom`). Out of
//! memory for an upload's staging buffer (`resource.rs:1274` and `:1276`,
//! from `device/queue.rs:998` and `:1013`), for a view
//! (`device/resource.rs:2124`) or for the clear views of a render target
//! (`:1710`) goes through `handle_hal_error`, which loses the device
//! (`:701` to `:707`): the device-lost callback then ends the session
//! cleanly with its reason (D107), and no scope can keep the window.
//!
//! Nothing is latched: a refused window's next picture is tried as usual,
//! and while one of its pictures was refused Live asks the Floor for the
//! window's content again, at a falling rate, in the pictures' upkeep
//! (`SurfaceSource::maintain`) rather than in a picture of the window, so
//! it is asked while its root keeps committing too. The host wakes for it
//! ([`Pictures::next_retry`]), so a window that never draws again still
//! shows once memory is free when nothing else draws either. A refused GPU
//! buffer goes back to its client, and the Floor does not send again a
//! buffer Live gave back and sends a buffer's planes once: Live keeps the
//! planes, and the window shows with its client's next commit of that
//! buffer. Each window's episodes are logged
//! in [`ClientMemory`], once when one begins and once when it ends, only
//! the first few and then every power of two, so a client asking for too
//! much over and over cannot fill the log.
//!
//! Live's own frame is not made here: a frame of ours that the GPU fails to
//! draw, and a lost device, end the session (D107).

use super::*;

/// Why the GPU made nothing for a window's content.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Refused {
    /// The GPU has no memory for it now.
    OutOfMemory,
    /// The GPU would not make it (a validation or internal error, as a
    /// client's odd buffer can cause): what it said, bounded.
    Rejected(String),
}

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Refused::OutOfMemory => f.write_str("out of video memory"),
            Refused::Rejected(why) => write!(f, "refused by the GPU: {why}"),
        }
    }
}

/// Video memory that runs out for one window on purpose: a probe's fault
/// (D109). Every texture or upload for `window` from `from` until `until`
/// after [`Pictures::fail_memory`] is refused as out of memory, at the
/// place a full GPU refuses it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MemoryFault {
    /// The window whose content gets no memory.
    pub window: WindowId,
    /// From when, after the faults were given.
    pub from: Duration,
    /// Until when, after the faults were given.
    pub until: Duration,
}

/// Each window's memory episodes, and the faults a probe gave. Owned by
/// [`Pictures`]; an entry goes with its window.
#[derive(Debug, Default)]
pub(super) struct ClientMemory {
    faults: Vec<MemoryFault>,
    /// When the faults were given.
    since: Option<Instant>,
    episodes: HashMap<WindowId, Episodes>,
}

/// One window's episodes: how many began, and whether one is open now.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Episodes {
    began: u32,
    open: bool,
    /// Whether the open one was logged, so its end is too.
    logged: bool,
    /// When to ask the Floor for the window's content again, and how many
    /// times it was asked: set by a refusal, ended once the window shows
    /// its content.
    retry: Option<(Instant, u32)>,
}

impl Episodes {
    fn retry_due(&mut self, now: Instant) -> bool {
        let Some((at, asked)) = self.retry else {
            return false;
        };
        if now < at {
            return false;
        }
        let wait = FIRST_RETRY
            .saturating_mul(1 << asked.min(8))
            .min(LONGEST_RETRY);
        self.retry = Some((now + wait, asked.saturating_add(1)));
        true
    }
}

/// The first wait before a refused window's content is asked for again;
/// each wait after doubles, up to [`LONGEST_RETRY`].
const FIRST_RETRY: Duration = Duration::from_millis(100);
const LONGEST_RETRY: Duration = Duration::from_secs(2);

/// What a window's latest attempt changed in the log.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Said {
    /// Nothing to say: the same episode, or one past the sampled ones.
    Nothing,
    /// An episode began (the `n`th of the window).
    Began(u32),
    /// The episode ended: memory for the window again.
    Ended,
}

impl ClientMemory {
    /// Refuse `window`'s content as a full GPU would, from now on as
    /// `faults` say. Replaces the faults given before.
    pub(super) fn fail(&mut self, faults: Vec<MemoryFault>) {
        self.since = Some(Instant::now());
        self.faults = faults;
    }

    /// Make what `window`'s content needs with `make`, inside error scopes
    /// on `device`. A window under a fault gets instead work the GPU
    /// refuses in those scopes (a texture over its limits: a validation
    /// error, which loses nothing), taken for no memory. What is said about
    /// it is in the second half.
    pub(super) fn make<T>(
        &mut self,
        device: &wgpu::Device,
        window: WindowId,
        make: impl FnOnce() -> Result<T, Refused>,
    ) -> (Result<T, Refused>, Said) {
        let made = if self.faulted(window) {
            let refused = guarded(device, || {
                over_the_limit(device);
                Ok(())
            });
            debug_assert!(refused.is_err(), "the GPU made a texture over its limits");
            Err(Refused::OutOfMemory)
        } else {
            guarded(device, make)
        };
        let said = self.note(window, made.is_ok());
        (made, said)
    }

    /// Call `each` with every window whose content is due to be asked for
    /// again now: a picture of it was refused and the wait since the last
    /// ask is over. Each next wait is twice as long, up to two seconds.
    pub(super) fn take_due(&mut self, now: Instant, mut each: impl FnMut(WindowId)) {
        for (&window, episodes) in &mut self.episodes {
            if episodes.retry_due(now) {
                each(window);
            }
        }
    }

    /// When a window's content is next due to be asked for again.
    pub(super) fn next_retry(&self) -> Option<Instant> {
        self.episodes
            .values()
            .filter_map(|episodes| episodes.retry.map(|(at, _)| at))
            .min()
    }

    /// Nothing of `window` to ask the Floor for again: it shows its
    /// content, or what was refused cannot be sent again (a GPU buffer given
    /// back to its client heals with the client's next commit).
    pub(super) fn settled(&mut self, window: WindowId) {
        if let Some(episodes) = self.episodes.get_mut(&window) {
            episodes.retry = None;
        }
    }

    fn faulted(&self, window: WindowId) -> bool {
        let Some(since) = self.since else {
            return false;
        };
        let now = since.elapsed();
        self.faults
            .iter()
            .any(|f| f.window == window && (f.from..f.until).contains(&now))
    }

    /// Count `window`'s attempt: an episode begins at its first refusal and
    /// ends at its next success.
    fn note(&mut self, window: WindowId, made: bool) -> Said {
        if made {
            let Some(episodes) = self.episodes.get_mut(&window) else {
                return Said::Nothing;
            };
            let was = std::mem::replace(&mut episodes.open, false);
            return if was && std::mem::take(&mut episodes.logged) {
                Said::Ended
            } else {
                Said::Nothing
            };
        }
        let episodes = self.episodes.entry(window).or_default();
        if episodes.retry.is_none() {
            episodes.retry = Some((Instant::now() + FIRST_RETRY, 0));
        }
        if episodes.open {
            return Said::Nothing;
        }
        episodes.open = true;
        episodes.began = episodes.began.saturating_add(1);
        episodes.logged = should_log_composition_failure(episodes.began);
        if episodes.logged {
            Said::Began(episodes.began)
        } else {
            Said::Nothing
        }
    }

    /// `window` is gone.
    pub(super) fn forget(&mut self, window: WindowId) {
        self.episodes.remove(&window);
    }
}

/// Run `make` with the GPU's refusals captured instead of handed to wgpu's
/// default handler (which panics): out of memory first, then validation and
/// internal errors, then `make`'s own answer. A scope costs a push and a pop
/// on this thread, paid only when a client's content is made or uploaded,
/// never per frame.
pub(super) fn guarded<T>(
    device: &wgpu::Device,
    make: impl FnOnce() -> Result<T, Refused>,
) -> Result<T, Refused> {
    let memory = device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
    let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let internal = device.push_error_scope(wgpu::ErrorFilter::Internal);
    let made = make();
    // Scopes pop in the reverse order of their push.
    let internal = pollster::block_on(internal.pop());
    let validation = pollster::block_on(validation.pop());
    let memory = pollster::block_on(memory.pop());
    if memory.is_some() {
        return Err(Refused::OutOfMemory);
    }
    match validation.or(internal) {
        Some(error) => Err(Refused::Rejected(bounded_log_text(&error.to_string()))),
        None => made,
    }
}

/// A texture one texel wider than `device` allows: refused by validation
/// before any memory is asked for.
fn over_the_limit(device: &wgpu::Device) {
    let side = device.limits().max_texture_dimension_2d.saturating_add(1);
    let _ = device.create_texture(&content_texture(
        "over the limit",
        (side, 1),
        wgpu::TextureFormat::Bgra8Unorm,
        wgpu::TextureUsages::TEXTURE_BINDING,
    ));
}

impl Pictures {
    /// Probes: refuse windows' content as a full GPU would, as `faults` say
    /// (times from now). An empty list ends them.
    #[doc(hidden)]
    pub fn fail_memory(&mut self, faults: Vec<MemoryFault>) {
        self.memory.fail(faults);
    }

    /// When the pictures next need the host awake: a refused window's
    /// content is due to be asked for again (D109). The host wakes then even
    /// if nothing draws, and calls [`SurfaceSource::maintain`], which asks.
    #[must_use]
    pub fn next_retry(&self) -> Option<Instant> {
        self.memory.next_retry()
    }

    /// Ask the Floor again for the content of every window a refusal left
    /// behind whose wait is over, whether or not a frame of it waits: a
    /// client committing every frame would otherwise keep a dropped part
    /// missing for ever (its `Keep` finds nothing, and one resend is
    /// already in flight).
    pub(super) fn retry_refused(&mut self) {
        let mut due = Vec::new();
        self.memory
            .take_due(Instant::now(), |window| due.push(window));
        for window in due {
            self.resend_pending.remove(&window);
            self.request_resend(window);
        }
    }

    /// The one way `window`'s content becomes GPU memory (D109): `make` runs
    /// inside error scopes; a refusal is counted, logged at a bounded rate,
    /// and returned for the caller to keep what the window had.
    pub(super) fn client_gpu<T>(
        &mut self,
        device: &wgpu::Device,
        window: WindowId,
        make: impl FnOnce() -> Result<T, Refused>,
    ) -> Result<T, Refused> {
        let (made, said) = self.memory.make(device, window, make);
        if let Err(refused) = &made {
            let mut store = self.store.borrow_mut();
            store.counts.memory_refusals = store.counts.memory_refusals.saturating_add(1);
            if let Said::Began(episode) = said {
                tracing::warn!(
                    window = window.0,
                    episode,
                    %refused,
                    "the GPU made nothing for the window: it keeps its last picture"
                );
            }
        } else if said == Said::Ended {
            tracing::info!(
                window = window.0,
                "the GPU makes the window's pictures again"
            );
        }
        made
    }

    /// A texture for `window`'s content, with its view, through
    /// [`Pictures::client_gpu`].
    pub(super) fn client_texture(
        &mut self,
        device: &wgpu::Device,
        window: WindowId,
        descriptor: &wgpu::TextureDescriptor<'_>,
        opaque: bool,
    ) -> Result<Texture, Refused> {
        self.client_gpu(device, window, || {
            let texture = device.create_texture(descriptor);
            let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
            Ok(Texture {
                view,
                size: (descriptor.size.width, descriptor.size.height),
                opaque,
                texture,
                whole_next: false,
            })
        })
    }
}

/// A plain 2D texture of `size` for a window's content.
pub(super) fn content_texture(
    label: &'static str,
    (width, height): (u32, u32),
    format: wgpu::TextureFormat,
    usage: wgpu::TextureUsages,
) -> wgpu::TextureDescriptor<'static> {
    wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage,
        view_formats: &[],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ONE: WindowId = WindowId(1);
    const TWO: WindowId = WindowId(2);

    fn device() -> wgpu::Device {
        wgpu::Device::noop(&wgpu::DeviceDescriptor::default()).0
    }

    /// A texture the GPU refuses (no mip level), as a client's odd buffer
    /// can make: without the scopes wgpu's handler panics.
    fn refused_texture(device: &wgpu::Device) -> wgpu::Texture {
        device.create_texture(&wgpu::TextureDescriptor {
            mip_level_count: 0,
            ..content_texture(
                "odd",
                (16, 16),
                wgpu::TextureFormat::Bgra8Unorm,
                wgpu::TextureUsages::TEXTURE_BINDING,
            )
        })
    }

    #[test]
    fn a_texture_the_gpu_refuses_is_a_typed_error_not_a_panic() {
        let device = device();
        let made = guarded(&device, || Ok(refused_texture(&device)));
        assert!(matches!(made, Err(Refused::Rejected(_))), "{made:?}");
        // The device goes on: the next texture is made.
        let next = guarded(&device, || {
            Ok(device.create_texture(&content_texture(
                "next",
                (16, 16),
                wgpu::TextureFormat::Bgra8Unorm,
                wgpu::TextureUsages::TEXTURE_BINDING,
            )))
        });
        assert!(next.is_ok());
    }

    #[test]
    fn a_fault_refuses_only_its_window_and_only_while_it_lasts() {
        let device = device();
        let mut memory = ClientMemory::default();
        memory.fail(vec![MemoryFault {
            window: ONE,
            from: Duration::ZERO,
            until: Duration::from_millis(50),
        }]);
        let made = |memory: &mut ClientMemory, window| memory.make(&device, window, || Ok(())).0;
        assert_eq!(made(&mut memory, ONE), Err(Refused::OutOfMemory));
        assert_eq!(made(&mut memory, TWO), Ok(()));
        std::thread::sleep(Duration::from_millis(60));
        assert_eq!(made(&mut memory, ONE), Ok(()), "memory free again");
    }

    #[test]
    fn an_episode_is_said_once_when_it_begins_and_once_when_it_ends() {
        let mut memory = ClientMemory::default();
        assert_eq!(memory.note(ONE, true), Said::Nothing);
        assert_eq!(memory.note(ONE, false), Said::Began(1));
        // The same episode: every frame of it says nothing more.
        for _ in 0..100 {
            assert_eq!(memory.note(ONE, false), Said::Nothing);
        }
        // Another window's episode is its own.
        assert_eq!(memory.note(TWO, false), Said::Began(1));
        assert_eq!(memory.note(ONE, true), Said::Ended);
        assert_eq!(memory.note(ONE, true), Said::Nothing);
        assert_eq!(memory.note(ONE, false), Said::Began(2));
        memory.forget(ONE);
        assert_eq!(memory.note(ONE, false), Said::Began(1), "a new window");
    }

    #[test]
    fn a_window_refused_over_and_over_says_little() {
        let mut memory = ClientMemory::default();
        // A client that asks for too much, then for what fits, 10 000 times.
        let lines: usize = (0..10_000)
            .map(|_| {
                [memory.note(ONE, false), memory.note(ONE, true)]
                    .iter()
                    .filter(|said| **said != Said::Nothing)
                    .count()
            })
            .sum();
        assert!(lines <= 2 * 18, "{lines} lines");
    }

    /// Whether `window` is among the windows due now.
    fn due(memory: &mut ClientMemory, window: WindowId, now: Instant) -> bool {
        let mut found = false;
        memory.take_due(now, |due| found |= due == window);
        found
    }

    #[test]
    fn a_refused_window_is_asked_for_again_less_and_less_often_until_it_shows() {
        let mut memory = ClientMemory::default();
        let start = Instant::now();
        assert!(!due(&mut memory, ONE, start), "nothing was refused");
        memory.note(ONE, false);
        assert!(!due(&mut memory, ONE, start), "not at once");
        let asks = |memory: &mut ClientMemory| {
            (1..=1000)
                .filter(|step| due(memory, ONE, start + Duration::from_millis(10 * step)))
                .count()
        };
        // Ten seconds: after 0.1, 0.2, 0.4, 0.8, 1.6 s, then every 2 s.
        let asked = asks(&mut memory);
        assert!((7..=10).contains(&asked), "{asked} asks in ten seconds");
        assert!(!due(&mut memory, TWO, start + Duration::from_secs(20)));
        assert!(memory.next_retry().is_some(), "the host wakes for it");
        memory.settled(ONE);
        assert!(!due(&mut memory, ONE, start + Duration::from_secs(30)));
        assert_eq!(memory.next_retry(), None, "nothing to wake for");
    }
}
