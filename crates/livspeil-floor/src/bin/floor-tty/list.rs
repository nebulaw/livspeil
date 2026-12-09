// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! `floor-tty --list`: what the GPUs drive and what Live could draw into,
//! read without DRM master or the seat (`livspeil_floor::session::probe`),
//! so it is safe while another desktop has the screen.

use livspeil_floor::{
    DmabufLayout,
    session::{
        FORMATS, Gpu, MOD_INVALID, MOD_LINEAR, Plane, PlaneKind, choose_layouts, gpus, probe,
    },
};
use livspeil_gpu_interop::{DmabufSupport, dev_major, dev_minor, dmabuf_support};

/// A Vulkan device made as Live makes it (with DMA-BUF import), on the
/// GPU whose render node is `render_node`, with what it imports.
pub fn live_gpu(
    render_node: u64,
) -> Option<(wgpu::Adapter, wgpu::Device, wgpu::Queue, DmabufSupport)> {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: wgpu::Backends::VULKAN,
        ..wgpu::InstanceDescriptor::new_without_display_handle()
    });
    let feature = wgpu::Features::VULKAN_EXTERNAL_MEMORY_DMA_BUF;
    for adapter in pollster::block_on(instance.enumerate_adapters(wgpu::Backends::VULKAN)) {
        if !adapter.features().contains(feature) {
            continue;
        }
        let Ok((device, queue)) =
            pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
                label: Some("floor-tty"),
                required_features: feature,
                ..wgpu::DeviceDescriptor::default()
            }))
        else {
            continue;
        };
        if let Some(support) = dmabuf_support(&adapter, &device)
            && support.render_node == render_node
        {
            return Some((adapter, device, queue, support));
        }
    }
    None
}

/// A DRM format as its four letters (`XR24`).
pub fn format_name(format: u32) -> String {
    format
        .to_le_bytes()
        .iter()
        .map(|b| {
            if b.is_ascii_graphic() {
                char::from(*b)
            } else {
                '?'
            }
        })
        .collect()
}

/// A modifier, named when it is one of DRM's plain ones.
pub fn modifier_name(modifier: u64) -> String {
    match modifier {
        MOD_LINEAR => "linear".into(),
        MOD_INVALID => "implicit".into(),
        m => format!("{m:#018x}"),
    }
}

/// `major:minor` of a `dev_t` (glibc's encoding).
fn dev_name(dev: u64) -> String {
    format!("{}:{}", dev_major(dev), dev_minor(dev))
}

/// Layouts grouped by format: `XR24: linear, 0x...`.
fn layouts_by_format(layouts: &[(u32, u64)]) -> Vec<String> {
    let mut formats: Vec<u32> = Vec::new();
    for (f, _) in layouts {
        if !formats.contains(f) {
            formats.push(*f);
        }
    }
    formats
        .iter()
        .map(|f| {
            let mods: Vec<String> = layouts
                .iter()
                .filter(|(g, _)| g == f)
                .map(|(_, m)| modifier_name(*m))
                .collect();
            format!("{}: {}", format_name(*f), mods.join(", "))
        })
        .collect()
}

/// The primary planes a connected monitor would be shown on: those of
/// the CRTC driving it now, else of any it could use.
fn used_primaries(gpu: &Gpu) -> Vec<&Plane> {
    let mut crtcs = Vec::new();
    for c in gpu.connectors.iter().filter(|c| c.connected) {
        match c.crtc {
            Some(id) => crtcs.push(id),
            None => crtcs.extend(&c.possible_crtcs),
        }
    }
    gpu.planes
        .iter()
        .filter(|p| p.kind == PlaneKind::Primary && p.crtcs.iter().any(|c| crtcs.contains(c)))
        .collect()
}

fn print_gpu(gpu: &Gpu) {
    let yes = |b: bool| if b { "yes" } else { "no" };
    println!(
        "GPU {}: driver {}, boot VGA {}, render node {}, atomic {}, modifiers {}",
        gpu.path.display(),
        gpu.driver,
        yes(gpu.boot_vga),
        gpu.render_node.map_or_else(|| "none".into(), dev_name),
        yes(gpu.atomic),
        yes(gpu.modifiers),
    );
    for c in &gpu.connectors {
        if !c.connected {
            println!("  connector {}: not connected", c.name);
            continue;
        }
        println!(
            "  connector {}: connected{}, CRTC {}, possible CRTCs {:?}",
            c.name,
            c.size_mm
                .map_or_else(String::new, |(w, h)| format!(", {w}x{h} mm")),
            c.crtc.map_or_else(|| "none".into(), |id| id.to_string()),
            c.possible_crtcs
        );
        let pick = livspeil_floor::session::pick_mode(&c.modes);
        for (i, m) in c.modes.iter().enumerate() {
            println!(
                "      {}x{} at {}.{:03} Hz{}{}{}",
                m.size.0,
                m.size.1,
                m.refresh_mhz / 1000,
                m.refresh_mhz % 1000,
                if m.preferred { " (preferred)" } else { "" },
                if m.interlaced { " (interlaced)" } else { "" },
                if pick == Some(i) {
                    "  <- the session's"
                } else {
                    ""
                },
            );
        }
    }
    for p in &gpu.planes {
        let kind = match p.kind {
            PlaneKind::Primary => "primary",
            PlaneKind::Overlay => "overlay",
            PlaneKind::Cursor => "cursor",
        };
        println!("  plane {} {kind}, CRTCs {:?}", p.id, p.crtcs);
    }
    for p in used_primaries(gpu) {
        let ours: Vec<(u32, u64)> = p
            .layouts
            .iter()
            .copied()
            .filter(|(f, _)| FORMATS.contains(f))
            .collect();
        let mut others: Vec<u32> = p
            .layouts
            .iter()
            .map(|(f, _)| *f)
            .filter(|f| !FORMATS.contains(f))
            .collect();
        others.sort_unstable();
        others.dedup();
        println!(
            "  plane {} (primary of a connected monitor's CRTC) shows, of the formats Live draws:",
            p.id
        );
        for line in layouts_by_format(&ours) {
            println!("      {line}");
        }
        println!("      and {} other formats", others.len());
    }
}

/// Print everything; the exit code.
pub fn run() -> i32 {
    let cards = match gpus() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("floor-tty: {e}");
            return 1;
        }
    };
    if cards.is_empty() {
        println!("no GPU in /dev/dri");
        return 1;
    }
    for card in cards {
        let gpu = match probe(&card) {
            Ok(g) => g,
            Err(e) => {
                println!("GPU {}: cannot be read: {e}", card.display());
                continue;
            }
        };
        print_gpu(&gpu);
        let Some(node) = gpu.render_node else {
            continue;
        };
        let Some((adapter, _device, _queue, support)) = live_gpu(node) else {
            println!("  Live: no Vulkan device with DMA-BUF import on this GPU");
            continue;
        };
        println!("  Live ({}) draws into:", adapter.get_info().name);
        let targets: Vec<DmabufLayout> = support
            .targets
            .iter()
            .map(|l| DmabufLayout {
                format: l.format,
                modifier: l.modifier,
                plane_count: l.planes,
                max_width: l.max.0,
                max_height: l.max.1,
            })
            .collect();
        let target_pairs: Vec<(u32, u64)> =
            targets.iter().map(|l| (l.format, l.modifier)).collect();
        for line in layouts_by_format(&target_pairs) {
            println!("      {line}");
        }
        for p in used_primaries(&gpu) {
            // This report has no selected connector mode yet; use the
            // smallest valid image so it reports shared layout capability.
            let both = choose_layouts(&p.layouts, &targets, (1, 1));
            if both.is_empty() {
                println!("  plane {} and Live share no layout", p.id);
                continue;
            }
            println!(
                "  plane {} and Live both take (the session tries in this order):",
                p.id
            );
            for c in both {
                let mods: Vec<String> = c.modifiers.iter().map(|m| modifier_name(*m)).collect();
                println!("      {}: {}", format_name(c.format), mods.join(", "));
            }
        }
    }
    0
}
