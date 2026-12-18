// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! How much of clients' GPU buffers the Floor accepts (A77, D114): made
//! from the memory those buffers live in, which Live reads from its GPU
//! (`livspeil_gpu_interop::graphics_memory`) and gives with
//! [`ToFloor::Dmabuf`](super::ToFloor::Dmabuf).
//!
//! The budget bounds what clients make Live hold, and shares it fairly; it
//! is not what keeps the GPU from running out (D109 does that, per window).
//! So it is a share of the memory, not all of it: the rest is Live's own
//! textures (and its copies of clients' buffers), what clients allocate
//! that is never shown, and the rest of the system.

/// The memory assumed when Live cannot say how much the GPU has (no
/// Vulkan heap): 2 GiB, so the budget is the 1 GiB in all and 512 MiB an
/// app it was before it followed the GPU.
pub const ASSUMED_GRAPHICS_MEMORY: u64 = 2 << 30;

/// The share of the memory clients' buffers may take together: one half.
const TOTAL_DIVISOR: u64 = 2;

/// The share of that total one app may take: a quarter, so on a GPU of
/// 4 GiB or more no fewer than four apps at their limit fill it.
const PER_APP_DIVISOR: u64 = 4;

/// What one app may take on a smaller GPU, where a quarter would stop a
/// single 4K app that works today: 512 MiB, what it was before the budget
/// followed the GPU.
const PER_APP_FLOOR: u64 = 512 << 20;

/// The most of the total that floor may be: half, so one app never takes
/// it all.
const PER_APP_FLOOR_DIVISOR: u64 = 2;

/// How many bytes of clients' GPU buffers (DMA-BUFs) the Floor accepts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DmabufLimits {
    /// In all.
    pub total: usize,
    /// Of one app: a Wayland client, or one X11 app of XWayland's.
    pub per_app: usize,
}

impl DmabufLimits {
    /// The limits for `memory` bytes of graphics memory, or for
    /// [`ASSUMED_GRAPHICS_MEMORY`] when it is not known: half of it in all,
    /// and for one app a quarter of that, or 512 MiB if that is more, but
    /// at most half.
    #[must_use]
    pub fn for_memory(memory: Option<u64>) -> Self {
        let memory = memory
            .filter(|&bytes| bytes > 0)
            .unwrap_or(ASSUMED_GRAPHICS_MEMORY);
        let total = memory / TOTAL_DIVISOR;
        let floor = PER_APP_FLOOR.min(total / PER_APP_FLOOR_DIVISOR);
        let bytes = |n: u64| usize::try_from(n).unwrap_or(usize::MAX);
        DmabufLimits {
            total: bytes(total),
            per_app: bytes((total / PER_APP_DIVISOR).max(floor)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{ASSUMED_GRAPHICS_MEMORY, DmabufLimits};

    const GIB: u64 = 1 << 30;

    /// The limits for `memory` in MiB: in all, and of one app.
    fn limits(memory: Option<u64>) -> (usize, usize) {
        let limits = DmabufLimits::for_memory(memory);
        (limits.total >> 20, limits.per_app >> 20)
    }

    #[test]
    fn the_limits_follow_the_gpus_memory() {
        // The owner's RTX 5070 Ti.
        assert_eq!(limits(Some(16 * GIB)), (8192, 2048));
        assert_eq!(limits(Some(8 * GIB)), (4096, 1024));
    }

    #[test]
    fn an_app_keeps_512_mib_on_a_small_gpu_but_never_over_half() {
        assert_eq!(limits(Some(4 * GIB)), (2048, 512));
        assert_eq!(limits(Some(3 * GIB)), (1536, 512));
        assert_eq!(limits(Some(2 * GIB)), (1024, 512));
        assert_eq!(limits(Some(GIB)), (512, 256));
    }

    #[test]
    fn unknown_memory_keeps_the_old_limits() {
        assert_eq!(limits(None), (1024, 512));
        assert_eq!(limits(Some(0)), (1024, 512));
        assert_eq!(limits(None), limits(Some(ASSUMED_GRAPHICS_MEMORY)));
    }
}
