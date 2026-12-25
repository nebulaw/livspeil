// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! One crop rule (A02): Live has the whole of what an app drew, so a commit
//! that only changes which part of it is the window shows the right pixels.

use super::*;

const WHOLE: (u32, u32) = (480, 300);
/// What the app draws: this grey left of the middle, that one right of it.
const LEFT: u8 = 50;
const RIGHT: u8 = 200;

fn halves(x: i32, _: i32) -> u8 {
    if x < 240 { LEFT } else { RIGHT }
}

fn grey(level: u8) -> [u8; 4] {
    [level, level, level, 255]
}

/// Draw host frames until the window is `size` on the desktop and shows a
/// picture, and read `at` in it.
fn pixel_at(
    fx: &mut Fx,
    rig: &mut Rig<'_>,
    gpu: (&wgpu::Device, &wgpu::Queue),
    size: (u32, u32),
    at: (u32, u32),
) -> [u8; 4] {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        // Asked first: the frame drawn now is the newest that came before it.
        let is_size = fx.nested.store().borrow().size(WindowId(1)) == Some(size);
        if let Some(shown) = rig.frame(fx).filter(|_| is_size) {
            return read_surface_pixel(gpu.0, gpu.1, &shown, size, at.0, at.1);
        }
        assert!(Instant::now() < deadline, "never shown at {size:?}");
    }
}

/// Until the app drew for the sizes it is told as it opens.
fn settle(fx: &mut Fx, rig: &mut Rig<'_>) {
    for _ in 0..5 {
        rig.frame(fx);
    }
}

/// N212 (A02): an app in shared memory changes its window geometry without
/// drawing: another part of the picture Live has is shown, then all of it
/// again, and nothing is uploaded. Alone, and with a child surface.
#[test]
fn n212_a_new_geometry_without_a_buffer_shows_the_right_part() {
    let Some((instance, adapter, device, queue, _)) = gpu() else {
        return;
    };
    for with_child in [false, true] {
        let mut fx = fx();
        let mut rig = Rig::new(&fx, (&instance, &adapter, &device, &queue), WHOLE);
        let gpu = (&device, &queue);
        let i = fx.open("crop");
        settle(&mut fx, &mut rig);
        let qh = fx.clients[i].queue.handle();
        if with_child {
            let client = &mut fx.clients[i].client;
            let child = client.create_subsurface(&qh, (300, 200)).expect("child");
            client.draw_subsurface(&child, &qh, (32, 20), 120);
        }
        let client = &mut fx.clients[i].client;
        client.paint(&qh, (0, 0, 480, 300), halves);
        let deadline = Instant::now() + Duration::from_secs(5);
        while pixel_at(&mut fx, &mut rig, gpu, WHOLE, (470, 8)) != grey(RIGHT) {
            assert!(Instant::now() < deadline, "the picture never came");
        }
        assert_eq!(pixel_at(&mut fx, &mut rig, gpu, WHOLE, (8, 8)), grey(LEFT));
        let uploaded = |fx: &Fx| fx.nested.store().borrow().counts().shm_upload_bytes;
        let before = uploaded(&fx);

        let half = (240, 300);
        fx.clients[i].client.set_geometry(240, 0, half.0, half.1);
        fx.clients[i].client.commit_surface_state();
        let pixel = pixel_at(&mut fx, &mut rig, gpu, half, (8, 8));
        assert_eq!(pixel, grey(RIGHT), "with a child: {with_child}");

        fx.clients[i].client.set_geometry(0, 0, WHOLE.0, WHOLE.1);
        fx.clients[i].client.commit_surface_state();
        for (at, level) in [((8, 8), LEFT), ((470, 8), RIGHT)] {
            let pixel = pixel_at(&mut fx, &mut rig, gpu, WHOLE, at);
            assert_eq!(
                pixel,
                grey(level),
                "whole again, with a child: {with_child}"
            );
        }
        assert_eq!(uploaded(&fx), before, "nothing new was drawn");
        assert_eq!(fx.nested.store().borrow().counts().composition_failures, 0);
    }
}

/// N213 (A02): a window whose shadow lies outside its geometry changes a few
/// pixels: they are shown in their place in the window, and only they are
/// uploaded.
#[test]
fn n213_damage_in_a_window_with_a_shadow_is_all_that_is_uploaded() {
    const INSIDE: (u32, u32) = (440, 276);
    let Some((instance, adapter, device, queue, _)) = gpu() else {
        return;
    };
    let mut fx = fx();
    let mut rig = Rig::new(&fx, (&instance, &adapter, &device, &queue), INSIDE);
    let gpu = (&device, &queue);
    let i = fx.open("shadow");
    settle(&mut fx, &mut rig);
    let qh = fx.clients[i].queue.handle();
    fx.clients[i]
        .client
        .set_geometry(20, 12, INSIDE.0, INSIDE.1);
    fx.clients[i].client.paint(&qh, (0, 0, 480, 300), halves);
    let deadline = Instant::now() + Duration::from_secs(5);
    while pixel_at(&mut fx, &mut rig, gpu, INSIDE, (430, 8)) != grey(RIGHT) {
        assert!(Instant::now() < deadline, "the picture never came");
    }
    let uploaded = |fx: &Fx| fx.nested.store().borrow().counts().shm_upload_bytes;
    let before = uploaded(&fx);
    let damage = (30, 20, 4, 4);
    fx.clients[i].client.paint(&qh, damage, |x, y| {
        let changed = (30..34).contains(&x) && (20..24).contains(&y);
        if changed { 255 } else { halves(x, y) }
    });
    let deadline = Instant::now() + Duration::from_secs(5);
    while pixel_at(&mut fx, &mut rig, gpu, INSIDE, (11, 9)) != grey(255) {
        assert!(Instant::now() < deadline, "the change never came");
    }
    for at in [(8, 9), (15, 9)] {
        assert_eq!(pixel_at(&mut fx, &mut rig, gpu, INSIDE, at), grey(LEFT));
    }
    assert_eq!(uploaded(&fx) - before, 4 * 4 * 4);
}

const XRGB: u32 = 0x3432_5258;

/// A GPU buffer of `size` whose pixels are `level(x)`, their unused byte
/// `alpha`, and a `wl_buffer` of it.
fn gpu_buffer(
    gbm: &gbm::Device<File>,
    app: &mut App1,
    size: (u32, u32),
    alpha: u8,
    level: impl Fn(usize) -> u8,
) -> (
    gbm::BufferObject<()>,
    wayland_client::protocol::wl_buffer::WlBuffer,
) {
    use std::os::fd::AsFd;
    let flags = gbm::BufferObjectFlags::LINEAR;
    let mut bo = gbm
        .create_buffer_object::<()>(size.0, size.1, gbm::Format::Xrgb8888, flags)
        .expect("gbm buffer");
    bo.map_mut(0, 0, size.0, size.1, |map| {
        let stride = map.stride() as usize;
        for row in map.buffer_mut().chunks_mut(stride) {
            for (x, pixel) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                *pixel = [level(x), level(x), level(x), alpha];
            }
        }
    })
    .expect("mapped");
    let fd = bo.fd().expect("fd");
    let (w, h) = (size.0.cast_signed(), size.1.cast_signed());
    let modifier = u64::from(bo.modifier());
    let qh = app.queue.handle();
    let buffer = app
        .client
        .dmabuf_buffer(&qh, fd.as_fd(), w, h, bo.stride(), XRGB, modifier);
    (bo, buffer.expect("dmabuf buffer"))
}

/// N215 (A02): a child's new GPU buffer, larger than the one shown, is gone
/// before the Floor could send it. The child stays as it was, and the window
/// goes on showing what is drawn in it.
#[test]
fn n215_a_child_whose_new_buffer_is_gone_does_not_stop_its_window() {
    let Some((instance, adapter, device, queue, dev)) = gpu() else {
        return;
    };
    let Some(Ok(gbm)) = render_node(dev).map(gbm::Device::new) else {
        eprintln!("SKIPPING: no GBM");
        return;
    };
    let mut fx = fx();
    let mut rig = Rig::new(&fx, (&instance, &adapter, &device, &queue), WHOLE);
    let gpu = (&device, &queue);
    let i = fx.open("child");
    settle(&mut fx, &mut rig);
    let qh = fx.clients[i].queue.handle();
    let client = &mut fx.clients[i].client;
    let child = client.create_subsurface(&qh, (24, 18)).expect("child");
    let (_small, buffer) = gpu_buffer(&gbm, &mut fx.clients[i], (64, 64), 0, |_| 220);
    fx.clients[i].client.attach_to(&child, &buffer, 64, 64);
    let inside = (30, 30);
    let deadline = Instant::now() + Duration::from_secs(5);
    while pixel_at(&mut fx, &mut rig, gpu, WHOLE, inside) != grey(220) {
        assert!(Instant::now() < deadline, "the child never came");
    }

    let (_large, buffer) = gpu_buffer(&gbm, &mut fx.clients[i], (128, 128), 0, |_| 140);
    fx.clients[i].client.attach_to(&child, &buffer, 128, 128);
    buffer.destroy();
    let whole = (0, 0, 480, 300);
    fx.clients[i].client.paint(&qh, whole, |_, _| 60);
    let deadline = Instant::now() + Duration::from_secs(5);
    while pixel_at(&mut fx, &mut rig, gpu, WHOLE, (300, 200)) != grey(60) {
        assert!(Instant::now() < deadline, "the window stopped");
    }
    assert_eq!(pixel_at(&mut fx, &mut rig, gpu, WHOLE, inside), grey(220));
    assert_eq!(fx.nested.store().borrow().counts().composition_failures, 0);
}

/// N216 (A02, A76): no video memory for a lone window's next picture, which has
/// the same size on the desktop but another scale: each host frame shows the
/// picture before, none the placeholder.
#[test]
fn n216_a_refused_picture_with_another_crop_leaves_the_last_one() {
    let Some((instance, adapter, device, queue, _)) = gpu() else {
        return;
    };
    let mut fx = fx();
    let mut rig = Rig::new(&fx, (&instance, &adapter, &device, &queue), WHOLE);
    let i = fx.open("refused");
    settle(&mut fx, &mut rig);
    let qh = fx.clients[i].queue.handle();
    fx.clients[i].client.paint(&qh, (0, 0, 480, 300), halves);
    let gpu = (&device, &queue);
    let deadline = Instant::now() + Duration::from_secs(5);
    while pixel_at(&mut fx, &mut rig, gpu, WHOLE, (8, 8)) != grey(LEFT) {
        assert!(Instant::now() < deadline, "the picture never came");
    }
    rig.fail_memory(memory::no_memory_for_window_one());
    fx.clients[i].client.draw_scaled(&qh, (960, 600), 2, None);
    let refusals = |fx: &Fx| fx.nested.store().borrow().counts().memory_refusals;
    let deadline = Instant::now() + Duration::from_secs(5);
    while refusals(&fx) == 0 {
        assert!(Instant::now() < deadline, "never refused");
        let shown = rig.frame(&mut fx).expect("the window kept its picture");
        let pixel = read_surface_pixel(&device, &queue, &shown, WHOLE, 8, 8);
        assert_eq!(pixel, grey(LEFT));
    }
}

/// N217 (A02): a lone window shows a GPU buffer as it is, then sets a geometry
/// without a new one: that part of the buffer is shown, never the whole of it
/// squeezed, and the screen is not given the buffer; then all of it again.
#[test]
fn n217_a_new_geometry_cuts_the_gpu_buffer_shown() {
    let Some((instance, adapter, device, queue, dev)) = gpu() else {
        return;
    };
    let Some(Ok(gbm)) = render_node(dev).map(gbm::Device::new) else {
        eprintln!("SKIPPING: no GBM");
        return;
    };
    let mut fx = fx();
    let mut rig = Rig::new(&fx, (&instance, &adapter, &device, &queue), WHOLE);
    let gpu = (&device, &queue);
    let i = fx.open("gpu");
    settle(&mut fx, &mut rig);
    let level = |x| if x < 240 { LEFT } else { RIGHT };
    let (_bo, buffer) = gpu_buffer(&gbm, &mut fx.clients[i], WHOLE, 255, level);
    fx.clients[i].client.attach(&buffer, 480, 300);
    let deadline = Instant::now() + Duration::from_secs(5);
    while pixel_at(&mut fx, &mut rig, gpu, WHOLE, (8, 8)) != grey(LEFT) {
        assert!(Instant::now() < deadline, "the buffer never came");
    }
    let surface = livspeil_ui_core::SurfaceId(1);
    assert!(rig.scanout_eligible(surface, WHOLE));

    let half = (240, 300);
    fx.clients[i].client.set_geometry(240, 0, half.0, half.1);
    fx.clients[i].client.commit_surface_state();
    let pixel = pixel_at(&mut fx, &mut rig, gpu, half, (8, 8));
    assert_eq!(pixel, grey(RIGHT));
    assert!(!rig.scanout_eligible(surface, WHOLE), "it is cut");

    fx.clients[i].client.set_geometry(0, 0, WHOLE.0, WHOLE.1);
    fx.clients[i].client.commit_surface_state();
    let pixel = pixel_at(&mut fx, &mut rig, gpu, WHOLE, (8, 8));
    assert_eq!(pixel, grey(LEFT));
    assert!(rig.scanout_eligible(surface, WHOLE));
}

/// N234 (A97): a lone window whose GPU buffer was cut from the start, as an
/// app's with a shadow of its own is, sets another geometry of the same size
/// without a new buffer: the other part is shown. Live has made no texture for
/// it, and the screen is not given a buffer that is cut.
#[test]
fn n234_a_new_geometry_moves_the_cut_in_the_gpu_buffer_shown() {
    let Some((instance, adapter, device, queue, dev)) = gpu() else {
        return;
    };
    let Some(Ok(gbm)) = render_node(dev).map(gbm::Device::new) else {
        eprintln!("SKIPPING: no GBM");
        return;
    };
    let mut fx = fx();
    let mut rig = Rig::new(&fx, (&instance, &adapter, &device, &queue), WHOLE);
    let gpu = (&device, &queue);
    let i = fx.open("shadowed");
    settle(&mut fx, &mut rig);
    let half = (240, 300);
    let level = |x| if x < 240 { LEFT } else { RIGHT };
    let (_bo, buffer) = gpu_buffer(&gbm, &mut fx.clients[i], WHOLE, 255, level);
    fx.clients[i].client.set_geometry(240, 0, half.0, half.1);
    fx.clients[i].client.attach(&buffer, 480, 300);
    let deadline = Instant::now() + Duration::from_secs(5);
    while pixel_at(&mut fx, &mut rig, gpu, half, (8, 8)) != grey(RIGHT)
        || fx.nested.store().borrow().shows_gpu(WindowId(1)).is_none()
    {
        assert!(Instant::now() < deadline, "the buffer never came");
    }
    for (x, level) in [(0, LEFT), (240, RIGHT)] {
        fx.clients[i].client.set_geometry(x, 0, half.0, half.1);
        fx.clients[i].client.commit_surface_state();
        let deadline = Instant::now() + Duration::from_secs(5);
        while pixel_at(&mut fx, &mut rig, gpu, half, (8, 8)) != grey(level) {
            assert!(Instant::now() < deadline, "the part from {x} never came");
        }
    }
    let surface = livspeil_ui_core::SurfaceId(1);
    assert!(!rig.scanout_eligible(surface, half) && !rig.scanout_eligible(surface, WHOLE));
    let resident = fx.nested.store().borrow().counts().resident_texture_bytes;
    assert_eq!(resident, 0, "drawn from the app's own buffer");
}

/// N218 (A02): a lone window gets a child below it whose buffer the GPU cannot
/// import, in the frame that also changes the window; the child's next buffer
/// is good. What changed in the window meanwhile is shown.
#[test]
fn n218_what_came_with_a_part_that_failed_is_not_lost() {
    use std::os::fd::AsFd;
    let Some((instance, adapter, device, queue, _)) = gpu() else {
        return;
    };
    let mut fx = fx();
    let mut rig = Rig::new(&fx, (&instance, &adapter, &device, &queue), WHOLE);
    let gpu = (&device, &queue);
    let i = fx.open("failing child");
    settle(&mut fx, &mut rig);
    let qh = fx.clients[i].queue.handle();
    let client = &mut fx.clients[i].client;
    let child = client.create_subsurface(&qh, (24, 18)).expect("child");
    let surface = client.window_surface();
    // Not a DMA-BUF at all.
    let file = tempfile::tempfile().expect("a file");
    file.set_len(64 * 64 * 4).expect("its size");
    let buffer = client.dmabuf_buffer(&qh, file.as_fd(), 64, 64, 256, XRGB, 0);
    client.attach_to(&child, &buffer.expect("dmabuf buffer"), 64, 64);
    client.paint(&qh, (300, 200, 20, 20), |_, _| 60);
    let refused = |fx: &Fx| fx.nested.store().borrow().counts().refused;
    let deadline = Instant::now() + Duration::from_secs(5);
    while refused(&fx) == 0 {
        assert!(Instant::now() < deadline, "never refused");
        rig.frame(&mut fx);
    }
    let client = &mut fx.clients[i].client;
    client.draw_subsurface(&child, &qh, (32, 20), 220);
    surface.commit();
    let deadline = Instant::now() + Duration::from_secs(5);
    while pixel_at(&mut fx, &mut rig, gpu, WHOLE, (30, 24)) != grey(220) {
        assert!(Instant::now() < deadline, "the good child never came");
    }
    let changed = pixel_at(&mut fx, &mut rig, gpu, WHOLE, (310, 210));
    assert_eq!(changed, grey(60), "the change was lost");
}

/// N236 (A97): an app that commits one GPU buffer again and again, without
/// waiting for it back, goes on being shown, its window cut or whole: Live gives
/// each commit back when the next one shows. The buffer itself stays held.
#[test]
fn n236_one_gpu_buffer_committed_many_times_does_not_stop_its_window() {
    /// More than the Floor lets Live hold of one buffer.
    const COMMITS: u32 = 40;
    let Some((instance, adapter, device, queue, dev)) = gpu() else {
        return;
    };
    let Some(Ok(gbm)) = render_node(dev).map(gbm::Device::new) else {
        eprintln!("SKIPPING: no GBM");
        return;
    };
    for cut in [true, false] {
        let mut fx = fx();
        let mut rig = Rig::new(&fx, (&instance, &adapter, &device, &queue), WHOLE);
        let i = fx.open("one buffer");
        settle(&mut fx, &mut rig);
        let (_bo, buffer) = gpu_buffer(&gbm, &mut fx.clients[i], WHOLE, 255, |_| 90);
        if cut {
            fx.clients[i].client.set_geometry(20, 12, 440, 276);
        }
        let shown = |fx: &Fx| fx.nested.store().borrow().showing_commit(WindowId(1));
        let mut last = None;
        for n in 0..COMMITS {
            fx.clients[i].client.attach(&buffer, 480, 300);
            let deadline = Instant::now() + Duration::from_secs(2);
            while shown(&fx) == last {
                assert!(
                    Instant::now() < deadline,
                    "cut {cut}: stopped at commit {n}"
                );
                rig.frame(&mut fx);
            }
            last = shown(&fx);
        }
        let id = wayland_client::Proxy::id(&buffer);
        assert!(!fx.client(i).released.contains(&id), "held while shown");
    }
}

/// N237 (A97): a cut shared-memory window draws anew with another geometry of
/// the same size, in one commit with a child whose GPU buffer cannot be
/// imported. The window never shows its new pixels cut as the old ones were.
#[test]
fn n237_a_frame_with_a_broken_child_never_mixes_a_picture_and_a_cut() {
    use std::os::fd::AsFd;
    const HALF: (u32, u32) = (240, 300);
    let Some((instance, adapter, device, queue, _)) = gpu() else {
        return;
    };
    let mut fx = fx();
    let mut rig = Rig::new(&fx, (&instance, &adapter, &device, &queue), WHOLE);
    let gpu = (&device, &queue);
    let i = fx.open("broken child");
    settle(&mut fx, &mut rig);
    let qh = fx.clients[i].queue.handle();
    let client = &mut fx.clients[i].client;
    client.set_geometry(0, 0, HALF.0, HALF.1);
    client.paint(&qh, (0, 0, 480, 300), halves);
    while pixel_at(&mut fx, &mut rig, gpu, HALF, (8, 8)) != grey(LEFT) {}

    // No GPU memory behind it: the import is refused.
    let path = std::env::temp_dir().join(format!("livspeil-n237-{}", std::process::id()));
    let file = File::options()
        .read(true)
        .write(true)
        .create_new(true)
        .open(&path);
    let file = file.expect("a file");
    std::fs::remove_file(&path).expect("unlinked");
    file.set_len(64 * 64 * 4).expect("its length");
    let client = &mut fx.clients[i].client;
    let broken = client.dmabuf_buffer(&qh, file.as_fd(), 64, 64, 64 * 4, XRGB, 0);
    let broken = broken.expect("dmabuf buffer");
    let child = client.create_subsurface(&qh, (24, 100)).expect("child");
    client.attach_to(&child, &broken, 64, 64);
    client.set_geometry(240, 0, HALF.0, HALF.1);
    client.paint(&qh, (0, 0, 480, 300), |x, _| if x < 240 { 90 } else { 130 });

    let failures = |fx: &Fx| fx.nested.store().borrow().counts().composition_failures;
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        assert!(Instant::now() < deadline, "the new picture never came");
        let pixel = pixel_at(&mut fx, &mut rig, gpu, HALF, (8, 8));
        assert_ne!(pixel, grey(90), "the new picture, cut as the old one");
        if pixel == grey(130) {
            break;
        }
    }
    assert!(failures(&fx) > 0, "the child was not refused");
}
