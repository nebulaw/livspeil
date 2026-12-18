// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later
#![cfg(target_os = "linux")]

//! On this machine's GPU, headless: the layouts offered, and DMA-BUFs made
//! with GBM imported and read back. Skipped (with a note) when there is no
//! Vulkan device with DMA-BUF import, or no render node GBM can open.

use std::fs::{File, OpenOptions};

use livspeil_gpu_interop::{
    ARGB8888, Dmabuf, ImportedFormat, MOD_LINEAR, NV12, Nv12Dmabuf, dev_minor, dmabuf_support,
    graphics_memory, import, import_nv12,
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

/// The render node `dev` as a file GBM can open.
fn render_node(dev: u64) -> Option<File> {
    let minor = dev_minor(dev);
    OpenOptions::new()
        .read(true)
        .write(true)
        .open(format!("/dev/dri/renderD{minor}"))
        .ok()
}

/// Read `texture` (`Bgra8Unorm`, 64 wide) back: its bytes as stored.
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

#[test]
fn layouts_are_offered_and_dmabufs_import_without_a_copy() {
    let Some((adapter, device, queue)) = device() else {
        return;
    };
    let support = dmabuf_support(&adapter, &device).expect("support");
    eprintln!(
        "{}: render node {:#x}, {} layouts",
        adapter.get_info().name,
        support.render_node,
        support.layouts.len()
    );
    assert!(support.layouts.iter().any(|l| l.format == ARGB8888));
    let Some(node) = render_node(support.render_node) else {
        eprintln!("SKIPPING the import: the render node cannot be opened");
        return;
    };
    let Ok(gbm) = gbm::Device::new(node) else {
        eprintln!("SKIPPING the import: GBM cannot use the render node");
        return;
    };
    let offered = |modifier: u64| {
        support
            .layouts
            .iter()
            .any(|l| l.format == ARGB8888 && l.modifier == modifier)
    };

    // A linear buffer with a pattern: what the texture reads is it.
    let (w, h) = (64u32, 16u32);
    // Drivers differ in the flags they take with LINEAR.
    let flags = [
        gbm::BufferObjectFlags::LINEAR | gbm::BufferObjectFlags::RENDERING,
        gbm::BufferObjectFlags::LINEAR,
        gbm::BufferObjectFlags::LINEAR | gbm::BufferObjectFlags::SCANOUT,
        gbm::BufferObjectFlags::LINEAR | gbm::BufferObjectFlags::WRITE,
    ];
    let mut linear = Err(std::io::Error::other("no flags tried"));
    for f in flags {
        linear = gbm.create_buffer_object::<()>(w, h, gbm::Format::Argb8888, f);
        if linear.is_ok() {
            eprintln!("linear buffer with {f:?}");
            break;
        }
    }
    match linear {
        Ok(mut bo) if offered(MOD_LINEAR) => {
            let stride = bo.stride();
            bo.map_mut(0, 0, w, h, |map| {
                let s = map.stride() as usize;
                let bytes = map.buffer_mut();
                for y in 0..h as usize {
                    for x in 0..w as usize {
                        let i = y * s + x * 4;
                        bytes[i..i + 4].copy_from_slice(&[x as u8, y as u8, 7, 255]);
                    }
                }
            })
            .expect("map");
            let imported = import(
                &device,
                Dmabuf {
                    fd: bo.fd().expect("fd"),
                    format: ARGB8888,
                    modifier: MOD_LINEAR,
                    width: w,
                    height: h,
                    offset: bo.offset(0),
                    stride,
                },
            )
            .expect("linear import");
            assert!(!imported.opaque);
            let bytes = read_back(&device, &queue, &imported.texture);
            let at = |x: usize, y: usize| bytes[(y * w as usize + x) * 4..][..4].to_vec();
            assert_eq!(at(0, 0), vec![0, 0, 7, 255]);
            assert_eq!(at(63, 15), vec![63, 15, 7, 255]);
            assert_eq!(at(10, 3), vec![10, 3, 7, 255]);
            eprintln!("linear: the imported texture reads the buffer's pixels");
        }
        Ok(_) => eprintln!("linear ARGB8888 is not offered: the pattern check is skipped"),
        Err(e) => eprintln!("GBM gives no linear buffer ({e}): the pattern check is skipped"),
    }

    // The device's own tiled layout imports too (what GPU clients use).
    if let Some(tiled) = support
        .layouts
        .iter()
        .find(|l| l.format == ARGB8888 && l.modifier != MOD_LINEAR)
    {
        let bo = gbm
            .create_buffer_object_with_modifiers2::<()>(
                256,
                128,
                gbm::Format::Argb8888,
                [gbm::Modifier::from(tiled.modifier)].into_iter(),
                gbm::BufferObjectFlags::RENDERING,
            )
            .expect("tiled buffer");
        let modifier: u64 = bo.modifier().into();
        let imported = import(
            &device,
            Dmabuf {
                fd: bo.fd().expect("fd"),
                format: ARGB8888,
                modifier,
                width: 256,
                height: 128,
                offset: bo.offset(0),
                stride: bo.stride(),
            },
        )
        .expect("tiled import");
        assert_eq!(imported.texture.width(), 256);
    }
}

/// The memory clients' buffers live in, which the Floor's DMA-BUF budget
/// follows (A77), is read from Vulkan on every vendor's driver.
#[test]
fn the_gpus_memory_is_read() {
    let Some((adapter, _device, _queue)) = device() else {
        return;
    };
    let memory = graphics_memory(&adapter).expect("Vulkan says");
    eprintln!("{}: {} MiB", adapter.get_info().name, memory >> 20);
    assert!(memory >= 256 << 20, "no GPU that imports DMA-BUFs has less");
}

#[test]
fn a_plane_shorter_than_its_layout_is_refused_before_vulkan_sees_it() {
    let Some((_adapter, device, _queue)) = device() else {
        return;
    };
    let path = std::env::temp_dir().join(format!("livspeil-interop-{}", std::process::id()));
    let f = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(true)
        .open(&path)
        .expect("temp file");
    let _ = std::fs::remove_file(&path);
    // 64 by 64 needs 16 KiB at a stride of 256; the file has 4 KiB.
    f.set_len(4096).expect("size");
    let short = import(
        &device,
        Dmabuf {
            fd: f.into(),
            format: ARGB8888,
            modifier: MOD_LINEAR,
            width: 64,
            height: 64,
            offset: 0,
            stride: 256,
        },
    );
    assert!(matches!(
        short,
        Err(livspeil_gpu_interop::ImportError::Short)
    ));
}

#[test]
fn linear_nv12_is_imported_as_a_two_plane_texture_when_supported() {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: wgpu::Backends::VULKAN,
        ..wgpu::InstanceDescriptor::new_without_display_handle()
    });
    let Some(adapter) =
        pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            force_fallback_adapter: false,
            compatible_surface: None,
            apply_limit_buckets: false,
        }))
        .ok()
    else {
        eprintln!("SKIPPING NV12: no Vulkan adapter");
        return;
    };
    let features =
        wgpu::Features::VULKAN_EXTERNAL_MEMORY_DMA_BUF | wgpu::Features::TEXTURE_FORMAT_NV12;
    if !adapter.features().contains(features) {
        eprintln!("SKIPPING NV12: adapter lacks external DMA-BUF or NV12 support");
        return;
    }
    let Ok((device, _queue)) =
        pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            required_features: features,
            ..wgpu::DeviceDescriptor::default()
        }))
    else {
        eprintln!("SKIPPING NV12: device rejected the feature set");
        return;
    };
    let support = dmabuf_support(&adapter, &device).expect("DMA-BUF support");
    if !support
        .layouts
        .iter()
        .any(|layout| layout.format == NV12 && layout.modifier == MOD_LINEAR)
    {
        eprintln!("SKIPPING NV12: linear two-plane import is not reported");
        return;
    }
    let Some(node) = render_node(support.render_node) else {
        eprintln!("SKIPPING NV12: render node cannot be opened");
        return;
    };
    let Ok(gbm) = gbm::Device::new(node) else {
        eprintln!("SKIPPING NV12: GBM cannot use the render node");
        return;
    };
    let Ok(bo) = gbm.create_buffer_object::<()>(
        64,
        32,
        gbm::Format::Nv12,
        gbm::BufferObjectFlags::LINEAR | gbm::BufferObjectFlags::RENDERING,
    ) else {
        eprintln!("SKIPPING NV12: GBM cannot allocate a linear NV12 buffer");
        return;
    };
    if bo.plane_count() != 2 {
        eprintln!("SKIPPING NV12: GBM returned {} planes", bo.plane_count());
        return;
    }
    let imported = import_nv12(
        &device,
        Nv12Dmabuf {
            y_fd: bo.fd_for_plane(0).expect("NV12 luma DMA-BUF fd"),
            uv_fd: bo.fd_for_plane(1).expect("NV12 chroma DMA-BUF fd"),
            modifier: MOD_LINEAR,
            width: 64,
            height: 32,
            y_offset: bo.offset(0),
            y_stride: bo.stride_for_plane(0),
            uv_offset: bo.offset(1),
            uv_stride: bo.stride_for_plane(1),
        },
    )
    .expect("linear NV12 import");
    assert_eq!(imported.format, ImportedFormat::Nv12);
    assert_eq!(imported.texture.format(), wgpu::TextureFormat::NV12);
    assert_eq!(imported.texture.width(), 64);
    assert_eq!(imported.texture.height(), 32);
}

#[test]
fn a_format_not_offered_is_refused() {
    let Some((_adapter, device, _queue)) = device() else {
        return;
    };
    let fd = File::open("/dev/null").expect("a file").into();
    let refused = import(
        &device,
        Dmabuf {
            fd,
            format: livspeil_gpu_interop::fourcc(b"NV12"),
            modifier: MOD_LINEAR,
            width: 8,
            height: 8,
            offset: 0,
            stride: 32,
        },
    );
    assert!(matches!(
        refused,
        Err(livspeil_gpu_interop::ImportError::Format(_))
    ));
}
