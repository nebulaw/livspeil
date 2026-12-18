// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The Livspeil Floor: the Wayland side of Livspeil (D89), Linux only.
//!
//! The platform-independent math lives in [`geometry`] and [`stats`] and
//! builds everywhere; everything else is behind `cfg(target_os = "linux")`
//! and its dependencies are target-gated, so `cargo build --workspace` on
//! macOS never compiles Smithay.
//!
//! # How the parts fit
//!
//! - `server`: Live's Wayland backend. A protocol-only server (no
//!   renderer) on a thread of its own, talking to Live only by messages:
//!   `FromFloor` (a toplevel opened, retitled, a picture, closed, a client
//!   disconnected) and `ToFloor` (configure, close, focus, pointer and key
//!   input, frame done). `livspeil try` runs it; `livspeil wake` will too
//!   for the session path.
//! - `session`: the screen of `--session` (desk spec slice T1): messages
//!   with Live (`FromSession`, `ToSession`), the choices of mode and
//!   buffer layout, the flip bookkeeping and a probe that needs no DRM
//!   master; with the `session` feature, the thread that takes the seat
//!   (libseat), sets the mode and flips the buffers Live draws into.
//! - `state`, `common`, `render`, `shaders`, `nested` and `tty`: the
//!   research compositor of the spike, with its own GLES renderer
//!   (`floor-nested`, `floor-tty`). It stays as research until Live draws
//!   everything (`docs/decisions/floor-renderer.md`).
//! - `testclient`: a real Wayland client for the tests.
//!
//! # Rules it keeps
//!
//! - Everything a client sends is untrusted. Shared memory is never
//!   mapped: a pool must be a regular file of at least its size, buffers
//!   are checked when made (at most 8192 a side, stride, bounds, format),
//!   and pixels are read with `pread`, so a client that shrinks its file
//!   is disconnected instead of crashing the server. A client that breaks
//!   the protocol is disconnected; the server and the other clients go on.
//! - No `unsafe` (D88 keeps it to one future interop crate).
//! - At most one picture per window is on its way to Live; the next waits
//!   for Live's frame.

pub mod geometry;
pub mod stats;

/// A DMA-BUF format/modifier pair together with the largest image size the
/// importing device reported for that layout.
///
/// This is an internal Floor↔Live capability, not a promise that every
/// client buffer with the pair is valid. The protocol boundary still checks
/// plane count, dimensions and the advertised pair before it takes ownership.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DmabufLayout {
    /// DRM fourcc format.
    pub format: u32,
    /// DRM modifier.
    pub modifier: u64,
    /// Number of DMA-BUF planes required by this layout.
    ///
    /// Keeping this in the capability rather than inferring it at the
    /// protocol boundary lets a future format-aware importer describe
    /// multi-plane YUV without weakening the current single-plane path.
    pub plane_count: u8,
    /// Largest importable width.
    pub max_width: u32,
    /// Largest importable height.
    pub max_height: u32,
}

impl DmabufLayout {
    /// Whether the importing device reported support for this image size.
    #[must_use]
    pub const fn supports_size(self, width: i32, height: i32) -> bool {
        width > 0
            && height > 0
            && (width as u32) <= self.max_width
            && (height as u32) <= self.max_height
    }

    /// Whether this capability describes the supplied number of planes.
    #[must_use]
    pub const fn supports_planes(self, plane_count: usize) -> bool {
        self.plane_count != 0 && plane_count == self.plane_count as usize
    }
}

#[cfg(target_os = "linux")]
pub mod common;

#[cfg(target_os = "linux")]
pub mod listener;

#[cfg(target_os = "linux")]
pub mod open_files;

#[cfg(target_os = "linux")]
pub mod state;

#[cfg(target_os = "linux")]
pub mod shaders;

#[cfg(target_os = "linux")]
pub mod render;

#[cfg(target_os = "linux")]
pub mod testclient;

#[cfg(target_os = "linux")]
pub mod nested;

#[cfg(target_os = "linux")]
pub mod server;

#[cfg(target_os = "linux")]
pub mod session;

#[cfg(all(target_os = "linux", feature = "tty"))]
pub mod tty;
