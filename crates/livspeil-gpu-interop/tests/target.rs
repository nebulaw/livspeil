// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later
#![cfg(target_os = "linux")]

//! Render targets (desk spec slice T1) on this machine's GPU, headless:
//! the layouts offered to draw into, and GBM buffers made as scanout
//! buffers are made, imported as targets, drawn into with wgpu, and read
//! back through a second import and through a CPU map. Skipped (with a
//! note) when there is no Vulkan device with DMA-BUF import, or no render
//! node GBM can open.

use std::fs::{File, OpenOptions};

use livspeil_gpu_interop::{
    ARGB8888, Dmabuf, ImportError, Layout, MOD_LINEAR, XRGB8888, dmabuf_support, import,
    import_target,
};

/// A Vulkan adapter and a device made with the DMA-BUF feature, or `None`.
fn device() -> Option<(wgpu::Adapter, wgpu::Device, wgpu::Queue)> {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: wgpu::Backends::VULKAN,
        ..wgpu::InstanceDescriptor::new_without_display_handle()
    });
    let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::HighPerformance,
        force_fallback_adapter: false,
        compatible_surface: None,
        apply_limit_buckets: false,
    }))
    .ok()?;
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
    Some((adapter, device, queue))
}

/// GBM on the render node `dev`, or `None` (said).
fn gbm_on(dev: u64) -> Option<gbm::Device<File>> {
    let minor = (dev & 0xff) | ((dev >> 12) & 0xffff_ff00);
    let Ok(node) = OpenOptions::new()
        .read(true)
        .write(true)
        .open(format!("/dev/dri/renderD{minor}"))
    else {
        eprintln!("SKIPPING: the render node cannot be opened");
        return None;
    };
    let gbm = gbm::Device::new(node).ok();
    if gbm.is_none() {
        eprintln!("SKIPPING: GBM cannot use the render node");
    }
    gbm
}

/// Read `texture` (4 bytes a pixel, 64 wide) back: its bytes as stored.
fn read_back(device: &wgpu::Device, queue: &wgpu::Queue, texture: &wgpu::Texture) -> Vec<u8> {
    let (w, h) = (texture.width(), texture.height());
    let row = w * 4;
    assert_eq!(
        row % wgpu::COPY_BYTES_PER_ROW_ALIGNMENT,
        0,
        "64 pixels wide"
    );
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("read back"),
        size: u64::from(row * h),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    encoder.copy_texture_to_buffer(
        texture.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(row),
                rows_per_image: Some(h),
            },
        },
        texture.size(),
    );
    queue.submit([encoder.finish()]);
    let slice = buffer.slice(..);
    slice.map_async(wgpu::MapMode::Read, |r| r.expect("map"));
    device
        .poll(wgpu::PollType::wait_indefinitely())
        .expect("poll");
    slice.get_mapped_range().expect("mapped").to_vec()
}

/// Draw into `target` as Live does: a render pass that clears all of it to
/// `clear`, then a 4 by 4 patch written at (8, 2) with `COPY_DST`. Waits
/// until the GPU is done.
fn draw(device: &wgpu::Device, queue: &wgpu::Queue, target: &wgpu::Texture, clear: [f64; 4]) {
    let view = target.create_view(&wgpu::TextureViewDescriptor::default());
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    {
        let _pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("clear"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color {
                        r: clear[0],
                        g: clear[1],
                        b: clear[2],
                        a: clear[3],
                    }),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
    }
    queue.submit([encoder.finish()]);
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture: target,
            mip_level: 0,
            origin: wgpu::Origin3d { x: 8, y: 2, z: 0 },
            aspect: wgpu::TextureAspect::All,
        },
        &[200u8; 4 * 4 * 4],
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(16),
            rows_per_image: Some(4),
        },
        wgpu::Extent3d {
            width: 4,
            height: 4,
            depth_or_array_layers: 1,
        },
    );
    queue.submit([]);
    device
        .poll(wgpu::PollType::wait_indefinitely())
        .expect("poll");
}

/// Whether `layouts` has `format` with `modifier`.
fn has(layouts: &[Layout], format: u32, modifier: u64) -> bool {
    layouts
        .iter()
        .any(|l| l.format == format && l.modifier == modifier)
}

/// The flags GBM is asked for: as a scanout buffer (drivers differ in
/// what they take with LINEAR), then without scanout.
fn linear_flags() -> [gbm::BufferObjectFlags; 4] {
    use gbm::BufferObjectFlags as F;
    [
        F::LINEAR | F::SCANOUT | F::RENDERING,
        F::LINEAR | F::SCANOUT,
        F::LINEAR | F::RENDERING,
        F::LINEAR,
    ]
}

#[test]
fn t01_render_target_layouts_are_offered() {
    let Some((adapter, device, _queue)) = device() else {
        return;
    };
    let support = dmabuf_support(&adapter, &device).expect("support");
    let name = |f: u32| String::from_utf8_lossy(&f.to_le_bytes()).into_owned();
    eprintln!(
        "{}: {} render-target layouts",
        adapter.get_info().name,
        support.targets.len()
    );
    for l in &support.targets {
        eprintln!(
            "  {} {:#018x} up to {}x{}",
            name(l.format),
            l.modifier,
            l.max.0,
            l.max.1
        );
    }
    assert!(
        support.targets.iter().any(|l| l.format == XRGB8888),
        "XRGB8888, the format every primary plane takes, can be drawn into"
    );
    // A monitor's mode fits.
    assert!(
        support
            .targets
            .iter()
            .all(|l| l.max.0 >= 2560 && l.max.1 >= 1440)
    );
}

#[test]
fn t02_a_linear_scanout_buffer_is_drawn_into_and_reads_back() {
    let Some((adapter, device, queue)) = device() else {
        return;
    };
    let support = dmabuf_support(&adapter, &device).expect("support");
    let Some(gbm) = gbm_on(support.render_node) else {
        return;
    };
    if !has(&support.targets, XRGB8888, MOD_LINEAR) {
        eprintln!("SKIPPING: linear XRGB8888 is not offered as a target");
        return;
    }
    let (w, h) = (64u32, 16u32);
    let mut made = None;
    for f in linear_flags() {
        if let Ok(bo) = gbm.create_buffer_object::<()>(w, h, gbm::Format::Xrgb8888, f) {
            eprintln!("linear buffer with {f:?}");
            made = Some(bo);
            break;
        }
    }
    let Some(bo) = made else {
        eprintln!("SKIPPING: GBM gives no linear buffer");
        return;
    };
    let plane = |bo: &gbm::BufferObject<()>, format| Dmabuf {
        fd: bo.fd().expect("fd"),
        format,
        modifier: MOD_LINEAR,
        width: w,
        height: h,
        offset: bo.offset(0),
        stride: bo.stride(),
    };
    let target = import_target(&device, plane(&bo, XRGB8888)).expect("target import");
    assert_eq!(target.format(), wgpu::TextureFormat::Bgra8Unorm);
    assert!(
        target
            .usage()
            .contains(wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_DST)
    );
    // 0.2 is 51, 0.4 is 102, 0.6 is 153 (unorm, no sRGB).
    draw(&device, &queue, &target, [0.2, 0.4, 0.6, 1.0]);
    let clear = [153u8, 102, 51, 255];
    let patch = [200u8; 4];

    // Through a second import, sampled, as another device user would.
    let seen = import(&device, plane(&bo, ARGB8888)).expect("sampled import");
    let bytes = read_back(&device, &queue, &seen.texture);
    let at = |x: usize, y: usize| <[u8; 4]>::try_from(&bytes[(y * 64 + x) * 4..][..4]).expect("4");
    assert_eq!(at(0, 0), clear);
    assert_eq!(at(63, 15), clear);
    assert_eq!(at(8, 2), patch);
    assert_eq!(at(11, 5), patch);
    assert_eq!(at(12, 5), clear);

    // Through the CPU, as the display reads memory (no GPU in between).
    bo.map(0, 0, w, h, |map| {
        let s = map.stride() as usize;
        let b = map.buffer();
        let px = |x: usize, y: usize| <[u8; 4]>::try_from(&b[y * s + x * 4..][..4]).expect("4");
        assert_eq!(px(0, 0), clear);
        assert_eq!(px(63, 15), clear);
        assert_eq!(px(9, 3), patch);
        assert_eq!(px(7, 2), clear);
    })
    .expect("map");

    // Drawn again: the second frame replaces the first.
    draw(&device, &queue, &target, [0.0, 0.0, 0.0, 1.0]);
    let bytes = read_back(&device, &queue, &seen.texture);
    assert_eq!(&bytes[..4], &[0, 0, 0, 255]);
    eprintln!("linear: what wgpu drew is in the buffer, for the GPU and the CPU");
}

#[test]
fn t03_a_tiled_scanout_buffer_is_drawn_into_and_reads_back() {
    let Some((adapter, device, queue)) = device() else {
        return;
    };
    let support = dmabuf_support(&adapter, &device).expect("support");
    let Some(gbm) = gbm_on(support.render_node) else {
        return;
    };
    // The device's own tiled layouts that it can both draw into and
    // sample: the first one GBM makes with SCANOUT.
    let tiled: Vec<u64> = support
        .targets
        .iter()
        .filter(|l| l.format == XRGB8888 && l.modifier != MOD_LINEAR)
        .map(|l| l.modifier)
        .filter(|m| has(&support.layouts, XRGB8888, *m))
        .collect();
    if tiled.is_empty() {
        eprintln!("SKIPPING: no tiled XRGB8888 target layout");
        return;
    }
    let (w, h) = (64u32, 64u32);
    let bo = gbm
        .create_buffer_object_with_modifiers2::<()>(
            w,
            h,
            gbm::Format::Xrgb8888,
            tiled.iter().map(|m| gbm::Modifier::from(*m)),
            gbm::BufferObjectFlags::SCANOUT | gbm::BufferObjectFlags::RENDERING,
        )
        .or_else(|_| {
            gbm.create_buffer_object_with_modifiers2::<()>(
                w,
                h,
                gbm::Format::Xrgb8888,
                tiled.iter().map(|m| gbm::Modifier::from(*m)),
                gbm::BufferObjectFlags::RENDERING,
            )
        })
        .expect("tiled buffer");
    let modifier: u64 = bo.modifier().into();
    assert_eq!(bo.plane_count(), 1, "single-plane layouts only");
    eprintln!("tiled modifier {modifier:#018x}");
    let plane = || Dmabuf {
        fd: bo.fd().expect("fd"),
        format: XRGB8888,
        modifier,
        width: w,
        height: h,
        offset: bo.offset(0),
        stride: bo.stride(),
    };
    let target = import_target(&device, plane()).expect("tiled target import");
    draw(&device, &queue, &target, [1.0, 0.0, 0.2, 1.0]);
    let seen = import(&device, plane()).expect("tiled sampled import");
    let bytes = read_back(&device, &queue, &seen.texture);
    let at = |x: usize, y: usize| <[u8; 4]>::try_from(&bytes[(y * 64 + x) * 4..][..4]).expect("4");
    // XRGB is read as BGRA; the fourth byte is what the clear wrote.
    assert_eq!(at(0, 0), [51, 0, 255, 255]);
    assert_eq!(at(63, 63), [51, 0, 255, 255]);
    assert_eq!(at(10, 4), [200, 200, 200, 200]);
}

#[test]
fn t04_a_short_plane_is_refused_as_a_target_too() {
    let Some((_adapter, device, _queue)) = device() else {
        return;
    };
    let path = std::env::temp_dir().join(format!("livspeil-target-{}", std::process::id()));
    let f = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(true)
        .open(&path)
        .expect("temp file");
    let _ = std::fs::remove_file(&path);
    f.set_len(4096).expect("size");
    let short = import_target(
        &device,
        Dmabuf {
            fd: f.into(),
            format: XRGB8888,
            modifier: MOD_LINEAR,
            width: 64,
            height: 64,
            offset: 0,
            stride: 256,
        },
    );
    assert!(matches!(short, Err(ImportError::Short)));
}
