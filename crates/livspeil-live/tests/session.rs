// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later
#![cfg(target_os = "linux")]

//! Live's side of the session's screen (desk test plan, section T), on
//! this machine's GPU, headless: GBM buffers made as the Floor makes
//! scanout buffers, lent as a `Screen`, drawn into by Live's renderer,
//! presented only once the GPU is done, and taken back as the Floor's
//! messages say. No DRM master, no modeset: the Floor's side is played by
//! the test. Skipped (said) without a Vulkan device that imports
//! DMA-BUFs, a render node GBM opens, or a target layout GBM makes.

use std::fs::OpenOptions;
use std::sync::mpsc;
use std::time::Duration;

use livspeil_floor::server::DmabufPlane;
use livspeil_floor::session::{Frame, FromSession, Screen, ToSession};
use livspeil_gpu_interop::{Dmabuf, dev_minor, dmabuf_support, import};
use livspeil_live::session::{SessionScreen, Shown, targets};
use livspeil_ui_core::Scene;
use livspeil_ui_host_winit::{PaintRenderer, SceneRenderer, wgpu};
use livspeil_ui_paint::{FontSystem as PaintFonts, PaintBridge};
use livspeil_ui_render::{Color, GpuContext};

const W: u32 = 64;
const H: u32 = 32;

struct Fx {
    adapter: wgpu::Adapter,
    device: wgpu::Device,
    queue: wgpu::Queue,
    gbm: gbm::Device<std::fs::File>,
    /// The buffers, as the Floor keeps them.
    bos: Vec<gbm::BufferObject<()>>,
    format: u32,
    modifier: u64,
}

impl Fx {
    fn new() -> Option<Fx> {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends: wgpu::Backends::VULKAN,
            ..wgpu::InstanceDescriptor::new_without_display_handle()
        });
        let Ok(adapter) =
            pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::HighPerformance,
                force_fallback_adapter: false,
                compatible_surface: None,
                apply_limit_buckets: false,
            }))
        else {
            eprintln!("SKIPPING: no Vulkan adapter");
            return None;
        };
        let feature = wgpu::Features::VULKAN_EXTERNAL_MEMORY_DMA_BUF;
        if !adapter.features().contains(feature) {
            eprintln!(
                "SKIPPING: {} cannot import DMA-BUFs",
                adapter.get_info().name
            );
            return None;
        }
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            required_features: feature,
            ..wgpu::DeviceDescriptor::default()
        }))
        .ok()?;
        let support = dmabuf_support(&adapter, &device)?;
        let dev = support.render_node;
        let minor = dev_minor(dev);
        let Ok(node) = OpenOptions::new()
            .read(true)
            .write(true)
            .open(format!("/dev/dri/renderD{minor}"))
        else {
            eprintln!("SKIPPING: the render node cannot be opened");
            return None;
        };
        let Ok(gbm) = gbm::Device::new(node) else {
            eprintln!("SKIPPING: GBM cannot use the render node");
            return None;
        };
        // XRGB8888, the format the Floor tries first, with the layouts
        // Live can both draw into and read back (the test reads).
        let xrgb = livspeil_gpu_interop::XRGB8888;
        let modifiers: Vec<u64> = support
            .targets
            .iter()
            .filter(|l| l.format == xrgb)
            .map(|l| l.modifier)
            .filter(|m| {
                support
                    .layouts
                    .iter()
                    .any(|l| l.format == xrgb && l.modifier == *m)
            })
            .collect();
        if modifiers.is_empty() {
            eprintln!("SKIPPING: no XRGB8888 target layout");
            return None;
        }
        let mut bos = Vec::new();
        for _ in 0..3 {
            let made = gbm
                .create_buffer_object_with_modifiers2::<()>(
                    W,
                    H,
                    gbm::Format::Xrgb8888,
                    modifiers.iter().map(|m| gbm::Modifier::from(*m)),
                    gbm::BufferObjectFlags::SCANOUT | gbm::BufferObjectFlags::RENDERING,
                )
                .or_else(|_| {
                    gbm.create_buffer_object_with_modifiers2::<()>(
                        W,
                        H,
                        gbm::Format::Xrgb8888,
                        modifiers.iter().map(|m| gbm::Modifier::from(*m)),
                        gbm::BufferObjectFlags::RENDERING,
                    )
                });
            let Ok(bo) = made else {
                eprintln!("SKIPPING: GBM makes no XRGB8888 buffer of a target layout");
                return None;
            };
            bos.push(bo);
        }
        let modifier = u64::from(bos[0].modifier());
        eprintln!("{}: modifier {modifier:#018x}", adapter.get_info().name);
        Some(Fx {
            adapter,
            device,
            queue,
            gbm,
            bos,
            format: xrgb,
            modifier,
        })
    }

    fn plane(&self, i: usize) -> DmabufPlane {
        let bo = &self.bos[i];
        DmabufPlane {
            fd: bo.fd().expect("fd"),
            format: self.format,
            modifier: self.modifier,
            offset: bo.offset(0),
            stride: bo.stride(),
        }
    }

    /// The screen the Floor would lend: number 7, 165 Hz.
    fn screen(&self) -> Screen {
        Screen {
            epoch: 0,
            serial: 7,
            connector: "DP-1".into(),
            size: (W, H),
            size_mm: None,
            cursor: None,
            refresh_mhz: 165_000,
            format: self.format,
            modifier: self.modifier,
            buffers: (0..self.bos.len()).map(|i| self.plane(i)).collect(),
        }
    }

    /// Buffer `i`'s pixel (`x`, `y`), read through a second import.
    fn pixel(&self, i: usize, x: u32, y: u32) -> [u8; 4] {
        let plane = self.plane(i);
        let seen = import(
            &self.device,
            Dmabuf {
                fd: plane.fd,
                format: livspeil_gpu_interop::ARGB8888,
                modifier: plane.modifier,
                width: W,
                height: H,
                offset: plane.offset,
                stride: plane.stride,
            },
        )
        .expect("sampled import");
        let row = W * 4;
        let buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("read back"),
            size: u64::from(row * H),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        encoder.copy_texture_to_buffer(
            seen.texture.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(row),
                    rows_per_image: Some(H),
                },
            },
            seen.texture.size(),
        );
        self.queue.submit([encoder.finish()]);
        let slice = buffer.slice(..);
        slice.map_async(wgpu::MapMode::Read, |r| r.expect("map"));
        self.wait();
        let bytes = slice.get_mapped_range().expect("mapped");
        let at = ((y * W + x) * 4) as usize;
        [bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]]
    }

    fn wait(&self) {
        self.device
            .poll(wgpu::PollType::wait_indefinitely())
            .expect("poll");
    }
}

/// A clear of all of `target` to `rgb` (0 to 1), as a renderer would.
fn clear(device: &wgpu::Device, queue: &wgpu::Queue, view: &wgpu::TextureView, rgb: [f64; 3]) {
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    drop(encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("frame"),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Clear(wgpu::Color {
                    r: rgb[0],
                    g: rgb[1],
                    b: rgb[2],
                    a: 1.0,
                }),
                store: wgpu::StoreOp::Store,
            },
        })],
        depth_stencil_attachment: None,
        timestamp_writes: None,
        occlusion_query_set: None,
        multiview_mask: None,
    }));
    queue.submit([encoder.finish()]);
}

#[test]
fn t20_live_says_what_it_draws_into() {
    let Some(fx) = Fx::new() else {
        return;
    };
    let Some(ToSession::Targets {
        render_node,
        layouts,
    }) = targets(&fx.adapter, &fx.device)
    else {
        panic!("a device that imports DMA-BUFs has targets");
    };
    let _ = &fx.gbm;
    // Render nodes have minors from 128.
    let minor = dev_minor(render_node);
    assert!(minor >= 128, "a render node, got minor {minor}");
    assert!(
        layouts
            .iter()
            .any(|layout| { layout.format == fx.format && layout.modifier == fx.modifier })
    );
}

#[test]
fn t21_a_frame_is_presented_only_once_the_gpu_is_done() {
    let Some(fx) = Fx::new() else {
        return;
    };
    let (tx, rx) = mpsc::channel();
    let mut screen = SessionScreen::new(&fx.device, fx.screen(), move |m| {
        let _ = tx.send(m);
    })
    .expect("the buffers import as targets");
    assert_eq!(screen.size(), (W, H));
    assert_eq!(screen.free_buffer(), Some(0));

    let drawn = screen
        .render(&fx.queue, 1.0, |target| {
            assert_eq!(target.size_px, (W, H));
            assert!(
                target
                    .usage
                    .contains(wgpu::TextureUsages::RENDER_ATTACHMENT)
            );
            clear(&fx.device, &fx.queue, target.view, [0.2, 0.4, 0.6]);
            Ok::<(), ()>(())
        })
        .expect("drawn");
    assert_eq!(drawn, Some(0));
    // The callback runs when the device is polled after the GPU is done:
    // nothing was sent before.
    assert!(rx.try_recv().is_err(), "no present before the GPU is done");
    fx.wait();
    match rx.recv_timeout(Duration::from_secs(5)) {
        Ok(ToSession::Present { screen, buffer, .. }) => assert_eq!((screen, buffer), (7, 0)),
        other => panic!("expected present 0, got {other:?}"),
    }
    // What the display would read: the frame, B, G, R.
    assert_eq!(fx.pixel(0, 0, 0)[..3], [153, 102, 51]);
    assert_eq!(fx.pixel(0, W - 1, H - 1)[..3], [153, 102, 51]);

    // The next frames go into the buffers Live still holds, then none.
    for want in [1, 2] {
        let drawn = screen.render(&fx.queue, 1.0, |t| {
            clear(&fx.device, &fx.queue, t.view, [0.0, 0.0, 0.0]);
            Ok::<(), ()>(())
        });
        assert_eq!(drawn, Ok(Some(want)));
    }
    assert_eq!(screen.free_buffer(), None);
    let none = screen.render(&fx.queue, 1.0, |_| -> Result<(), ()> {
        panic!("nothing to draw into")
    });
    assert_eq!(none, Ok(None));
    fx.wait();
    let presents: Vec<_> = rx.try_iter().collect();
    assert_eq!(presents.len(), 2);

    // The Floor shows 0, then gives it back when 1 is shown; messages of
    // another screen are ignored.
    let shown = FromSession::Shown {
        screen: 7,
        frame: Frame::Buffer(0),
        sequence: 41,
        time: Some(Duration::from_millis(5)),
    };
    assert_eq!(
        screen.message(&shown),
        Some(Shown {
            frame: Frame::Buffer(0),
            sequence: 41,
            time: Some(Duration::from_millis(5)),
        })
    );
    assert_eq!(
        screen.message(&FromSession::Shown {
            screen: 7,
            frame: Frame::Buffer(usize::MAX),
            sequence: 42,
            time: None,
        }),
        None,
        "an invalid Floor buffer cannot release pacing",
    );
    screen.message(&FromSession::Free {
        screen: 6,
        frame: Frame::Buffer(0),
    });
    assert_eq!(screen.free_buffer(), None);
    screen.message(&FromSession::Free {
        screen: 7,
        frame: Frame::Buffer(0),
    });
    assert_eq!(screen.free_buffer(), Some(0));
}

#[test]
fn t22_a_failed_draw_keeps_the_buffer_and_a_pause_gives_all_back() {
    let Some(fx) = Fx::new() else {
        return;
    };
    let (tx, rx) = mpsc::channel();
    let mut screen = SessionScreen::new(&fx.device, fx.screen(), move |m| {
        let _ = tx.send(m);
    })
    .expect("import");
    assert_eq!(
        screen.render(&fx.queue, 1.0, |_| Err("lost")),
        Err(livspeil_live::session::RenderError::Draw("lost"))
    );
    assert_eq!(screen.free_buffer(), Some(0));
    fx.wait();
    assert!(rx.try_recv().is_err(), "nothing presented");

    screen
        .render(&fx.queue, 1.0, |t| {
            clear(&fx.device, &fx.queue, t.view, [0.0, 0.0, 0.0]);
            Ok::<(), ()>(())
        })
        .expect("drawn");
    screen.message(&FromSession::Paused);
    // Paused: nothing is drawn, though every buffer is Live's.
    assert_eq!(screen.free_buffer(), None);
    let drawn = screen.render(&fx.queue, 1.0, |_| -> Result<(), ()> { panic!("paused") });
    assert_eq!(drawn, Ok(None));
    screen.message(&FromSession::Resumed { epoch: 2 });
    assert_eq!(screen.free_buffer(), Some(0));
}

#[test]
fn t23_lives_renderer_draws_into_a_scanout_buffer() {
    let Some(fx) = Fx::new() else {
        return;
    };
    let (tx, rx) = mpsc::channel();
    let mut screen = SessionScreen::new(&fx.device, fx.screen(), move |m| {
        let _ = tx.send(m);
    })
    .expect("import");
    let gpu = GpuContext {
        device: fx.device.clone(),
        queue: fx.queue.clone(),
        adapter_info: fx.adapter.get_info(),
    };
    let white = Color {
        l: 1.0,
        a: 0.0,
        b: 0.0,
        alpha: 1.0,
    };
    let mut renderer = PaintRenderer::new(PaintBridge::new(PaintFonts::test()), white);
    let drawn = screen
        .render(&fx.queue, 1.0, |target| {
            renderer.render(&gpu, target, &Scene::default())
        })
        .expect("rendered");
    assert_eq!(drawn, Some(0));
    fx.wait();
    assert!(matches!(
        rx.recv_timeout(Duration::from_secs(5)),
        Ok(ToSession::Present {
            screen: 7,
            buffer: 0,
            ..
        })
    ));
    let px = fx.pixel(0, W / 2, H / 2);
    assert!(px[..3].iter().all(|c| *c >= 254), "white, got {px:?}");
}
