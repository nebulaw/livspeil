// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Reading what a buffer shows: a DMA-BUF copied back through a Vulkan
//! device of the probe's own (never Live's, so the probe adds no work to
//! the queue it watches), and its pixels described exactly as bands of
//! rows of one colour each, which is short for the flat images the probes
//! use and names what is wrong in a frame that mixes two of them.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use livspeil_floor::session::DmabufPlane;
use livspeil_gpu_interop::{
    ABGR8888, Dmabuf, ExternalSampledUse, XBGR8888, acquire_sampled, import, release_sampled,
};
use wgpu::util::align_to;

/// A device that imports DMA-BUFs and copies them to memory.
pub struct Reader {
    device: wgpu::Device,
    queue: wgpu::Queue,
    /// What the device refused during a read. wgpu panics on such an
    /// error unless it is taken, and a panic on the screen's thread would
    /// end the screen.
    refused: Arc<Mutex<Option<String>>>,
}

impl Reader {
    /// `None` (said) on a machine with no GPU that imports DMA-BUFs. One
    /// that has it and then fails is a failure to see, not a skip.
    pub fn new() -> Option<Reader> {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends: wgpu::Backends::VULKAN,
            ..wgpu::InstanceDescriptor::new_without_display_handle()
        });
        let adapter =
            match pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::HighPerformance,
                force_fallback_adapter: false,
                compatible_surface: None,
                apply_limit_buckets: false,
            })) {
                Ok(adapter) => adapter,
                Err(e) => {
                    super::skip(&format!("no Vulkan adapter: {e}"));
                    return None;
                }
            };
        let imports = wgpu::Features::VULKAN_EXTERNAL_MEMORY_DMA_BUF;
        if !adapter.features().contains(imports) {
            let name = adapter.get_info().name;
            super::skip(&format!("{name} cannot import DMA-BUFs"));
            return None;
        }
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            required_features: imports,
            ..wgpu::DeviceDescriptor::default()
        }))
        .expect("a device of the GPU that imports DMA-BUFs");
        let refused = Arc::new(Mutex::new(None));
        let refusal = refused.clone();
        device.on_uncaptured_error(Arc::new(move |error: wgpu::Error| {
            if let Ok(mut refusal) = refusal.lock() {
                refusal.get_or_insert_with(|| error.to_string());
            }
        }));
        Some(Reader {
            device,
            queue,
            refused,
        })
    }

    /// The pixels of `plane`, read now: the caller keeps its owner from
    /// drawing into it meanwhile. Never panics: it runs on the screen's
    /// thread.
    ///
    /// # Errors
    /// Why the buffer could not be read.
    pub fn read(&self, plane: DmabufPlane, size: (u32, u32)) -> Result<Pixels, String> {
        let pixels = self.copy_out(plane, size);
        match self.refused.lock().map(|mut refused| refused.take()) {
            Ok(None) => pixels,
            Ok(Some(refused)) => Err(refused),
            Err(e) => Err(e.to_string()),
        }
    }

    fn copy_out(&self, plane: DmabufPlane, (width, height): (u32, u32)) -> Result<Pixels, String> {
        let swapped = matches!(plane.format, ABGR8888 | XBGR8888);
        let image = import(
            &self.device,
            Dmabuf {
                fd: plane.fd,
                format: plane.format,
                modifier: plane.modifier,
                width,
                height,
                offset: plane.offset,
                stride: plane.stride,
            },
        )
        .map_err(|e| format!("import: {e}"))?
        .texture;
        let stride = align_to(width * 4, wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
        let memory = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("probe readback"),
            size: u64::from(stride) * u64::from(height),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut copy = self.device.create_command_encoder(&Default::default());
        copy.copy_texture_to_buffer(
            image.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &memory,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(stride),
                    rows_per_image: None,
                },
            },
            image.size(),
        );
        let transfer = ExternalSampledUse::Transfer;
        self.queue.submit([
            acquire_sampled(&self.device, &image, transfer).map_err(|e| format!("acquire: {e}"))?,
            copy.finish(),
            release_sampled(&self.device, &image, transfer).map_err(|e| format!("release: {e}"))?,
        ]);
        memory.slice(..).map_async(wgpu::MapMode::Read, |_| {});
        self.device
            .poll(wgpu::PollType::Wait {
                submission_index: None,
                timeout: Some(Duration::from_secs(1)),
            })
            .map_err(|e| format!("the copy does not end: {e}"))?;
        let bytes = memory
            .slice(..)
            .get_mapped_range()
            .map_err(|e| format!("map: {e}"))?
            .to_vec();
        Ok(Pixels {
            bytes,
            stride: stride as usize,
            width: width as usize,
            swapped,
        })
    }
}

/// A buffer's pixels, four bytes each.
pub struct Pixels {
    bytes: Vec<u8>,
    stride: usize,
    width: usize,
    /// Red is the first byte (blue is, otherwise).
    swapped: bool,
}

/// Rows `from..to` that are all the same: pixels `.0..` (until the next
/// span) are `.1` (0xRRGGBB).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Band {
    pub from: usize,
    pub to: usize,
    pub spans: Vec<(usize, u32)>,
}

impl Pixels {
    /// The picture as bands of equal rows, from the top.
    pub fn bands(&self) -> Vec<Band> {
        let row_bytes = self.width * 4;
        let mut bands: Vec<Band> = Vec::new();
        let mut last: &[u8] = &[];
        for (y, row) in self.bytes.chunks(self.stride).enumerate() {
            let row = &row[..row_bytes];
            match bands.last_mut() {
                Some(band) if row == last => band.to = y + 1,
                _ => bands.push(Band {
                    from: y,
                    to: y + 1,
                    spans: self.spans(row),
                }),
            }
            last = row;
        }
        bands
    }

    fn spans(&self, row: &[u8]) -> Vec<(usize, u32)> {
        let mut spans: Vec<(usize, u32)> = Vec::new();
        for (x, pixel) in row.as_chunks::<4>().0.iter().enumerate() {
            let (a, g, c) = (pixel[0], pixel[1], pixel[2]);
            let (r, b) = if self.swapped { (a, c) } else { (c, a) };
            let colour = u32::from_be_bytes([0, r, g, b]);
            if spans.last().is_none_or(|(_, last)| *last != colour) {
                spans.push((x, colour));
            }
        }
        spans
    }
}

/// What one colour covers of a picture.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cover {
    pub colour: u32,
    pub pixels: usize,
    /// The smallest rectangle around it: columns and rows.
    pub columns: std::ops::Range<usize>,
    pub rows: std::ops::Range<usize>,
}

/// What each colour covers of a picture `width` pixels wide, the most
/// first.
pub fn coverage(bands: &[Band], width: usize) -> Vec<Cover> {
    let mut covered: Vec<Cover> = Vec::new();
    for band in bands {
        for (i, &(x, colour)) in band.spans.iter().enumerate() {
            let end = band.spans.get(i + 1).map_or(width, |(next, _)| *next);
            let pixels = (end - x) * (band.to - band.from);
            match covered.iter_mut().find(|c| c.colour == colour) {
                Some(c) => {
                    c.pixels += pixels;
                    c.columns = c.columns.start.min(x)..c.columns.end.max(end);
                    c.rows.end = band.to;
                }
                None => covered.push(Cover {
                    colour,
                    pixels,
                    columns: x..end,
                    rows: band.from..band.to,
                }),
            }
        }
    }
    covered.sort_by_key(|c| (std::cmp::Reverse(c.pixels), c.colour));
    covered
}
