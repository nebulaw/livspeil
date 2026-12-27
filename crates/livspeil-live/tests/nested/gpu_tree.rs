// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! A window whose root and children are client DMA-BUFs, composed as one
//! tree on this machine's GPU: when the buffers go back to their client
//! (R04), and how each format's bytes are read (R09). Skipped (said) without a Vulkan device that imports DMA-BUFs or
//! GBM on its render node. Case ids are those of `docs/test-plan.md`,
//! section N.

use std::os::fd::AsFd;

use livspeil_gpu_interop::{ABGR8888, ARGB8888, XBGR8888, XRGB8888};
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
        read_surface_pixel(&gpu.device, &gpu.queue, output, ROOT, centre.0, centre.1)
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

/// A window with a page, a surface of its own, both drawn by the client's GPU:
/// what N266 to N268 start from.
struct Paged<'g> {
    gpu: &'g GbmGpu,
    fx: Fx,
    rig: Rig<'g>,
    page: WlSurface,
    /// What the client drew: kept, as it may still be read.
    drawn: Vec<gbm::BufferObject<()>>,
}

const RED: [u8; 4] = [0, 0, 255, 255];
const GREEN: [u8; 4] = [0, 255, 0, 255];
const BLUE: [u8; 4] = [255, 0, 0, 255];
const PAGE: (i32, i32) = (24, 18);
/// A place in the page, and one beside it.
const IN_PAGE: (u32, u32) = (80, 60);
const BESIDE: (u32, u32) = (400, 200);

impl<'g> Paged<'g> {
    /// The window red, its page green, both seen.
    fn new(gpu: &'g GbmGpu) -> Self {
        let mut fx = fx_without_xwayland();
        let mut rig = gpu.rig(&fx, ROOT);
        let i = fx.open("paged");
        // It draws itself for its first sizes.
        for _ in 0..10 {
            rig.frame(&mut fx);
        }
        let qh = fx.clients[i].queue.handle();
        let page = fx.clients[i].client.create_subsurface(&qh, PAGE);
        let page = page.expect("subsurface");
        let mut paged = Paged {
            gpu,
            fx,
            rig,
            page,
            drawn: Vec::new(),
        };
        paged.draw_window(RED);
        paged.draw_page(GREEN);
        paged.until("both", |seen| seen == [RED, GREEN]);
        paged
    }

    fn draw_window(&mut self, colour: [u8; 4]) {
        let bo = self.gpu.buffer(ROOT, gbm::Format::Argb8888, colour);
        attach(&mut self.fx, 0, None, &bo, ARGB8888);
        self.drawn.push(bo);
    }

    /// Drawn without alpha, so that the screen can show it as it is.
    fn draw_opaque_window(&mut self, colour: [u8; 4]) {
        let bo = self.gpu.buffer(ROOT, gbm::Format::Xrgb8888, colour);
        attach(&mut self.fx, 0, None, &bo, XRGB8888);
        self.drawn.push(bo);
    }

    fn draw_page(&mut self, colour: [u8; 4]) {
        self.draw_page_at(CHILD, colour);
    }

    fn draw_page_at(&mut self, size: (u32, u32), colour: [u8; 4]) {
        let bo = self.gpu.buffer(size, gbm::Format::Argb8888, colour);
        attach(&mut self.fx, 0, Some(&self.page), &bo, ARGB8888);
        self.drawn.push(bo);
    }

    fn take_off(&mut self) {
        self.fx.clients[0].client.take_off(&self.page);
    }

    fn put_back(&mut self) {
        let qh = self.fx.clients[0].queue.handle();
        self.fx.clients[0].client.put_back(&qh, &self.page, PAGE);
    }

    /// The Floor and Live's store hear the client, and nothing is drawn.
    fn hear(&mut self) {
        for _ in 0..10 {
            self.fx.step();
        }
    }

    /// Draw until the window, beside its page and in it, is as asked.
    fn until(&mut self, what: &str, there: impl Fn([[u8; 4]; 2]) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(3);
        let mut seen = None;
        while !seen.is_some_and(&there) {
            assert!(Instant::now() < deadline, "never came: {what}; {seen:?}");
            let shown = self.rig.frame(&mut self.fx);
            seen = shown.map(|shown| [BESIDE, IN_PAGE].map(|at| self.rig.pixel(&shown, ROOT, at)));
        }
    }

    fn refusals(&self) -> u64 {
        self.fx.nested.store().borrow().counts().memory_refusals
    }

    fn failures(&self) -> u64 {
        self.fx
            .nested
            .store()
            .borrow()
            .counts()
            .composition_failures
    }
}

/// N266 (A123): a page is taken off its window and put back without being
/// drawn again: it is as it was. Its client has the buffer back, so only Live
/// has the picture, and it is Live's to keep.
#[test]
fn n266_a_page_taken_off_and_put_back_is_there_again() {
    let Some(gpu) = GbmGpu::new() else {
        return;
    };
    let mut paged = Paged::new(&gpu);
    paged.take_off();
    paged.until("the window alone", |seen| seen == [RED, RED]);
    paged.put_back();
    paged.until("the page again", |seen| seen == [RED, GREEN]);
    // The window drawn anew meanwhile, alone.
    paged.take_off();
    paged.draw_window(BLUE);
    paged.until("the window anew", |seen| seen == [BLUE, BLUE]);
    paged.put_back();
    paged.until("the page over it", |seen| seen == [BLUE, GREEN]);
    // The window on the screen as it is, without Live drawing it.
    paged.take_off();
    paged.until("the window alone", |seen| seen == [BLUE, BLUE]);
    paged.draw_opaque_window(RED);
    paged.hear();
    let surface = livspeil_ui_core::SurfaceId(1);
    assert!(paged.rig.scanout(surface, ROOT).is_some());
    paged.put_back();
    paged.until("the page again", |seen| seen == [RED, GREEN]);
    paged.draw_window(BLUE);
    paged.until("both", |seen| seen == [BLUE, GREEN]);
    // And all that before Live drew the page's last picture.
    paged.draw_page(RED);
    paged.hear();
    paged.take_off();
    paged.hear();
    paged.put_back();
    paged.until("the page's last picture", |seen| seen == [BLUE, RED]);
    assert_eq!(paged.failures(), 0);
}

/// N271 (A123, D109): the GPU has no memory for another surface of the window.
/// The page, whose only picture is Live's, is seen all along.
#[test]
fn n271_a_refused_surface_does_not_take_the_page_with_it() {
    let Some(gpu) = GbmGpu::new() else {
        return;
    };
    let mut paged = Paged::new(&gpu);
    paged.rig.fail_memory(memory::no_memory_for_window_one());
    let qh = paged.fx.clients[0].queue.handle();
    let client = &mut paged.fx.clients[0].client;
    let at = (BESIDE.0 as i32 - 10, BESIDE.1 as i32 - 10);
    let other = client.create_subsurface(&qh, at).expect("subsurface");
    client.draw_subsurface(&other, &qh, (32, 20), 220);
    // Longer than the first asks for what was refused.
    let short = Instant::now() + Duration::from_millis(500);
    while Instant::now() < short {
        paged.until("the window as it was", |_| true);
        paged.until("the window as it was", |seen| seen == [RED, GREEN]);
    }
    assert!(paged.refusals() > 0, "nothing was refused");
    paged.rig.fail_memory(Vec::new());
    let other = [220, 220, 220, 255];
    paged.until("the other too", |seen| seen == [other, GREEN]);
}

/// N272 (A123): a page is refused memory when it is off its window already:
/// the window is shown without it.
#[test]
fn n272_a_page_off_its_window_does_not_hold_it_up() {
    let Some(gpu) = GbmGpu::new() else {
        return;
    };
    let mut paged = Paged::new(&gpu);
    paged.draw_page_at((160, 100), BLUE);
    paged.hear();
    paged.take_off();
    paged.hear();
    paged.rig.fail_memory(memory::no_memory_for_window_one());
    paged.until("the window alone", |seen| seen == [RED, RED]);
    assert!(paged.refusals() > 0, "nothing was refused");
    paged.rig.fail_memory(Vec::new());
    paged.put_back();
    paged.draw_page(GREEN);
    paged.until("the page again", |seen| seen == [RED, GREEN]);
}

/// N276 (A123): a buffer that Live imported is committed once more and destroyed
/// before Live draws it, as when a swapchain is made again. It is shown, drawn by
/// Live or on the screen as it is.
#[test]
fn n276_a_buffer_destroyed_after_its_last_commit_is_shown_both_ways() {
    let Some(gpu) = GbmGpu::new() else {
        return;
    };
    for on_the_screen in [false, true] {
        let mut fx = fx_without_xwayland();
        let mut rig = gpu.rig(&fx, ROOT);
        let i = fx.open("last commit");
        for _ in 0..10 {
            rig.frame(&mut fx);
        }
        let window = WindowId(1);
        let mut shown = |fx: &mut Fx| {
            for _ in 0..10 {
                fx.step();
            }
            let surface = livspeil_ui_core::SurfaceId(1);
            if on_the_screen {
                assert!(rig.scanout(surface, ROOT).is_some(), "not on the screen");
            } else {
                rig.frame(fx);
            }
            let commit = fx.nested.store().borrow().showing_commit(window);
            commit.expect("a buffer is shown")
        };
        let [first, second] = [RED, GREEN].map(|c| gpu.buffer(ROOT, gbm::Format::Xrgb8888, c));
        let buffer = attach(&mut fx, i, None, &first, XRGB8888);
        let (id, before) = shown(&mut fx);
        attach(&mut fx, i, None, &second, XRGB8888);
        assert_ne!(shown(&mut fx).0, id);
        let (width, height) = (ROOT.0 as i32, ROOT.1 as i32);
        fx.clients[i].client.attach(&buffer, width, height);
        for _ in 0..10 {
            fx.step();
        }
        buffer.destroy();
        let (last, commit) = shown(&mut fx);
        assert_eq!(last, id, "on the screen: {on_the_screen}");
        assert!(commit > before);
    }
}

/// N267 (A123): what a page draws while it is off its window is there when it
/// is put back; one that then shows nothing is not.
#[test]
fn n267_a_page_drawn_while_it_is_off_its_window_is_not_lost() {
    let Some(gpu) = GbmGpu::new() else {
        return;
    };
    let mut paged = Paged::new(&gpu);
    paged.take_off();
    paged.draw_page(BLUE);
    paged.until("the window alone", |seen| seen == [RED, RED]);
    paged.put_back();
    paged.until("what the page drew", |seen| seen == [RED, BLUE]);
    paged.take_off();
    paged.fx.clients[0].client.unmap_subsurface(&paged.page);
    paged.hear();
    paged.put_back();
    paged.draw_window(GREEN);
    paged.until("no page", |seen| seen == [GREEN, GREEN]);
    assert_eq!(paged.failures(), 0);
}

/// N268 (A123): Live's pictures are lost (another GPU device), and the page's
/// buffer went back to its client long ago. The window goes on without the
/// page, and has it again when the page is next drawn.
#[test]
fn n268_a_window_goes_on_without_a_page_whose_picture_is_lost() {
    let Some(gpu) = GbmGpu::new() else {
        return;
    };
    let mut paged = Paged::new(&gpu);
    paged.rig = gpu.rig(&paged.fx, ROOT);
    paged.draw_window(BLUE);
    paged.until("the window goes on", |seen| seen == [BLUE, BLUE]);
    paged.draw_window(RED);
    paged.until("and on", |seen| seen == [RED, RED]);
    paged.draw_page(GREEN);
    paged.until("the page again", |seen| seen == [RED, GREEN]);
}
