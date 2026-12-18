// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! GPU interop the safe APIs cannot do (D88): the one crate in the
//! workspace allowed `unsafe`, kept small and reviewed on its own.
//!
//! What it does, on Linux with a Vulkan device:
//!
//! - [`dmabuf_support`] tells which DMA-BUF layouts (DRM format and
//!   modifier) the UI's device can import and sample, and its render node,
//!   for `linux-dmabuf-v1`'s feedback; and which it can import as render
//!   targets, for the scanout buffers of a session (desk spec slice T1).
//!   It asks Vulkan (`VK_EXT_image_drm_format_modifier`,
//!   `VK_EXT_physical_device_drm`) and keeps only layouts that import for
//!   those usages: sampled and copied from, or drawn into (with blending) and
//!   copied to. RGB layouts are single-plane; linear NV12 is advertised only
//!   when the device exposes the native two-plane texture feature.
//! - [`graphics_memory`] tells how much memory clients' buffers live in
//!   (the largest device-local heap of a discrete GPU, the largest heap of
//!   an integrated one), for the Floor's DMA-BUF budget (A77).
//! - [`import`] makes a client's DMA-BUF a [`wgpu::Texture`] with no copy,
//!   through wgpu-hal's `texture_from_dmabuf_fd`; dropping the texture frees
//!   the Vulkan image and its memory.
//! - [`import_target`] does the same for a buffer Live draws a frame into
//!   (`RENDER_ATTACHMENT | COPY_DST`), taken as holding nothing yet.
//! - [`acquire_target`] and [`release_target`] record the Vulkan ownership
//!   transfers needed around a session render target. The session submits
//!   acquire before rendering and release before the display reads the buffer.
//!
//! The device must have been made with
//! [`wgpu::Features::VULKAN_EXTERNAL_MEMORY_DMA_BUF`]; without it, or on
//! another backend, there is no support and nothing is imported.
//!
//! A client's buffer is untrusted: a plane shorter than its layout says is
//! refused before Vulkan sees it, and the driver refuses a file that is no
//! DMA-BUF. A render target gets the same checks.
//!
//! Sampled client buffers use an explicit foreign-queue ownership lifecycle
//! around every GPU use. Linear, non-disjoint NV12 is imported through a
//! dedicated Vulkan path and must be sampled through its two plane views;
//! tiled, disjoint, higher-bit-depth, compressed, and auxiliary-plane layouts
//! remain fail-closed. Cross-driver sampled import and format conversion
//! remain open work.
//!
//! On other systems the crate is empty.

#![cfg_attr(not(target_os = "linux"), allow(unused))]

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
mod memory;

#[cfg(target_os = "linux")]
pub use linux::{
    Dmabuf, DmabufSupport, ExternalSampledUse, ExternalTargetState, ImportError, Imported,
    ImportedFormat, Layout, NV12, Nv12Dmabuf, SyncError, acquire_sampled, acquire_target,
    dmabuf_support, import, import_nv12, import_target, release_sampled, release_target,
};
#[cfg(target_os = "linux")]
pub use memory::graphics_memory;

/// A DRM format code, as `fourcc` makes it.
#[must_use]
pub const fn fourcc(code: &[u8; 4]) -> u32 {
    (code[0] as u32) | ((code[1] as u32) << 8) | ((code[2] as u32) << 16) | ((code[3] as u32) << 24)
}

/// `DRM_FORMAT_ARGB8888`: B, G, R, A in memory.
pub const ARGB8888: u32 = fourcc(b"AR24");
/// `DRM_FORMAT_XRGB8888`: B, G, R and a byte that means nothing.
pub const XRGB8888: u32 = fourcc(b"XR24");
/// `DRM_FORMAT_ABGR8888`: R, G, B, A in memory.
pub const ABGR8888: u32 = fourcc(b"AB24");
/// `DRM_FORMAT_XBGR8888`: R, G, B and a byte that means nothing.
pub const XBGR8888: u32 = fourcc(b"XB24");

/// `DRM_FORMAT_MOD_LINEAR`.
pub const MOD_LINEAR: u64 = 0;

/// A device number from its major and minor (glibc's `makedev`).
#[must_use]
pub const fn makedev(major: u64, minor: u64) -> u64 {
    ((major & 0xffff_f000) << 32)
        | ((major & 0x0000_0fff) << 8)
        | ((minor & 0xffff_ff00) << 12)
        | (minor & 0x0000_00ff)
}

/// Return the Linux major component from a `dev_t` made with [`makedev`].
#[must_use]
pub const fn dev_major(dev: u64) -> u64 {
    ((dev >> 8) & 0xfff) | ((dev >> 32) & !0xfff)
}

/// Return the Linux minor component from a `dev_t` made with [`makedev`].
///
/// DRM render nodes use this component in their path (`renderD128`,
/// `renderD129`, ...). The kernel may assign a different minor on each boot,
/// so callers must not assume that `renderD128` is the active node.
#[must_use]
pub const fn dev_minor(dev: u64) -> u64 {
    (dev & 0xff) | ((dev >> 12) & 0xffff_ff00)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_and_devices_are_numbered_as_drm_does() {
        // From drm_fourcc.h.
        assert_eq!(ARGB8888, 0x3432_5241);
        assert_eq!(XRGB8888, 0x3432_5258);
        assert_eq!(ABGR8888, 0x3432_4241);
        assert_eq!(XBGR8888, 0x3432_4258);
        // /dev/dri/renderD128 is 226:128.
        assert_eq!(makedev(226, 128), (226 << 8) | 128);
        // High bits of each go above: 0x12_000 << 32, 0x345 << 8,
        // 0x678_00 << 12, 0x90.
        let dev = makedev(0x1_2345, 0x6_7890);
        assert_eq!(dev, 0x0001_2000_6783_4590);
        assert_eq!(dev_major(dev), 0x1_2345);
        assert_eq!(dev_minor(dev), 0x6_7890);
    }
}
