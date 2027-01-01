// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: MPL-2.0

//! Livspeil UI desktop host on winit (macOS first) with wgpu surfaces.
//!
//! [`run`] opens a window, translates winit events into
//! `livspeil-ui-core` input ([`input`]), paces frames on demand
//! ([`pacing`]: idle = no frames and no timers), and hands each frame's
//! [`Scene`](livspeil_ui_core::Scene) to a [`SceneRenderer`], which owns
//! all GPU work. The host also applies the app's platform requests: cursor
//! shape, IME enablement and candidate window position, clipboard
//! copy/paste, window requests (move, zoom, minimize from a custom
//! titlebar) and pointer grabs (lock or confine the pointer while the
//! window has the focus, delivering raw motion meanwhile; see
//! [`livspeil_ui_core::PointerGrab`]), and polls config files for hot
//! reload when asked to. A
//! [`SurfaceSource`] draws pictures that elements show, on the same device.
//! Another thread wakes the UI thread through a [`Waker`]
//! ([`HostOptions::on_wake`]), for example when a picture arrives.
//!
//! Frames follow the display: the refresh rate of the monitor the window
//! is on, or, when the display does not say (Wayland), the rate learned
//! from frames. A frame HUD (F3) and frame log (F4) measure real frame
//! times when [`HostOptions::frame_hud`] is set.
//!
//! ```no_run
//! use livspeil_ui_core::{App, Scene};
//! use livspeil_ui_host_winit::{HostError, HostOptions, RenderTarget, SceneRenderer, run};
//! use livspeil_ui_render::GpuContext;
//!
//! struct Nothing;
//! impl SceneRenderer for Nothing {
//!     fn render(&mut self, _: &GpuContext, _: &RenderTarget<'_>, _: &Scene) -> Result<(), HostError> {
//!         Ok(())
//!     }
//! }
//!
//! run(App::new(), Nothing, HostOptions::default().title("Hello"))?;
//! # Ok::<(), HostError>(())
//! ```
//!
//! Design notes: `docs/ui-host.md`.

mod accessibility;
mod error;
pub mod frame_stats;
mod gpu_info;
mod host;
pub mod hud;
pub mod input;
mod options;
pub mod pacing;
#[cfg(feature = "widgets")]
mod paint_renderer;
mod platform;
mod renderer;
mod scroll_phases;
mod surfaces;
mod waker;
pub mod widget_platform;

pub use accessibility::Accessibility;
pub use error::HostError;
pub use gpu_info::{FormatReport, GpuReport, gpu_info};
pub use host::{Host, HostEvent, run};
pub use hud::HudOptions;
pub use livspeil_ui_render::{BlurPath, BlurSupport};
pub use livspeil_ui_render::{SurfaceRequest, SurfaceTexture, TexturePart};
pub use options::FrameDriver;
pub use options::{
    ActionHook, CloseHook, ConfigHook, FRAME_LATENCY_ENV, HostOptions, PRESENT_MODE_ENV,
    SurfaceOptions, Surfaces, Titlebar, WindowOptions, parse_present_mode, pick_format,
    surface_config,
};
#[cfg(feature = "widgets")]
pub use paint_renderer::{PaintRenderer, clear_color, widen_text_runs, without_backdrops};
pub use platform::{
    Clipboard, ImeState, MemoryClipboard, SystemClipboard, WindowAction, cursor_icon,
    grab_hides_cursor, grab_modes, service_clipboard, window_action,
};
pub use renderer::{Pictures, RenderTarget, RenderTimings, SceneRenderer};
pub use surfaces::{DeviceNeeds, SurfaceGpu, SurfaceSource};
pub use waker::{WakeHook, Waker};
#[cfg(feature = "widgets")]
pub use widget_platform::WidgetClipboard;

pub use accesskit_winit;

pub use wgpu;
pub use winit;
