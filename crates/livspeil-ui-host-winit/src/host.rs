// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: MPL-2.0

//! The winit application: window, surface, event loop glue.
//!
//! Everything with logic lives in pure modules ([`crate::input`],
//! [`crate::pacing`], [`crate::options`], [`crate::platform`]); this file
//! only moves data between winit, wgpu and the core.

use std::sync::Arc;
use std::time::{Duration, Instant};

use livspeil_ui_core::{App, CursorShape, FrameScheduler, InputEvent, Keymap, PointerGrab, Scene};
use livspeil_ui_render::GpuContext;
use livspeil_ui_theme::ConfigWatcher;
use winit::application::ApplicationHandler;
use winit::dpi::{LogicalPosition, LogicalSize, PhysicalSize};
use winit::event::{DeviceEvent, DeviceId, ElementState, KeyEvent, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy};
use winit::keyboard::{Key, NamedKey};
use winit::window::{CursorGrabMode, Window, WindowAttributes, WindowId};

use crate::accessibility::Accessibility;
use crate::frame_stats::{FrameLog, FrameSample, FrameStats, GpuReport, HUD_WINDOW, dump_text};
use crate::hud::{HudOptions, banner_commands, hud_commands};
use crate::input::{InputTranslator, KeyInput};
use crate::options::FrameDriver;
use crate::options::{
    ActionHook, CloseHook, ConfigHook, HostOptions, SurfaceOptions, Surfaces, Titlebar,
    WindowOptions, surface_config,
};
use crate::pacing::{FrameTimes, Pacer, Wake};
use crate::platform::{
    Clipboard, ImeState, SystemClipboard, WindowAction, cursor_icon, grab_hides_cursor, grab_modes,
    service_clipboard, window_action,
};
use crate::surfaces::{DeviceNeeds, SurfaceGpu, device_request};
use crate::waker::WakeHook;
use crate::widget_platform::{
    CaretBlink, apply_config_event, role_cursor, scene_without, text_focus,
};
use crate::{HostError, RenderTarget, RenderTimings, SceneRenderer};

/// Open a window and run `app` in it until the window is closed.
///
/// Must be called on the main thread (macOS requirement).
///
/// # Errors
/// Event loop, window, surface and device creation failures.
pub fn run<R: SceneRenderer>(app: App, renderer: R, options: HostOptions) -> Result<(), HostError> {
    let event_loop = EventLoop::<HostEvent>::with_user_event()
        .build()
        .map_err(|e| HostError::EventLoop(e.to_string()))?;
    let mut host = Host::new(app, renderer, options);
    host.set_proxy(event_loop.create_proxy());
    event_loop
        .run_app(&mut host)
        .map_err(|e| HostError::EventLoop(e.to_string()))?;
    host.write_frame_log("summary at exit");
    let t = host.frame_times();
    log::info!(
        "frames: {} drawn, {} skipped; avg {:?}, max {:?}",
        t.frames,
        t.skipped,
        t.average,
        t.max
    );
    match host.fatal.take() {
        Some(e) => Err(e),
        None => Ok(()),
    }
}

/// User events of the host's event loop: requests from the platform
/// accessibility adapter, and wakes from other threads.
#[derive(Debug)]
pub enum HostEvent {
    /// An `accesskit_winit` event (initial tree request, action request,
    /// deactivation).
    Accessibility(accesskit_winit::Event),
    /// A [`Waker`](crate::Waker) was woken: run the wake hook.
    Wake,
}

impl From<accesskit_winit::Event> for HostEvent {
    fn from(e: accesskit_winit::Event) -> Self {
        HostEvent::Accessibility(e)
    }
}

struct Gfx {
    // Field order: the surface must drop before the window.
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
    gpu: GpuContext,
    window: Arc<Window>,
    accesskit: accesskit_winit::Adapter,
    report: GpuReport,
}

/// The frame HUD's state (present when [`HostOptions::frame_hud`] is set).
struct Hud {
    visible: bool,
    stats: FrameStats,
    log: Option<FrameLog>,
    dump_seconds: f64,
    dumps: u32,
    report: GpuReport,
}

/// The HUD's hotkeys.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HudKey {
    Toggle,
    Dump,
}

fn hud_key(event: &KeyEvent) -> Option<HudKey> {
    if event.state != ElementState::Pressed || event.repeat {
        return None;
    }
    match event.logical_key {
        Key::Named(NamedKey::F3) => Some(HudKey::Toggle),
        Key::Named(NamedKey::F4) => Some(HudKey::Dump),
        _ => None,
    }
}

/// The desktop host. Usually driven by [`run`]; implements winit's
/// [`ApplicationHandler`] for custom event loops.
pub struct Host<R> {
    app: App,
    renderer: R,
    window_options: WindowOptions,
    surface_options: SurfaceOptions,
    watcher: Option<ConfigWatcher>,
    translator: InputTranslator,
    pacer: Pacer,
    scheduler: FrameScheduler,
    start: Instant,
    gfx: Option<Gfx>,
    events: Vec<InputEvent>,
    ime: ImeState,
    cursor: CursorShape,
    /// How the pointer is held for the app now, and whether the window has
    /// the keyboard focus (a grab is held only then).
    grab: PointerGrab,
    focused: bool,
    clipboard: Box<dyn Clipboard>,
    last_scene: Option<Scene>,
    times: FrameTimes,
    fatal: Option<HostError>,
    proxy: Option<EventLoopProxy<HostEvent>>,
    a11y: Accessibility,
    action_hook: Option<ActionHook>,
    blink: CaretBlink,
    caret_blink: bool,
    role_cursors: bool,
    base_keymap: Keymap,
    hud: Option<Hud>,
    driver: Option<FrameDriver>,
    close_requested: Option<CloseHook>,
    on_config: Option<ConfigHook>,
    surfaces: Option<Surfaces>,
    on_wake: Option<WakeHook>,
    /// The driver finished: exit at the end of the event batch.
    quit: bool,
    /// Length of the scene before the HUD overlay was appended to it.
    overlay_from: Option<usize>,
}

impl<R> std::fmt::Debug for Host<R> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Host")
            .field("app", &self.app)
            .field("pacer", &self.pacer)
            .field("times", &self.times)
            .finish_non_exhaustive()
    }
}

fn frame_sample(
    at: Duration,
    rebuilt: bool,
    build: Duration,
    acquire: Duration,
    present: Duration,
    t: RenderTimings,
) -> FrameSample {
    let n = |v: usize| u32::try_from(v).unwrap_or(u32::MAX);
    FrameSample {
        at,
        rebuilt,
        build,
        acquire,
        paint: t.paint,
        encode: t.encode,
        submit: t.submit,
        present,
        items: n(t.items),
        instances: n(t.instances),
        draw_calls: n(t.draw_calls),
        upload_bytes: n(t.upload_bytes),
        gpu: t.gpu,
    }
}

impl Hud {
    fn new(o: HudOptions) -> Self {
        Hud {
            visible: o.visible,
            stats: FrameStats::default(),
            log: o.log_path.map(FrameLog::new),
            dump_seconds: o.dump_seconds,
            dumps: 0,
            report: GpuReport::default(),
        }
    }

    /// The HUD's lines: the last [`HUD_WINDOW`] frames and the graphics
    /// report.
    fn lines(&self) -> Vec<String> {
        let mut lines = self.stats.summary(HUD_WINDOW).hud_lines();
        lines.push(format!(
            "frames {}  empty redraws {}  swapchain reconfigures {}",
            self.stats.total_frames(),
            self.stats.skipped(),
            self.stats.reconfigures()
        ));
        lines.extend(self.report.hud_lines());
        let (hotkeys, dumps) = (crate::hud::HUD_KEY, crate::hud::DUMP_KEY);
        lines.push(match &self.log {
            Some(_) => format!(
                "{hotkeys} hide   {dumps} dump to the frame log ({} so far)",
                self.dumps
            ),
            None => format!("{hotkeys} hide   (no frame log: no state directory)"),
        });
        lines
    }
}

const DEFAULT_INTERVAL: Duration = Duration::from_micros(16_667);

/// One refresh of the display `window` is on, if the display says.
fn refresh_interval(window: &Window) -> Option<Duration> {
    window
        .current_monitor()
        .and_then(|m| m.refresh_rate_millihertz())
        .filter(|mhz| *mhz > 0)
        .map(|mhz| Duration::from_secs_f64(1000.0 / f64::from(mhz)))
}

/// Pace `scheduler` by the refresh of the display `window` is on, or learn
/// it from frames when the display does not say (Wayland).
fn follow_refresh(scheduler: &mut FrameScheduler, window: &Window) {
    match refresh_interval(window) {
        Some(interval) if interval != scheduler.interval() || scheduler.is_learning() => {
            scheduler.set_interval(interval);
        }
        Some(_) => {}
        None => scheduler.learn_interval(),
    }
}

impl<R: SceneRenderer> Host<R> {
    /// A host for `app`; the window opens when the event loop resumes.
    pub fn new(mut app: App, renderer: R, options: HostOptions) -> Self {
        app.set_key_labels(livspeil_ui_core::KeyLabels::native());
        let interval = options
            .config
            .as_ref()
            .map(|_| options.config_poll_interval);
        let base_keymap = app.keymap().clone();
        let a11y = Accessibility::new(options.window.title.clone());
        Host {
            app,
            renderer,
            window_options: options.window,
            surface_options: options.surface,
            watcher: options.config,
            translator: InputTranslator::default(),
            pacer: Pacer::new(interval),
            scheduler: FrameScheduler::new(DEFAULT_INTERVAL),
            start: Instant::now(),
            gfx: None,
            events: Vec::new(),
            ime: ImeState::OFF,
            cursor: CursorShape::Default,
            grab: PointerGrab::Free,
            focused: true,
            clipboard: Box::new(SystemClipboard::default()),
            last_scene: None,
            times: FrameTimes::default(),
            fatal: None,
            proxy: None,
            a11y,
            action_hook: options.after_accessibility_action,
            blink: CaretBlink::new(Instant::now()),
            caret_blink: options.caret_blink,
            role_cursors: options.role_cursors,
            base_keymap,
            hud: options.frame_hud.map(Hud::new),
            driver: options.driver,
            close_requested: options.close_requested,
            on_config: options.on_config,
            surfaces: options.surfaces,
            on_wake: options.on_wake,
            quit: false,
            overlay_from: None,
        }
    }

    /// The event loop proxy the accessibility adapter sends its requests
    /// through ([`run`] sets it; without one there is no adapter).
    pub fn set_proxy(&mut self, proxy: EventLoopProxy<HostEvent>) {
        if let Some(wake) = &self.on_wake {
            wake.waker.connect(proxy.clone());
        }
        self.proxy = Some(proxy);
    }

    /// The keymap that `keymap.toml` extends on hot reload (by default the
    /// app's keymap when the host was created).
    pub fn set_base_keymap(&mut self, keymap: Keymap) {
        self.base_keymap = keymap;
    }

    /// Replace the clipboard (tests, sandboxes).
    pub fn set_clipboard(&mut self, clipboard: Box<dyn Clipboard>) {
        self.clipboard = clipboard;
    }

    /// The app.
    pub fn app(&mut self) -> &mut App {
        &mut self.app
    }

    /// Frame time counters.
    #[must_use]
    pub fn frame_times(&self) -> FrameTimes {
        self.times
    }

    fn window_attributes(&self) -> WindowAttributes {
        let o = &self.window_options;
        let mut attrs = Window::default_attributes()
            .with_title(o.title.clone())
            .with_inner_size(LogicalSize::new(o.size.0, o.size.1))
            .with_resizable(o.resizable)
            .with_transparent(o.transparent)
            // Shown after the accessibility adapter is attached.
            .with_visible(false);
        if let Some((w, h)) = o.min_size {
            attrs = attrs.with_min_inner_size(LogicalSize::new(w, h));
        }
        #[cfg(target_os = "macos")]
        {
            use winit::platform::macos::WindowAttributesExtMacOS;
            attrs = match o.titlebar {
                Titlebar::Standard => attrs,
                Titlebar::FullSizeContent => attrs
                    .with_fullsize_content_view(true)
                    .with_titlebar_transparent(true),
                Titlebar::Hidden => attrs
                    .with_fullsize_content_view(true)
                    .with_titlebar_transparent(true)
                    .with_title_hidden(true),
            };
        }
        #[cfg(not(target_os = "macos"))]
        let _: Titlebar = o.titlebar;
        attrs
    }

    fn create_gfx(&mut self, event_loop: &ActiveEventLoop) -> Result<Gfx, HostError> {
        let window = Arc::new(
            event_loop
                .create_window(self.window_attributes())
                .map_err(|e| HostError::Window(e.to_string()))?,
        );
        let proxy = self
            .proxy
            .clone()
            .ok_or(HostError::EventLoop("no event loop proxy".to_owned()))?;
        let accesskit = accesskit_winit::Adapter::with_event_loop_proxy(event_loop, &window, proxy);
        window.set_visible(true);
        let mut descriptor = wgpu::InstanceDescriptor::new_with_display_handle_from_env(Box::new(
            event_loop.owned_display_handle(),
        ));
        // Validation costs milliseconds per frame, so even debug builds only
        // turn it on when asked (`WGPU_VALIDATION=1`, `WGPU_DEBUG=1`).
        descriptor.flags = wgpu::InstanceFlags::empty().with_env();
        let instance = wgpu::Instance::new(descriptor);
        let surface = instance
            .create_surface(window.clone())
            .map_err(|e| HostError::Surface(e.to_string()))?;
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::default(),
            force_fallback_adapter: false,
            compatible_surface: Some(&surface),
            ..Default::default()
        }))
        .map_err(|e| HostError::NoAdapter(e.to_string()))?;
        let adapter_info = adapter.get_info();
        let needs = self
            .surfaces
            .as_ref()
            .map_or_else(DeviceNeeds::default, |s| s.0.needs());
        let (required_features, required_limits) =
            device_request(adapter.features(), &adapter.limits(), &needs);
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("livspeil-ui-host-winit"),
            required_features,
            required_limits,
            ..Default::default()
        }))
        .map_err(|e| HostError::Device(e.to_string()))?;
        log::info!(
            "adapter: {} ({:?})",
            adapter_info.name,
            adapter_info.backend
        );
        let size = window.inner_size();
        let caps = surface.get_capabilities(&adapter);
        log::info!(
            "surface: formats {:?}, usages {:?}, present modes {:?}",
            caps.formats,
            caps.usages,
            caps.present_modes
        );
        let config = surface_config(
            &caps,
            (size.width, size.height),
            self.surface_options,
            self.window_options.transparent,
        )?;
        if config.present_mode != self.surface_options.present_mode
            && !matches!(
                self.surface_options.present_mode,
                wgpu::PresentMode::AutoVsync | wgpu::PresentMode::AutoNoVsync
            )
        {
            log::warn!(
                "present mode {:?} is not supported here (supported: {:?}); using {:?}",
                self.surface_options.present_mode,
                caps.present_modes,
                config.present_mode
            );
        }
        let report = GpuReport {
            backend: format!("{:?}", adapter_info.backend),
            adapter: adapter_info.name.clone(),
            device_type: format!("{:?}", adapter_info.device_type),
            driver: adapter_info.driver.clone(),
            driver_info: adapter_info.driver_info.clone(),
            present_mode_requested: format!("{:?}", self.surface_options.present_mode),
            present_mode: format!("{:?}", config.present_mode),
            present_modes_supported: caps
                .present_modes
                .iter()
                .map(|m| format!("{m:?}"))
                .collect(),
            format: format!("{:?}", config.format),
            alpha_mode: format!("{:?}", config.alpha_mode),
            frame_latency: config.desired_maximum_frame_latency,
            scale_factor: window.scale_factor(),
            refresh_mhz: window
                .current_monitor()
                .and_then(|m| m.refresh_rate_millihertz()),
            size_px: (config.width, config.height),
            debug_build: cfg!(debug_assertions),
        };
        if report.is_software() {
            log::warn!(
                "software rendering on {}: no usable GPU driver; frames will be slow",
                report.adapter
            );
        }
        log::info!("surface: {}", report.lines().join("; "));
        if size.width > 0 && size.height > 0 {
            surface.configure(&device, &config);
        }
        if let Some(source) = &mut self.surfaces {
            source.0.attach(&SurfaceGpu {
                instance: &instance,
                adapter: &adapter,
                device: &device,
                queue: &queue,
            });
        }
        Ok(Gfx {
            surface,
            config,
            gpu: GpuContext {
                device,
                queue,
                adapter_info,
            },
            window,
            accesskit,
            report,
        })
    }

    fn resize(&mut self, size: PhysicalSize<u32>) {
        self.pacer.set_size(size.width, size.height);
        self.app.set_viewport(self.translator.size_to_logical(size));
        let Some(gfx) = &mut self.gfx else {
            return;
        };
        if size.width == 0 || size.height == 0 {
            return;
        }
        gfx.config.width = size.width;
        gfx.config.height = size.height;
        gfx.surface.configure(&gfx.gpu.device, &gfx.config);
        if let Some(hud) = &mut self.hud {
            hud.report.size_px = (size.width, size.height);
            hud.report.scale_factor = self.translator.scale();
        }
        // Draw at the new size right away (live resize).
        if self.pacer.want_redraw(true) {
            gfx.window.request_redraw();
        }
    }

    fn reconfigure(&mut self) {
        if let Some(hud) = &mut self.hud {
            hud.stats.reconfigured();
        }
        if let Some(gfx) = &mut self.gfx {
            let size = gfx.window.inner_size();
            if size.width > 0 && size.height > 0 {
                gfx.config.width = size.width;
                gfx.config.height = size.height;
                gfx.surface.configure(&gfx.gpu.device, &gfx.config);
            }
            // Re-render the last scene into the new swapchain.
            gfx.window.request_redraw();
        }
    }

    fn now(&self) -> Duration {
        self.start.elapsed()
    }

    fn redraw(&mut self) {
        self.redraw_frame();
        // Take the HUD overlay off the stored scene again.
        if let Some(n) = self.overlay_from.take()
            && let Some(scene) = &mut self.last_scene
        {
            scene.commands.truncate(n);
        }
    }

    /// Append what is drawn over the app's scene (the software rendering
    /// warning, then the HUD) to the scene about to be rendered (`redraw`
    /// removes it again).
    fn add_overlays(&mut self) {
        let mut cmds = Vec::new();
        let (viewport, theme) = (self.app.viewport(), self.app.theme());
        if let Some(gfx) = &self.gfx
            && gfx.report.is_software()
        {
            let message = format!(
                "Software rendering: no GPU driver in use ({})",
                gfx.report.adapter
            );
            cmds.extend(banner_commands(&message, viewport, theme));
        }
        if let Some(hud) = &self.hud
            && hud.visible
        {
            cmds.extend(hud_commands(&hud.lines(), viewport, theme));
        }
        if !cmds.is_empty()
            && let Some(scene) = &mut self.last_scene
        {
            self.overlay_from = Some(scene.commands.len());
            scene.commands.extend(cmds);
        }
    }

    /// GPU timing costs two extra submits, so it runs only while someone is
    /// measuring: the HUD is up or a driver is installed.
    fn measuring(&self) -> bool {
        self.driver.is_some() || self.hud.as_ref().is_some_and(|h| h.visible)
    }

    fn skip_frame(&mut self) {
        self.times.skip();
        if let Some(hud) = &mut self.hud {
            hud.stats.skip();
        }
    }

    fn redraw_frame(&mut self) {
        let started = Instant::now();
        if !self.pacer.redraw_started() || self.gfx.is_none() {
            self.skip_frame();
            return;
        }
        if let Some(driver) = &mut self.driver
            && !driver.step(&mut self.app, self.start.elapsed())
        {
            self.driver = None;
            self.quit = true;
        }
        let mut needs_next = false;
        let mut build = Duration::ZERO;
        let mut rebuilt = false;
        if self.scheduler.should_draw(&self.app) {
            let dt = self.scheduler.begin(self.now());
            let frame = self.app.draw_frame(dt);
            build = started.elapsed();
            rebuilt = true;
            self.scheduler.end(frame.needs_next_frame);
            needs_next = frame.needs_next_frame;
            self.last_scene = Some(frame.scene);
            self.after_frame();
        }
        // A system redraw (expose) with nothing new re-renders the last scene.
        if self.last_scene.is_none() {
            self.skip_frame();
            return;
        }
        self.add_overlays();
        let measuring = self.measuring();
        let Some(scene) = &self.last_scene else {
            return;
        };
        let blinked;
        let scene = match self.blink.hidden_element() {
            Some(caret) => {
                blinked = scene_without(scene, caret);
                &blinked
            }
            None => scene,
        };
        let Some(gfx) = &self.gfx else {
            return;
        };
        let acquire_started = Instant::now();
        let (texture, suboptimal) = match gfx.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(t) => (t, false),
            wgpu::CurrentSurfaceTexture::Suboptimal(t) => (t, true),
            wgpu::CurrentSurfaceTexture::Timeout
            | wgpu::CurrentSurfaceTexture::Occluded
            | wgpu::CurrentSurfaceTexture::Validation => {
                self.skip_frame();
                self.request_next(needs_next);
                return;
            }
            wgpu::CurrentSurfaceTexture::Outdated | wgpu::CurrentSurfaceTexture::Lost => {
                self.skip_frame();
                self.reconfigure();
                return;
            }
        };
        let acquire = acquire_started.elapsed();
        let view = texture
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        #[allow(clippy::cast_possible_truncation)]
        let target = RenderTarget {
            texture: &texture.texture,
            view: &view,
            format: gfx.config.format,
            usage: gfx.config.usage,
            size_px: (gfx.config.width, gfx.config.height),
            scale: self.translator.scale() as f32,
        };
        self.renderer.set_gpu_timing(measuring);
        if let Some(surfaces) = &mut self.surfaces {
            surfaces.0.begin_frame();
            surfaces.0.maintain();
        }
        {
            let (app, surfaces) = (&mut self.app, &mut self.surfaces);
            let mut pictures = |request| surfaces.as_mut()?.0.picture(app, request);
            if let Err(e) =
                self.renderer
                    .render_with_surfaces(&gfx.gpu, &target, scene, &mut pictures)
            {
                log::error!("{e}");
            }
        }
        if let Some(surfaces) = &mut self.surfaces {
            surfaces.0.end_frame();
        }
        let timings = self.renderer.take_timings();
        let present_started = Instant::now();
        gfx.window.pre_present_notify();
        gfx.gpu.queue.present(texture);
        if let Some(surfaces) = &mut self.surfaces {
            surfaces.0.presented(scene);
        }
        let present = present_started.elapsed();
        self.times.record(started.elapsed());
        if let Some(hud) = &mut self.hud {
            hud.stats.record(frame_sample(
                self.start.elapsed(),
                rebuilt,
                build,
                acquire,
                present,
                timings,
            ));
        }
        if suboptimal {
            self.reconfigure();
        }
        // A surface source may have asked for another.
        self.request_next(needs_next || self.app.needs_frame());
    }

    fn hud_action(&mut self, key: HudKey) {
        match key {
            HudKey::Toggle => {
                if let Some(hud) = &mut self.hud {
                    hud.visible = !hud.visible;
                }
                // Draw (or stop drawing) the overlay now, whether or not
                // anything else changed.
                self.app.request_frame();
                self.request_redraw();
            }
            HudKey::Dump => {
                if let Some(hud) = &mut self.hud {
                    hud.dumps += 1;
                }
                let label = format!("dump {}", self.hud.as_ref().map_or(0, |h| h.dumps));
                self.write_frame_log(&label);
                self.app.request_frame();
                self.request_redraw();
            }
        }
    }

    /// Append a summary, the graphics report and the per-frame CSV of the
    /// last seconds to the frame log (if there is one), and publish the
    /// summary through the host logger.
    pub fn write_frame_log(&mut self, label: &str) {
        let Some(hud) = &self.hud else {
            return;
        };
        let text = dump_text(label, &hud.report, &hud.stats, hud.dump_seconds);
        let summary = hud.stats.summary_all().lines().join("\n  ");
        log::info!("livspeil frame stats ({label}):\n  {summary}");
        if let Some(log) = &hud.log {
            match log.append(&text) {
                Ok(()) => log::info!("livspeil frame log: {}", log.path().display()),
                Err(e) => log::warn!("frame log {}: {e}", log.path().display()),
            }
        }
    }

    /// Start the frame log: replace the file with the graphics report.
    fn start_frame_log(&mut self) {
        let (Some(gfx), Some(hud)) = (&self.gfx, &mut self.hud) else {
            return;
        };
        hud.report = gfx.report.clone();
        let Some(log) = &hud.log else {
            return;
        };
        let unix = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let mut text = format!("livspeil frame log, started at unix time {unix}\n");
        for l in hud.report.lines() {
            text.push_str(&l);
            text.push('\n');
        }
        if let Err(e) = log.start(&text) {
            log::warn!("frame log {}: {e}", log.path().display());
        }
    }

    /// After a frame: send accessibility changes, follow the caret.
    fn after_frame(&mut self) {
        let scale = self.translator.scale();
        if let Some(update) = self.a11y.update(&self.app, scale)
            && let Some(gfx) = &mut self.gfx
        {
            gfx.accesskit.update_if_active(|| update);
        }
        self.follow_caret();
    }

    fn follow_caret(&mut self) {
        if !self.caret_blink {
            return;
        }
        let caret = text_focus(&self.app).and_then(|t| {
            let id = t.caret?;
            Some((id, self.app.visual_bounds(id)?))
        });
        if self.blink.set_caret(Instant::now(), caret) {
            self.request_redraw();
        }
    }

    /// Follow the refresh rate of the display the window is on.
    fn update_refresh_rate(&mut self) {
        if let Some(gfx) = &self.gfx {
            follow_refresh(&mut self.scheduler, &gfx.window);
        }
    }

    fn request_redraw(&mut self) {
        if self.pacer.want_redraw(true)
            && let Some(gfx) = &self.gfx
        {
            gfx.window.request_redraw();
        }
    }

    fn accessibility_event(&mut self, event: accesskit_winit::WindowEvent) {
        let scale = self.translator.scale();
        match event {
            accesskit_winit::WindowEvent::InitialTreeRequested => {
                let update = self.a11y.initial_tree(&self.app, scale);
                if let Some(gfx) = &mut self.gfx {
                    gfx.accesskit.update_if_active(|| update);
                }
            }
            accesskit_winit::WindowEvent::ActionRequested(request) => {
                match Accessibility::handle_action(&mut self.app, request) {
                    Ok(_) => {}
                    Err(e) => log::warn!("accessibility: {e}"),
                }
                if let Some(hook) = &mut self.action_hook {
                    (hook.0)(&mut self.app);
                }
                self.apply_window_requests();
                self.blink.activity(Instant::now());
            }
            accesskit_winit::WindowEvent::AccessibilityDeactivated => self.a11y.deactivate(),
        }
    }

    fn request_next(&mut self, needs_next: bool) {
        if self.pacer.frame_done(needs_next)
            && let Some(gfx) = &self.gfx
        {
            gfx.window.request_redraw();
        }
    }

    fn dispatch_events(&mut self) {
        if self.events.is_empty() {
            return;
        }
        let mut moved = false;
        let mut pointer = false;
        let mut activity = false;
        for e in self.events.drain(..) {
            match &e {
                InputEvent::Pointer(p) => {
                    pointer = true;
                    moved |= p.kind == livspeil_ui_core::PointerKind::Move;
                    activity |= p.kind != livspeil_ui_core::PointerKind::Move;
                }
                InputEvent::PointerLeft => pointer = true,
                _ => activity = true,
            }
            self.app.dispatch(e);
        }
        if activity {
            self.blink.activity(Instant::now());
        }
        self.apply_window_requests();
        if pointer {
            let requested = self.app.take_cursor_request();
            let shape = match requested {
                Some(s) => Some(s),
                // Keep the shape during a press or drag.
                None if moved && self.translator.buttons_held() => None,
                None if moved => Some(match self.translator.pointer_position() {
                    Some(p) if self.role_cursors => role_cursor(&self.app, p),
                    _ => CursorShape::Default,
                }),
                None => None,
            };
            if let Some(shape) = shape {
                self.set_cursor(shape);
            }
        }
    }

    /// Apply the app's window title and requests (a custom titlebar's drag
    /// region: move, zoom, minimize). Called right after dispatching input, while
    /// the press that asked for a move is still the current event, as
    /// Wayland and X11 require for `drag_window`.
    fn apply_window_requests(&mut self) {
        let requests = self.app.take_window_requests();
        let Some(gfx) = &self.gfx else {
            return;
        };
        if let Some(title) = self.app.take_window_title() {
            gfx.window.set_title(&title);
        }
        let mut dragged = false;
        for r in requests {
            match window_action(r, gfx.window.is_maximized()) {
                WindowAction::Drag => match gfx.window.drag_window() {
                    Ok(()) => dragged = true,
                    Err(e) => log::warn!("window drag: {e}"),
                },
                WindowAction::SetMaximized(on) => gfx.window.set_maximized(on),
                WindowAction::Minimize => gfx.window.set_minimized(true),
                WindowAction::Close => self.quit = true,
            }
        }
        if dragged {
            // The window manager owns the pointer until the move ends and
            // usually swallows the release: release the buttons now.
            let mut release = Vec::new();
            self.translator.release_buttons(self.now(), &mut release);
            for e in release {
                self.app.dispatch(e);
            }
        }
    }

    fn set_cursor(&mut self, shape: CursorShape) {
        if shape == self.cursor {
            return;
        }
        self.cursor = shape;
        if let Some(gfx) = &self.gfx {
            // A locked pointer stays hidden whatever shape is asked for.
            let hidden = grab_hides_cursor(self.grab);
            match cursor_icon(shape) {
                Some(icon) => {
                    gfx.window.set_cursor_visible(!hidden);
                    gfx.window.set_cursor(icon);
                }
                None => gfx.window.set_cursor_visible(false),
            }
        }
    }

    /// Hold the pointer as the app asks ([`App::pointer_grab`]), while the
    /// window has the focus; a request without it waits. A mode the
    /// platform lacks falls back to the other ([`grab_modes`]).
    fn sync_grab(&mut self) {
        let want = if self.focused {
            self.app.pointer_grab()
        } else {
            PointerGrab::Free
        };
        if want == self.grab {
            return;
        }
        let Some(gfx) = &self.gfx else {
            return;
        };
        let window = &gfx.window;
        if want == PointerGrab::Free {
            if let Err(e) = window.set_cursor_grab(CursorGrabMode::None) {
                log::warn!("pointer grab: {e}");
            }
        } else {
            let held = grab_modes(want).iter().any(|&mode| {
                window
                    .set_cursor_grab(mode)
                    .inspect_err(|e| log::debug!("pointer grab {mode:?}: {e}"))
                    .is_ok()
            });
            if !held {
                log::warn!("pointer grab: the platform cannot hold the pointer");
            }
        }
        window.set_cursor_visible(!grab_hides_cursor(want) && cursor_icon(self.cursor).is_some());
        self.grab = want;
        self.translator.set_grabbed(want != PointerGrab::Free);
    }

    fn sync_ime(&mut self) {
        let want = match text_focus(&self.app) {
            Some(t) => ImeState {
                allowed: true,
                area: Some(t.area),
            },
            None => ImeState::OFF,
        };
        if want == self.ime {
            return;
        }
        let Some(gfx) = &self.gfx else {
            return;
        };
        if want.allowed != self.ime.allowed {
            gfx.window.set_ime_allowed(want.allowed);
        }
        if let Some(r) = want.area
            && want.area != self.ime.area
        {
            gfx.window.set_ime_cursor_area(
                LogicalPosition::new(f64::from(r.x), f64::from(r.y)),
                LogicalSize::new(f64::from(r.width.max(1.0)), f64::from(r.height.max(1.0))),
            );
        }
        self.ime = want;
    }

    fn poll_config(&mut self) {
        if !self.pacer.config_due(Instant::now()) {
            return;
        }
        let Some(watcher) = &mut self.watcher else {
            return;
        };
        for event in watcher.poll_now() {
            if let Some(hook) = &mut self.on_config {
                (hook.0)(&mut self.app, &event);
            }
            if let Err(e) = apply_config_event(&mut self.app, &self.base_keymap, event) {
                log::warn!("config: {e}");
            }
        }
    }
}

impl<R: SceneRenderer> ApplicationHandler<HostEvent> for Host<R> {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.gfx.is_some() {
            return;
        }
        match self.create_gfx(event_loop) {
            Ok(gfx) => {
                let window = gfx.window.clone();
                follow_refresh(&mut self.scheduler, &window);
                self.translator = InputTranslator::new(window.scale_factor());
                #[allow(clippy::cast_possible_truncation)]
                self.app.set_scale_factor(window.scale_factor() as f32);
                self.gfx = Some(gfx);
                self.start_frame_log();
                self.resize(window.inner_size());
                window.set_ime_allowed(false);
                self.poll_config();
                if self.pacer.want_redraw(true) {
                    window.request_redraw();
                }
            }
            Err(e) => {
                log::error!("{e}");
                self.fatal = Some(e);
                event_loop.exit();
            }
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        if let Some(gfx) = &mut self.gfx {
            gfx.accesskit.process_event(&gfx.window, &event);
        }
        let now = self.now();
        let out = &mut self.events;
        let t = &mut self.translator;
        match event {
            WindowEvent::CloseRequested => {
                let close = match &mut self.close_requested {
                    Some(hook) => (hook.0)(&mut self.app),
                    None => true,
                };
                if close {
                    event_loop.exit();
                } else {
                    // The app has something to show first.
                    self.request_redraw();
                }
            }
            WindowEvent::Resized(size) => self.resize(size),
            WindowEvent::ScaleFactorChanged { scale_factor, .. } => {
                t.set_scale(scale_factor);
                #[allow(clippy::cast_possible_truncation)]
                self.app.set_scale_factor(scale_factor as f32);
                self.update_refresh_rate();
                // A Resized event with the new physical size follows; force
                // a full repaint for the new pixel density meanwhile.
                self.app.request_frame();
            }
            // The window may now be on another display.
            WindowEvent::Moved(_) => self.update_refresh_rate(),
            WindowEvent::Occluded(occluded) => self.pacer.set_occluded(occluded),
            WindowEvent::Focused(focused) => {
                self.focused = focused;
                t.focused(focused, now, out);
            }
            WindowEvent::ModifiersChanged(m) => t.modifiers_changed(m.state()),
            WindowEvent::CursorMoved { position, .. } => t.cursor_moved(position, now, out),
            WindowEvent::CursorLeft { .. } => t.cursor_left(out),
            WindowEvent::MouseInput { state, button, .. } => t.mouse_input(state, button, now, out),
            WindowEvent::MouseWheel { delta, phase, .. } => {
                t.mouse_wheel(delta, phase, now, out);
            }
            WindowEvent::KeyboardInput {
                event,
                is_synthetic: false,
                ..
            } => match self.hud.as_ref().and(hud_key(&event)) {
                // F3 and F4 belong to the frame HUD when it is enabled.
                Some(key) => self.hud_action(key),
                None => t.keyboard(&KeyInput::from(&event), out),
            },
            WindowEvent::Ime(ime) => t.ime(ime, out),
            WindowEvent::RedrawRequested => self.redraw(),
            _ => {}
        }
        self.dispatch_events();
    }

    fn device_event(&mut self, _event_loop: &ActiveEventLoop, _id: DeviceId, event: DeviceEvent) {
        if let DeviceEvent::MouseMotion { delta } = event {
            let now = self.now();
            self.translator.raw_motion(delta, now, &mut self.events);
            self.dispatch_events();
        }
    }

    fn user_event(&mut self, _event_loop: &ActiveEventLoop, event: HostEvent) {
        match event {
            HostEvent::Accessibility(e) => self.accessibility_event(e.window_event),
            HostEvent::Wake => {
                if let Some(wake) = &mut self.on_wake {
                    wake.run(&mut self.app);
                }
            }
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        self.poll_config();
        self.app.run_timers(Instant::now());
        if self.blink.poll(Instant::now()) {
            self.request_redraw();
        }
        if let Some(text) = service_clipboard(&mut self.app, self.clipboard.as_mut()) {
            self.app.dispatch(InputEvent::Text(text));
        }
        self.sync_ime();
        self.sync_grab();
        if self.quit {
            event_loop.exit();
            return;
        }
        if self.driver.is_some() {
            self.app.request_frame();
        }
        if self
            .pacer
            .want_redraw(self.scheduler.should_draw(&self.app))
            && let Some(gfx) = &self.gfx
        {
            gfx.window.request_redraw();
        }
        let pacer = match self.pacer.wake() {
            Wake::Never => None,
            Wake::At(t) => Some(t),
        };
        let wake = [pacer, self.blink.deadline(), self.app.next_timer()];
        let wake = wake.into_iter().flatten().min();
        event_loop.set_control_flow(match wake {
            None => ControlFlow::Wait,
            Some(t) => ControlFlow::WaitUntil(t),
        });
    }
}
