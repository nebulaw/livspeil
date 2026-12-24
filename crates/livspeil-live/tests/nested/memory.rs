// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Video memory that runs out for one window (D109, A76), on this
//! machine's GPU, and the window keeps what it had. The fault (`MemoryFault`)
//! makes the GPU refuse work for the window inside Live's error scopes (a
//! texture over the device's limits, a validation error), taken for no
//! memory: it stands in for a refused texture allocation, the out-of-memory
//! wgpu 30 survives. Out of memory for an upload, a view or a clear view
//! loses the device on wgpu 30 and ends the session (D107, A82), which
//! these tests cannot show. Case ids are those of `docs/test-plan.md`,
//! section N.

use livspeil_live::nested::MemoryFault;

use super::*;

const ROOT: (u32, u32) = (480, 300);

/// Refuse window 1's content from now until `fail_memory` is called again.
pub(super) fn no_memory_for_window_one() -> Vec<MemoryFault> {
    vec![MemoryFault {
        window: WindowId(1),
        from: Duration::ZERO,
        until: Duration::from_secs(3600),
    }]
}

/// N170: a window whose first picture gets no video memory shows none and
/// the host goes on; once memory is free its next picture shows. Refused
/// again (here an upload: the GPU's refusal of a client's odd buffer, since
/// a real out-of-memory there loses the device), it keeps that picture
/// while its client draws others; when memory is back, a picture that
/// changed only a corner shows whole (the refused upload left the rest of
/// the texture behind).
#[test]
fn n170_a_window_without_video_memory_keeps_its_last_picture() {
    let Some((instance, adapter, device, queue, _)) = gpu() else {
        return;
    };
    let mut fx = fx();
    let mut rig = Rig::new(&fx, (&instance, &adapter, &device, &queue), ROOT);
    rig.fail_memory(no_memory_for_window_one());
    let i = fx.open("no memory");
    let qh = fx.clients[i].queue.handle();
    let refusals = |fx: &Fx| fx.nested.store().borrow().counts().memory_refusals;
    let centre = |shown: &livspeil_ui_host_winit::SurfaceTexture| {
        read_surface_pixel(&device, &queue, &shown.view, ROOT, ROOT.0 / 2, ROOT.1 / 2)
    };
    let whole = (0, 0, ROOT.0 as i32, ROOT.1 as i32);

    for _ in 0..5 {
        assert!(rig.frame(&mut fx).is_none(), "a picture without memory");
    }
    assert!(refusals(&fx) > 0, "the first picture was not refused");

    rig.fail_memory(Vec::new());
    fx.clients[i].client.paint(&qh, whole, |_, _| 150);
    let mut shown = None;
    for _ in 0..5 {
        shown = rig.frame(&mut fx).or(shown);
    }
    let shown = shown.expect("the next picture once memory is free");
    assert_eq!(centre(&shown), [150, 150, 150, 255]);

    rig.fail_memory(no_memory_for_window_one());
    let before = refusals(&fx);
    fx.clients[i].client.paint(&qh, whole, |_, _| 60);
    for _ in 0..5 {
        let kept = rig.frame(&mut fx).expect("the window kept its picture");
        assert_eq!(centre(&kept), [150, 150, 150, 255], "the refused picture");
    }
    assert!(refusals(&fx) > before, "the upload was not refused");

    rig.fail_memory(Vec::new());
    fx.clients[i].client.paint(&qh, (0, 0, 8, 8), |_, _| 60);
    let mut shown = None;
    for _ in 0..5 {
        shown = rig.frame(&mut fx).or(shown);
    }
    let shown = shown.expect("a picture once memory is back");
    assert_eq!(
        centre(&shown),
        [60, 60, 60, 255],
        "only the changed corner was uploaded"
    );
}

const CHILD_OFFSET: (u32, u32) = (24, 18);

/// Composes the window again and returns that picture.
fn composed(fx: &mut Fx, rig: &mut Rig<'_>, what: &str) -> livspeil_ui_host_winit::SurfaceTexture {
    let before = fx.nested.store().borrow().counts().gpu_compositions;
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut shown = None;
    while fx.nested.store().borrow().counts().gpu_compositions <= before {
        assert!(Instant::now() < deadline, "{what}: nothing was composed");
        shown = rig.frame(fx).or(shown);
    }
    shown.expect("a composed picture")
}

/// N171: a child surface (a menu, a video) refused once and never drawn
/// again: while memory is short the window keeps its last picture; once
/// it is free the child shows, though its client commits nothing more (Live
/// asks the Floor for the window's content again).
#[test]
fn n171_a_part_refused_once_shows_once_memory_is_free() {
    const CHILD: (u32, u32) = (32, 20);
    let Some((instance, adapter, device, queue, _)) = gpu() else {
        return;
    };
    let mut fx = fx();
    let mut rig = Rig::new(&fx, (&instance, &adapter, &device, &queue), ROOT);
    let i = fx.open("static child");
    for _ in 0..5 {
        rig.frame(&mut fx);
    }
    let qh = fx.clients[i].queue.handle();
    let pixel = |shown: &livspeil_ui_host_winit::SurfaceTexture, at: (u32, u32)| {
        read_surface_pixel(&device, &queue, &shown.view, ROOT, at.0, at.1)
    };
    let centre = (CHILD_OFFSET.0 + CHILD.0 / 2, CHILD_OFFSET.1 + CHILD.1 / 2);
    let before = rig.frame(&mut fx).expect("the window's picture");
    let root = pixel(&before, centre);

    rig.fail_memory(no_memory_for_window_one());
    let child = fx.clients[i]
        .client
        .create_subsurface(&qh, (CHILD_OFFSET.0 as i32, CHILD_OFFSET.1 as i32))
        .expect("subcompositor");
    fx.clients[i]
        .client
        .draw_subsurface(&child, &qh, CHILD, 220);
    let refusals = |fx: &Fx| fx.nested.store().borrow().counts().memory_refusals;
    let deadline = Instant::now() + Duration::from_secs(5);
    while refusals(&fx) == 0 {
        assert!(Instant::now() < deadline, "the child was not refused");
        let kept = rig.frame(&mut fx).expect("the window kept its picture");
        assert_eq!(pixel(&kept, centre), root, "a child without memory");
    }

    rig.fail_memory(Vec::new());
    let shown = composed(&mut fx, &mut rig, "memory free");
    assert_eq!(pixel(&shown, centre), [220, 220, 220, 255]);
}

/// N172: a child surface that grows while memory is short (its larger
/// texture refused), then its window commits only its root: the child is
/// shown at its new size with its new picture, never its old texture
/// stretched or blank.
#[test]
fn n172_a_part_refused_while_it_grows_is_not_shown_stale() {
    const SMALL: (u32, u32) = (32, 20);
    const LARGE: (u32, u32) = (96, 60);
    let Some((instance, adapter, device, queue, _)) = gpu() else {
        return;
    };
    let mut fx = fx();
    let mut rig = Rig::new(&fx, (&instance, &adapter, &device, &queue), ROOT);
    let i = fx.open("growing child");
    for _ in 0..5 {
        rig.frame(&mut fx);
    }
    let qh = fx.clients[i].queue.handle();
    let pixel = |shown: &livspeil_ui_host_winit::SurfaceTexture, at: (u32, u32)| {
        read_surface_pixel(&device, &queue, &shown.view, ROOT, at.0, at.1)
    };
    let child = fx.clients[i]
        .client
        .create_subsurface(&qh, (CHILD_OFFSET.0 as i32, CHILD_OFFSET.1 as i32))
        .expect("subcompositor");
    fx.clients[i]
        .client
        .draw_subsurface(&child, &qh, SMALL, 220);
    composed(&mut fx, &mut rig, "small child");

    rig.fail_memory(no_memory_for_window_one());
    fx.clients[i]
        .client
        .draw_subsurface(&child, &qh, LARGE, 140);
    let refusals = |fx: &Fx| fx.nested.store().borrow().counts().memory_refusals;
    let deadline = Instant::now() + Duration::from_secs(5);
    while refusals(&fx) == 0 {
        assert!(
            Instant::now() < deadline,
            "the larger child was not refused"
        );
        rig.frame(&mut fx);
    }

    rig.fail_memory(Vec::new());
    let whole = (0, 0, ROOT.0 as i32, ROOT.1 as i32);
    fx.clients[i].client.paint(&qh, whole, |_, _| 60);
    // Past the small child's corner, inside the large one's.
    let past = (CHILD_OFFSET.0 + LARGE.0 - 8, CHILD_OFFSET.1 + LARGE.1 - 8);
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        assert!(Instant::now() < deadline, "the grown child never showed");
        if let Some(shown) = rig.frame(&mut fx)
            && pixel(&shown, (8, 8)) == [60, 60, 60, 255]
        {
            assert_eq!(
                pixel(&shown, past),
                [140, 140, 140, 255],
                "the root's new picture with the child's old one"
            );
            break;
        }
    }
}

/// N173: a GPU buffer (DMA-BUF) whose import the GPU refuses: the window
/// keeps the buffer it showed, the refused one goes back to its client, and
/// once memory is free the client's next commit of the same wl_buffer shows
/// (the Floor sends a buffer's planes with its first commit only, so Live
/// keeps them for the next try). The Floor does not send again a buffer
/// Live gave back, so it heals with that commit.
#[test]
fn n173_a_refused_gpu_buffer_keeps_the_last_one_until_the_next_commit() {
    use std::os::fd::AsFd;
    const XRGB: u32 = 0x3432_5258;
    let Some((instance, adapter, device, queue, render_node_dev)) = gpu() else {
        return;
    };
    let Some(node) = render_node(render_node_dev) else {
        eprintln!("SKIPPING: no render node");
        return;
    };
    let Ok(gbm) = gbm::Device::new(node) else {
        eprintln!("SKIPPING: no GBM");
        return;
    };
    let mut fx = fx();
    let mut rig = Rig::new(&fx, (&instance, &adapter, &device, &queue), ROOT);
    // Releases go out at once, as the session's GPU poller can send them
    // before Live's next message: a release never waits for a resend.
    let poller = device.clone();
    rig.poll_completions_with(move || {
        let _ = poller.poll(wgpu::PollType::wait_indefinitely());
    });
    let i = fx.open("gpu buffers");
    for _ in 0..5 {
        rig.frame(&mut fx);
    }
    let buffer = |grey: u8| {
        let mut bo = gbm
            .create_buffer_object::<()>(
                ROOT.0,
                ROOT.1,
                gbm::Format::Xrgb8888,
                gbm::BufferObjectFlags::LINEAR,
            )
            .expect("gbm buffer");
        fill_dmabuf(&mut bo, ROOT, [grey, grey, grey, 255]);
        bo
    };
    let commit = |fx: &mut Fx, bo: &gbm::BufferObject<()>| {
        let fd = bo.fd().expect("fd");
        let qh = fx.clients[i].queue.handle();
        fx.clients[i]
            .client
            .attach_dmabuf_with_frame(
                &qh,
                fd.as_fd(),
                ROOT.0 as i32,
                ROOT.1 as i32,
                bo.stride(),
                XRGB,
                u64::from(bo.modifier()),
            )
            .expect("dmabuf")
    };
    let centre = |shown: &livspeil_ui_host_winit::SurfaceTexture| {
        read_surface_pixel(&device, &queue, &shown.view, ROOT, ROOT.0 / 2, ROOT.1 / 2)
    };
    let shows = |fx: &mut Fx, rig: &mut Rig<'_>, grey: u8, what: &str| {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            assert!(Instant::now() < deadline, "{what}: never shown");
            if rig
                .frame(fx)
                .is_some_and(|shown| centre(&shown) == [grey, grey, grey, 255])
            {
                return;
            }
        }
    };
    let (a, b) = (buffer(150), buffer(60));
    let _first = commit(&mut fx, &a);
    shows(&mut fx, &mut rig, 150, "the first buffer");

    rig.fail_memory(no_memory_for_window_one());
    let second = commit(&mut fx, &b);
    let refusals = |fx: &Fx| fx.nested.store().borrow().counts().memory_refusals;
    let deadline = Instant::now() + Duration::from_secs(5);
    while refusals(&fx) == 0 {
        assert!(
            Instant::now() < deadline,
            "the second buffer was not refused"
        );
        let kept = rig.frame(&mut fx).expect("the window kept its buffer");
        assert_eq!(
            centre(&kept),
            [150, 150, 150, 255],
            "a buffer without memory"
        );
    }

    let back = wayland_client::Proxy::id(&second);
    let deadline = Instant::now() + Duration::from_secs(5);
    while !fx.client(i).released.contains(&back) {
        assert!(
            Instant::now() < deadline,
            "the refused buffer never went back"
        );
        rig.frame(&mut fx);
    }

    // The same wl_buffer again, as a swapchain does: the Floor sent its
    // planes with the first commit only.
    rig.fail_memory(Vec::new());
    fx.clients[i]
        .client
        .attach(&second, ROOT.0 as i32, ROOT.1 as i32);
    shows(&mut fx, &mut rig, 60, "the refused buffer committed again");
}

/// N174: a child surface refused, and the window's resend refused too,
/// while its window commits its root every frame (a client drawing at the
/// refresh rate): once memory is free the child shows, though a frame of
/// the window always waits and the child's `Keep` finds nothing.
#[test]
fn n174_a_part_refused_while_the_root_draws_every_frame_shows_once_memory_is_free() {
    const CHILD: (u32, u32) = (32, 20);
    let Some((instance, adapter, device, queue, _)) = gpu() else {
        return;
    };
    let mut fx = fx();
    let mut rig = Rig::new(&fx, (&instance, &adapter, &device, &queue), ROOT);
    let i = fx.open("busy root");
    for _ in 0..5 {
        rig.frame(&mut fx);
    }
    let qh = fx.clients[i].queue.handle();
    let whole = (0, 0, ROOT.0 as i32, ROOT.1 as i32);
    let pixel = |shown: &livspeil_ui_host_winit::SurfaceTexture, at: (u32, u32)| {
        read_surface_pixel(&device, &queue, &shown.view, ROOT, at.0, at.1)
    };
    let centre = (CHILD_OFFSET.0 + CHILD.0 / 2, CHILD_OFFSET.1 + CHILD.1 / 2);

    rig.fail_memory(no_memory_for_window_one());
    let child = fx.clients[i]
        .client
        .create_subsurface(&qh, (CHILD_OFFSET.0 as i32, CHILD_OFFSET.1 as i32))
        .expect("subcompositor");
    fx.clients[i]
        .client
        .draw_subsurface(&child, &qh, CHILD, 220);
    let refusals = |fx: &Fx| fx.nested.store().borrow().counts().memory_refusals;
    let deadline = Instant::now() + Duration::from_secs(5);
    while refusals(&fx) == 0 {
        assert!(Instant::now() < deadline, "the child was not refused");
        fx.clients[i].client.paint(&qh, whole, |_, _| 60);
        fx.step();
        rig.frame(&mut fx);
    }
    // A moment without commits once the first wait is over: the window is
    // asked for again, and that resend is refused too (still no memory).
    std::thread::sleep(Duration::from_millis(150));
    fx.step();
    rig.frame(&mut fx);
    for _ in 0..10 {
        fx.clients[i].client.paint(&qh, whole, |_, _| 60);
        fx.step();
        rig.frame(&mut fx);
    }
    assert!(refusals(&fx) > 1, "the resent child was not refused");

    rig.fail_memory(Vec::new());
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        assert!(Instant::now() < deadline, "the child never showed");
        fx.clients[i].client.paint(&qh, whole, |_, _| 60);
        fx.step();
        if rig
            .frame(&mut fx)
            .is_some_and(|shown| pixel(&shown, centre) == [220, 220, 220, 255])
        {
            break;
        }
    }
}
