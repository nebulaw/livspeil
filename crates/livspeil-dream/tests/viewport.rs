// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The window's whole drawing path on a real GPU, without a window: the app,
//! its scene source, the engine and the UI renderer. Skipped (with a
//! message) on CI and where there is no hardware adapter. The picture is
//! saved to `target/shots/dream-viewport.png`.

use std::path::PathBuf;
use std::sync::{Mutex, PoisonError};

use livspeil_dream::app::{Mounted, mount};
use livspeil_dream::scene_view::SceneSource;
use livspeil_dream::session::Session;
use livspeil_ui_core::{App, TestHost};
use livspeil_ui_host_winit::{
    PaintRenderer, RenderTarget, SceneRenderer, SurfaceGpu, SurfaceSource,
};
use livspeil_ui_layout::Size;
use livspeil_ui_paint::{FontSystem as PaintFonts, PaintBridge};
use livspeil_ui_render::{GpuContext, RgbaImage};
use livspeil_ui_text::FontSystem;
use livspeil_ui_widgets::Env;

const WIDTH: u32 = 1280;
const HEIGHT: u32 = 720;

/// One device at a time.
static GPU: Mutex<()> = Mutex::new(());

struct Window {
    host: TestHost,
    renderer: PaintRenderer,
    mounted: Mounted,
    source: SceneSource,
    gpu: GpuContext,
    target: wgpu::Texture,
}

/// The app over the lit room with a device of `limits` (`None`: those its
/// source needs), or `None` without real hardware.
fn window(limits: Option<wgpu::Limits>) -> Option<Window> {
    if std::env::var_os("CI").is_some() {
        eprintln!("SKIPPING GPU test on CI");
        return None;
    }
    let instance =
        wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle_from_env());
    let adapter = pollster::block_on(instance.request_adapter(&Default::default())).ok()?;
    let info = adapter.get_info();
    if info.device_type == wgpu::DeviceType::Cpu {
        eprintln!("SKIPPING GPU test: software adapter");
        return None;
    }

    let mut app = App::new();
    let renderer = PaintRenderer::for_theme(PaintBridge::new(PaintFonts::test()), app.theme());
    renderer.install_measurer(&mut app);
    let env = Env::new(&mut app, FontSystem::test());
    let room = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples/lit-room.room");
    let session = Session::open(&room).unwrap();
    let rooms = std::env::temp_dir().join(format!("dream-viewport-{}", std::process::id()));
    let mounted = mount(&mut app, &env, session, rooms);
    let mut source = mounted.surfaces();

    // The device the host would make for this source.
    let limits = limits.or_else(|| source.needs().limits)?;
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        required_limits: limits,
        ..Default::default()
    }))
    .ok()?;
    source.attach(&SurfaceGpu {
        instance: &instance,
        adapter: &adapter,
        device: &device,
        queue: &queue,
    });
    let target = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("window"),
        size: wgpu::Extent3d {
            width: WIDTH,
            height: HEIGHT,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let mut host = TestHost::new(app, Size::new(WIDTH as f32, HEIGHT as f32));
    host.run_until_idle(200);
    Some(Window {
        host,
        renderer,
        mounted,
        source,
        gpu: GpuContext {
            device,
            queue,
            adapter_info: info,
        },
        target,
    })
}

impl Window {
    /// Draw as the host does, while the app asks for frames. Returns how
    /// many that took.
    fn draw_until_rest(&mut self) -> u32 {
        let view = self.target.create_view(&Default::default());
        let mut frames = 0;
        self.host.app.request_frame();
        while self.host.app.needs_frame() {
            self.host.step();
            let scene = self.host.scene().expect("a frame").clone();
            let (host, source) = (&mut self.host, &mut self.source);
            self.renderer
                .render_with_surfaces(
                    &self.gpu,
                    &RenderTarget {
                        texture: &self.target,
                        view: &view,
                        format: wgpu::TextureFormat::Rgba8Unorm,
                        usage: self.target.usage(),
                        size_px: (WIDTH, HEIGHT),
                        scale: 1.0,
                    },
                    &scene,
                    &mut |request| source.picture(&mut host.app, request),
                )
                .unwrap();
            frames += 1;
            assert!(frames < 2000, "never rested");
        }
        frames
    }

    fn image(&self) -> RgbaImage {
        self.gpu.read_texture(&self.target, WIDTH, HEIGHT).unwrap()
    }
}

#[test]
fn the_window_shows_the_room_and_rests_when_nothing_changes() {
    let _one = GPU.lock().unwrap_or_else(PoisonError::into_inner);
    let Some(mut w) = window(None) else {
        return;
    };
    eprintln!("at rest after {} frames", w.draw_until_rest());
    let image = w.image();
    livspeil_ui_shot::write_png(
        &livspeil_ui_shot::shots_dir().join("dream-viewport.png"),
        &image,
    )
    .unwrap();
    assert_eq!(w.mounted.view3d.read(&w.host.app).problem(), None);
    // The morning sky of the room, above the floor in the scene view.
    let [r, g, b, _] = image.pixel(350, 130).unwrap();
    assert!(r > g && g > b.saturating_sub(10) && r > 60, "{r} {g} {b}");

    // A step later the sun has moved: another picture, then rest again.
    w.mounted.editor.update(&mut w.host.app, |e, cx| {
        e.change(|s| (0..30).for_each(|_| s.step()));
        cx.notify();
    });
    w.draw_until_rest();
    assert_ne!(w.image().data, image.data);
}

#[test]
fn a_device_that_cannot_draw_it_says_so_where_the_picture_would_be() {
    let _one = GPU.lock().unwrap_or_else(PoisonError::into_inner);
    let Some(mut w) = window(Some(wgpu::Limits::downlevel_defaults())) else {
        return;
    };
    w.draw_until_rest();
    let problem = w
        .mounted
        .view3d
        .read(&w.host.app)
        .problem()
        .map(str::to_owned);
    assert!(
        problem
            .as_deref()
            .is_some_and(|p| p.contains("cannot draw 3D")),
        "{problem:?}"
    );
    assert!(w.host.app.find("scene-notice").is_some());
}
