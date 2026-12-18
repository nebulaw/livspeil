// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! A window whose root and children are client DMA-BUFs, composed as one
//! tree on this machine's GPU: when the buffers go back to their client
//! (R04), and how each format's bytes are read (R09). Skipped (said) without a Vulkan device that imports DMA-BUFs or
//! GBM on its render node. Case ids are those of `docs/test-plan.md`,
//! section N.

use std::os::fd::AsFd;

use livspeil_gpu_interop::{ABGR8888, ARGB8888, XBGR8888};
use wayland_client::protocol::{wl_buffer::WlBuffer, wl_surface::WlSurface};

use super::*;

const ROOT: (u32, u32) = (480, 300);
const CHILD: (u32, u32) = (120, 80);

/// The GPU Live draws on, with GBM on the same render node to make client
/// buffers.
struct GbmGpu {
    instance: wgpu::Instance,
    adapter: wgpu::Adapter,
    device: wgpu::Device,
    queue: wgpu::Queue,
    gbm: gbm::Device<File>,
}

impl GbmGpu {
    /// This machine's, or `None` (said).
    fn new() -> Option<Self> {
        let (instance, adapter, device, queue, render_node_dev) = gpu()?;
        let Some(node) = render_node(render_node_dev) else {
            eprintln!("SKIPPING: no render node");
            return None;
        };
        let Ok(gbm) = gbm::Device::new(node) else {
            eprintln!("SKIPPING: no GBM");
            return None;
        };
        Some(GbmGpu {
            instance,
            adapter,
            device,
            queue,
            gbm,
        })
    }

    fn rig(&self, fx: &Fx, size: (u32, u32)) -> Rig<'_> {
        let gpu = (&self.instance, &self.adapter, &self.device, &self.queue);
        Rig::new(fx, gpu, size)
    }

    /// A linear client buffer of `size` in `format`, each pixel `bytes`
    /// (in memory order).
    fn buffer(
        &self,
        size: (u32, u32),
        format: gbm::Format,
        bytes: [u8; 4],
    ) -> gbm::BufferObject<()> {
        let mut bo = self
            .gbm
            .create_buffer_object::<()>(size.0, size.1, format, gbm::BufferObjectFlags::LINEAR)
            .expect("gbm buffer");
        fill_dmabuf(&mut bo, size, bytes);
        bo
    }
}

/// Attach `bo` (DRM format `fourcc`) to client `i`'s `surface` (`None`:
/// its window) and commit.
fn attach(
    fx: &mut Fx,
    i: usize,
    surface: Option<&WlSurface>,
    bo: &gbm::BufferObject<()>,
    fourcc: u32,
) -> WlBuffer {
    let fd = bo.fd().expect("buffer fd");
    let qh = fx.clients[i].queue.handle();
    let (width, height) = (bo.width() as i32, bo.height() as i32);
    let (stride, modifier) = (bo.stride(), u64::from(bo.modifier()));
    let client = &mut fx.clients[i].client;
    match surface {
        Some(surface) => client.attach_dmabuf_to(
            &qh,
            surface,
            fd.as_fd(),
            width,
            height,
            stride,
            fourcc,
            modifier,
        ),
        None => client.attach_dmabuf(&qh, fd.as_fd(), width, height, stride, fourcc, modifier),
    }
    .expect("dmabuf buffer")
}

/// N178 (R04): a GPU root and its GPU child go back to their client only
/// once the GPU work that read them (the snapshot copies and the
/// composition) is done. The device is not polled after the frame is
/// composed, and nothing more is submitted: wgpu runs completion callbacks
/// only from a poll or a later submission, so the completion is held back
/// for as long as the test likes. Meanwhile the Floor and the client talk
/// freely and neither buffer comes back; once the device is polled, both do.
#[test]
fn n178_gpu_tree_buffers_go_back_only_once_the_gpu_is_done_with_them() {
    let Some(gpu) = GbmGpu::new() else {
        return;
    };
    let mut fx = fx_without_xwayland();
    let mut rig = gpu.rig(&fx, ROOT);
    let i = fx.open("held completion");
    let window = WindowId(1);
    for _ in 0..5 {
        rig.frame(&mut fx);
    }
    let root = gpu.buffer(ROOT, gbm::Format::Argb8888, [0, 0, 255, 255]);
    let root_buffer = attach(&mut fx, i, None, &root, ARGB8888);
    let deadline = Instant::now() + Duration::from_secs(5);
    while fx.nested.store().borrow().shows_gpu(window).is_none() {
        assert!(Instant::now() < deadline, "the root was never shown");
        rig.frame(&mut fx);
    }
    let child = gpu.buffer(CHILD, gbm::Format::Argb8888, [0, 128, 0, 128]);
    let qh = fx.clients[i].queue.handle();
    let child_surface = fx.clients[i]
        .client
        .create_subsurface(&qh, (24, 18))
        .expect("subsurface");
    let child_buffer = attach(&mut fx, i, Some(&child_surface), &child, ARGB8888);

    // Compose the tree, never waiting for the GPU.
    let compositions = |fx: &Fx| fx.nested.store().borrow().counts().gpu_compositions;
    let before = compositions(&fx);
    let deadline = Instant::now() + Duration::from_secs(5);
    while compositions(&fx) == before {
        assert!(Instant::now() < deadline, "the tree was never composed");
        rig.maintain();
        rig.frame_only(&mut fx.h.app);
        fx.step();
    }
    let ids = [
        wayland_client::Proxy::id(&root_buffer),
        wayland_client::Proxy::id(&child_buffer),
    ];
    let back = |fx: &Fx| {
        ids.iter()
            .filter(|id| fx.client(i).released.contains(id))
            .count()
    };
    let held = Instant::now() + Duration::from_millis(300);
    while Instant::now() < held {
        fx.step();
        assert_eq!(
            back(&fx),
            0,
            "a buffer went back while the GPU may still read it"
        );
    }

    gpu.device
        .poll(wgpu::PollType::wait_indefinitely())
        .expect("poll");
    let deadline = Instant::now() + Duration::from_secs(5);
    while back(&fx) < ids.len() {
        assert!(
            Instant::now() < deadline,
            "the buffers did not go back once the GPU was done"
        );
        rig.frame(&mut fx);
    }
}

/// N179 (R09): ABGR and XBGR buffers (R, G, B in memory, then alpha or a
/// byte that means nothing) in one tree: an XBGR root, red, its spare byte
/// 0; an ABGR child, blue at half alpha (premultiplied); an XBGR child,
/// green, its spare byte 0x40. Each is read in its own channel order, and
/// the spare byte is never taken for alpha: the root is opaque red, the
/// XBGR child covers it, and only the ABGR child is blended.
#[test]
fn n179_abgr_and_xbgr_buffers_are_read_in_their_order_and_xbgr_is_opaque() {
    const HALF_BLUE: (i32, i32) = (24, 18);
    const GREEN: (i32, i32) = (240, 150);
    let Some(gpu) = GbmGpu::new() else {
        return;
    };
    let mut fx = fx_without_xwayland();
    let mut rig = gpu.rig(&fx, ROOT);
    let i = fx.open("abgr and xbgr");
    for _ in 0..5 {
        rig.frame(&mut fx);
    }
    let root = gpu.buffer(ROOT, gbm::Format::Xbgr8888, [255, 0, 0, 0]);
    let half_blue = gpu.buffer(CHILD, gbm::Format::Abgr8888, [0, 0, 128, 128]);
    let green = gpu.buffer(CHILD, gbm::Format::Xbgr8888, [0, 255, 0, 0x40]);
    attach(&mut fx, i, None, &root, XBGR8888);
    let qh = fx.clients[i].queue.handle();
    for (offset, bo, fourcc) in [(HALF_BLUE, &half_blue, ABGR8888), (GREEN, &green, XBGR8888)] {
        let surface = fx.clients[i]
            .client
            .create_subsurface(&qh, offset)
            .expect("subsurface");
        attach(&mut fx, i, Some(&surface), bo, fourcc);
    }
    let pixel = |output: &livspeil_ui_host_winit::SurfaceTexture, at: (i32, i32)| {
        let centre = (at.0 as u32 + CHILD.0 / 2, at.1 as u32 + CHILD.1 / 2);
        read_surface_pixel(
            &gpu.device,
            &gpu.queue,
            &output.view,
            ROOT,
            centre.0,
            centre.1,
        )
    };
    // The children may come in frames of their own: wait for the first
    // composed frame that shows both over the root.
    let deadline = Instant::now() + Duration::from_secs(5);
    let tree = loop {
        assert!(Instant::now() < deadline, "the tree was never composed");
        let Some(output) = rig.frame(&mut fx) else {
            continue;
        };
        if fx.nested.store().borrow().counts().gpu_compositions == 0 {
            continue;
        }
        let root = pixel(&output, (400, 8));
        if [HALF_BLUE, GREEN]
            .iter()
            .all(|&at| pixel(&output, at) != root)
        {
            break output;
        }
    };
    // Read back in B, G, R, A order.
    assert_eq!(pixel(&tree, (400, 8)), [0, 0, 255, 255], "the XBGR root");
    assert_eq!(
        pixel(&tree, HALF_BLUE),
        [128, 0, 127, 255],
        "the ABGR child over it"
    );
    assert_eq!(
        pixel(&tree, GREEN),
        [0, 255, 0, 255],
        "the XBGR child over it"
    );
}
