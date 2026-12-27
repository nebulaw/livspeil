// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Menus (XDG popups) drawn over their windows, on this machine's GPU:
//! shared memory and DMA-BUF menus over every kind of page, shadows, a
//! pause, frame callbacks, redraws, direct scanout, the picture store's
//! report, and a menu drawn as Firefox and GTK draw theirs, in a
//! subsurface of the popup surface (A22). Case ids are those of
//! `docs/test-plan.md`, section N.

use super::*;

/// A menu (an XDG popup) opened over a window is drawn in the window's
/// picture where the Floor placed it, on this machine's GPU.
#[test]
fn n95_a_menu_is_drawn_over_its_window() {
    const ROOT: (u32, u32) = (480, 300);
    const MENU: (u32, u32) = (80, 40);
    const MENU_OFFSET: (i32, i32) = (30, 20);
    let Some((instance, adapter, device, queue, _)) = gpu() else {
        return;
    };
    let mut fx = fx();
    let mut rig = Rig::new(
        &fx,
        (&instance, &adapter, &device, &queue),
        (ROOT.0, ROOT.1),
    );
    let i = fx.open("menu");
    let mut first = None;
    for _ in 0..5 {
        first = rig.frame(&mut fx).or(first);
    }
    let first = first.expect("the window's first picture");
    let centre = (
        MENU_OFFSET.0 as u32 + MENU.0 / 2,
        MENU_OFFSET.1 as u32 + MENU.1 / 2,
    );
    let root_centre = rig.pixel(&first, ROOT, (centre.0, centre.1));

    let qh = fx.clients[i].queue.handle();
    let _menu = fx.clients[i]
        .client
        .create_popup(&qh, MENU, MENU_OFFSET)
        .expect("xdg popup");
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let shown = rig.frame(&mut fx);
        if let Some(shown) = shown {
            let pixel = rig.pixel(&shown, ROOT, (centre.0, centre.1));
            if pixel != root_centre {
                assert_eq!(pixel, [180, 120, 40, 255], "the menu's colour (BGRA)");
                break;
            }
        }
        assert!(
            Instant::now() < deadline,
            "the menu never appeared in the window's picture (configured: {}, counts: {:?})",
            fx.clients[i].client.popup_configured,
            fx.nested.store().borrow().counts()
        );
    }
}

/// A menu drawn on the GPU over a window drawn on the GPU is drawn in the window's picture where the Floor placed it.
#[test]
fn n96_a_gpu_menu_is_drawn_over_a_gpu_window() {
    use std::os::fd::AsFd;
    const ROOT: (u32, u32) = (480, 300);
    const MENU: (u32, u32) = (80, 40);
    const MENU_OFFSET: (i32, i32) = (30, 20);
    const ARGB: u32 = 0x3432_5241;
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
    let mut fx = fx_without_xwayland();
    let mut rig = Rig::new(
        &fx,
        (&instance, &adapter, &device, &queue),
        (ROOT.0, ROOT.1),
    );
    let i = fx.open("gpu-menu");
    let window = WindowId(1);
    for _ in 0..5 {
        rig.frame(&mut fx);
    }
    let buffer = |size: (u32, u32)| {
        gbm.create_buffer_object::<()>(
            size.0,
            size.1,
            gbm::Format::Argb8888,
            gbm::BufferObjectFlags::LINEAR,
        )
        .expect("gbm buffer")
    };
    let mut root = buffer(ROOT);
    let mut menu = buffer(MENU);
    fill_dmabuf(&mut root, ROOT, [0, 0, 255, 255]);
    fill_dmabuf(&mut menu, MENU, [0, 255, 0, 255]);
    let root_fd = root.fd().expect("root fd");
    let qh = fx.clients[i].queue.handle();
    let _root_buffer = fx.clients[i]
        .client
        .attach_dmabuf(
            &qh,
            root_fd.as_fd(),
            ROOT.0 as i32,
            ROOT.1 as i32,
            root.stride(),
            ARGB,
            u64::from(root.modifier()),
        )
        .expect("root dmabuf");
    let deadline = Instant::now() + Duration::from_secs(5);
    while fx.nested.store().borrow().shows_gpu(window).is_none() {
        assert!(Instant::now() < deadline, "root was never shown");
        rig.frame(&mut fx);
    }
    let menu_surface = fx.clients[i]
        .client
        .create_popup(&qh, MENU, MENU_OFFSET)
        .expect("xdg popup");
    let deadline = Instant::now() + Duration::from_secs(5);
    while !fx.clients[i].client.popup_configured {
        assert!(Instant::now() < deadline, "the menu was never configured");
        rig.frame(&mut fx);
    }
    let menu_fd = menu.fd().expect("menu fd");
    let _menu_buffer = fx.clients[i]
        .client
        .attach_dmabuf_to(
            &qh,
            &menu_surface,
            menu_fd.as_fd(),
            MENU.0 as i32,
            MENU.1 as i32,
            menu.stride(),
            ARGB,
            u64::from(menu.modifier()),
        )
        .expect("menu dmabuf");
    let centre = (
        MENU_OFFSET.0 as u32 + MENU.0 / 2,
        MENU_OFFSET.1 as u32 + MENU.1 / 2,
    );
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut last = None;
    loop {
        if let Some(shown) = rig.frame(&mut fx) {
            let pixel = rig.pixel(&shown, ROOT, (centre.0, centre.1));
            if pixel == [0, 255, 0, 255] {
                break;
            }
            last = Some(pixel);
        }
        assert!(
            Instant::now() < deadline,
            "the GPU menu never appeared (last pixel {last:?}, popup done: {}, counts: {:?})",
            fx.clients[i].client.popup_done,
            fx.nested.store().borrow().counts()
        );
    }
    assert!(!fx.clients[i].client.popup_done, "the menu was dismissed");
}

/// A menu opened after a VT switch away and back is drawn: the pause
/// leaves nothing behind that stops a new part.
#[test]
fn n97_a_menu_opened_after_a_pause_is_drawn() {
    const ROOT: (u32, u32) = (480, 300);
    const MENU: (u32, u32) = (80, 40);
    const MENU_OFFSET: (i32, i32) = (30, 20);
    let Some((instance, adapter, device, queue, _)) = gpu() else {
        return;
    };
    let mut fx = fx();
    let mut rig = Rig::new(
        &fx,
        (&instance, &adapter, &device, &queue),
        (ROOT.0, ROOT.1),
    );
    let i = fx.open("menu");
    let mut first = None;
    for _ in 0..5 {
        first = rig.frame(&mut fx).or(first);
    }
    let first = first.expect("the window's first picture");
    let centre = (
        MENU_OFFSET.0 as u32 + MENU.0 / 2,
        MENU_OFFSET.1 as u32 + MENU.1 / 2,
    );
    let root_centre = rig.pixel(&first, ROOT, (centre.0, centre.1));

    // A VT switch away and back.
    rig.pause();
    fx.nested.set_paused(true);
    for _ in 0..5 {
        fx.step();
    }
    fx.nested.set_paused(false);
    rig.resume();
    for _ in 0..5 {
        rig.frame(&mut fx);
    }
    let qh = fx.clients[i].queue.handle();
    let _menu = fx.clients[i]
        .client
        .create_popup(&qh, MENU, MENU_OFFSET)
        .expect("xdg popup");
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let shown = rig.frame(&mut fx);
        if let Some(shown) = shown {
            let pixel = rig.pixel(&shown, ROOT, (centre.0, centre.1));
            if pixel != root_centre {
                assert_eq!(pixel, [180, 120, 40, 255], "the menu's colour (BGRA)");
                break;
            }
        }
        assert!(
            Instant::now() < deadline,
            "the menu never appeared in the window's picture (configured: {}, counts: {:?})",
            fx.clients[i].client.popup_configured,
            fx.nested.store().borrow().counts()
        );
    }
}

/// A menu with its own shadow over a window whose shadow lies outside its
/// geometry (as Firefox draws both) is drawn where the Floor placed it.
#[test]
fn n98_a_menu_with_its_own_shadow_over_a_window_with_a_shadow_is_drawn() {
    const ROOT: (u32, u32) = (440, 276);
    const MENU: (u32, u32) = (80, 40);
    const MENU_OFFSET: (i32, i32) = (30, 20);
    let Some((instance, adapter, device, queue, _)) = gpu() else {
        return;
    };
    let mut fx = fx();
    let mut rig = Rig::new(
        &fx,
        (&instance, &adapter, &device, &queue),
        (ROOT.0, ROOT.1),
    );
    let i = fx.open("menu");
    // As Firefox draws: the window's shadow is outside its geometry, and
    // its menus draw their own.
    fx.clients[i].client.set_geometry(20, 12, 440, 276);
    fx.clients[i].client.commit_surface_state();
    fx.clients[i].client.popup_shadow((8, 8));
    let mut first = None;
    for _ in 0..5 {
        first = rig.frame(&mut fx).or(first);
    }
    let first = first.expect("the window's first picture");
    let centre = (
        MENU_OFFSET.0 as u32 + MENU.0 / 2,
        MENU_OFFSET.1 as u32 + MENU.1 / 2,
    );
    let root_centre = rig.pixel(&first, ROOT, (centre.0, centre.1));

    let qh = fx.clients[i].queue.handle();
    let _menu = fx.clients[i]
        .client
        .create_popup(&qh, MENU, MENU_OFFSET)
        .expect("xdg popup");
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let shown = rig.frame(&mut fx);
        if let Some(shown) = shown {
            let pixel = rig.pixel(&shown, ROOT, (centre.0, centre.1));
            if pixel != root_centre {
                assert_eq!(pixel, [180, 120, 40, 255], "the menu's colour (BGRA)");
                break;
            }
        }
        assert!(
            Instant::now() < deadline,
            "the menu never appeared in the window's picture (configured: {}, counts: {:?})",
            fx.clients[i].client.popup_configured,
            fx.nested.store().borrow().counts()
        );
    }
}

/// A menu that first commits empty with a frame callback, and draws only
/// when it is answered (as Firefox's do), is drawn: the callback of a menu
/// with no picture yet is answered.
#[test]
fn n99_a_menu_that_waits_for_a_frame_callback_is_drawn() {
    const ROOT: (u32, u32) = (480, 300);
    const MENU: (u32, u32) = (80, 40);
    const MENU_OFFSET: (i32, i32) = (30, 20);
    let Some((instance, adapter, device, queue, _)) = gpu() else {
        return;
    };
    let mut fx = fx();
    let mut rig = Rig::new(
        &fx,
        (&instance, &adapter, &device, &queue),
        (ROOT.0, ROOT.1),
    );
    let i = fx.open("menu");
    // As Firefox: the menu commits empty with a frame callback and draws
    // only when that is answered.
    fx.clients[i].client.popup_waits_for_frame(true);
    let mut first = None;
    for _ in 0..5 {
        first = rig.frame(&mut fx).or(first);
    }
    let first = first.expect("the window's first picture");
    let centre = (
        MENU_OFFSET.0 as u32 + MENU.0 / 2,
        MENU_OFFSET.1 as u32 + MENU.1 / 2,
    );
    let root_centre = rig.pixel(&first, ROOT, (centre.0, centre.1));

    let qh = fx.clients[i].queue.handle();
    let _menu = fx.clients[i]
        .client
        .create_popup(&qh, MENU, MENU_OFFSET)
        .expect("xdg popup");
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let shown = rig.frame(&mut fx);
        if let Some(shown) = shown {
            let pixel = rig.pixel(&shown, ROOT, (centre.0, centre.1));
            if pixel != root_centre {
                assert_eq!(pixel, [180, 120, 40, 255], "the menu's colour (BGRA)");
                break;
            }
        }
        assert!(
            Instant::now() < deadline,
            "the menu never appeared in the window's picture (configured: {}, counts: {:?})",
            fx.clients[i].client.popup_configured,
            fx.nested.store().borrow().counts()
        );
    }
}

/// A GPU menu over a window whose page is a subsurface covering it all
/// (as Firefox draws) is drawn above the page.
#[test]
fn n100_a_gpu_menu_is_drawn_over_a_window_whose_page_is_a_subsurface() {
    use std::os::fd::AsFd;
    const ROOT: (u32, u32) = (480, 300);
    const MENU: (u32, u32) = (80, 40);
    const MENU_OFFSET: (i32, i32) = (30, 20);
    const ARGB: u32 = 0x3432_5241;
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
    let mut fx = fx_without_xwayland();
    let mut rig = Rig::new(
        &fx,
        (&instance, &adapter, &device, &queue),
        (ROOT.0, ROOT.1),
    );
    let i = fx.open("gpu-menu");
    let window = WindowId(1);
    for _ in 0..5 {
        rig.frame(&mut fx);
    }
    let buffer = |size: (u32, u32)| {
        gbm.create_buffer_object::<()>(
            size.0,
            size.1,
            gbm::Format::Argb8888,
            gbm::BufferObjectFlags::LINEAR,
        )
        .expect("gbm buffer")
    };
    let mut root = buffer(ROOT);
    let mut menu = buffer(MENU);
    fill_dmabuf(&mut root, ROOT, [0, 0, 255, 255]);
    fill_dmabuf(&mut menu, MENU, [0, 255, 0, 255]);
    let root_fd = root.fd().expect("root fd");
    let qh = fx.clients[i].queue.handle();
    let _root_buffer = fx.clients[i]
        .client
        .attach_dmabuf(
            &qh,
            root_fd.as_fd(),
            ROOT.0 as i32,
            ROOT.1 as i32,
            root.stride(),
            ARGB,
            u64::from(root.modifier()),
        )
        .expect("root dmabuf");
    let deadline = Instant::now() + Duration::from_secs(5);
    while fx.nested.store().borrow().shows_gpu(window).is_none() {
        assert!(Instant::now() < deadline, "root was never shown");
        rig.frame(&mut fx);
    }
    // As Firefox: the page is a subsurface covering the whole window.
    let mut page = buffer(ROOT);
    fill_dmabuf(&mut page, ROOT, [255, 0, 0, 255]);
    let page_surface = fx.clients[i]
        .client
        .create_subsurface(&qh, (0, 0))
        .expect("subsurface");
    let page_fd = page.fd().expect("page fd");
    let _page_buffer = fx.clients[i]
        .client
        .attach_dmabuf_to(
            &qh,
            &page_surface,
            page_fd.as_fd(),
            ROOT.0 as i32,
            ROOT.1 as i32,
            page.stride(),
            ARGB,
            u64::from(page.modifier()),
        )
        .expect("page dmabuf");
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if let Some(shown) = rig.frame(&mut fx)
            && rig.pixel(&shown, ROOT, (8, 8)) == [255, 0, 0, 255]
        {
            break;
        }
        assert!(Instant::now() < deadline, "the page was never drawn");
    }
    let menu_surface = fx.clients[i]
        .client
        .create_popup(&qh, MENU, MENU_OFFSET)
        .expect("xdg popup");
    let deadline = Instant::now() + Duration::from_secs(5);
    while !fx.clients[i].client.popup_configured {
        assert!(Instant::now() < deadline, "the menu was never configured");
        rig.frame(&mut fx);
    }
    let menu_fd = menu.fd().expect("menu fd");
    let _menu_buffer = fx.clients[i]
        .client
        .attach_dmabuf_to(
            &qh,
            &menu_surface,
            menu_fd.as_fd(),
            MENU.0 as i32,
            MENU.1 as i32,
            menu.stride(),
            ARGB,
            u64::from(menu.modifier()),
        )
        .expect("menu dmabuf");
    let centre = (
        MENU_OFFSET.0 as u32 + MENU.0 / 2,
        MENU_OFFSET.1 as u32 + MENU.1 / 2,
    );
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut last = None;
    loop {
        if let Some(shown) = rig.frame(&mut fx) {
            let pixel = rig.pixel(&shown, ROOT, (centre.0, centre.1));
            if pixel == [0, 255, 0, 255] {
                break;
            }
            last = Some(pixel);
        }
        assert!(
            Instant::now() < deadline,
            "the GPU menu never appeared (last pixel {last:?}, popup done: {}, counts: {:?})",
            fx.clients[i].client.popup_done,
            fx.nested.store().borrow().counts()
        );
    }
    assert!(!fx.clients[i].client.popup_done, "the menu was dismissed");
}

/// A GPU menu over a window and page drawn opaque (XRGB, as Firefox's
/// are) is drawn above the page.
#[test]
fn n102_a_gpu_menu_is_drawn_over_an_opaque_page() {
    use std::os::fd::AsFd;
    const ROOT: (u32, u32) = (480, 300);
    const MENU: (u32, u32) = (80, 40);
    const MENU_OFFSET: (i32, i32) = (30, 20);
    const ARGB: u32 = 0x3432_5241;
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
    let mut fx = fx_without_xwayland();
    let mut rig = Rig::new(
        &fx,
        (&instance, &adapter, &device, &queue),
        (ROOT.0, ROOT.1),
    );
    let i = fx.open("gpu-menu");
    let window = WindowId(1);
    for _ in 0..5 {
        rig.frame(&mut fx);
    }
    let buffer = |size: (u32, u32)| {
        gbm.create_buffer_object::<()>(
            size.0,
            size.1,
            gbm::Format::Argb8888,
            gbm::BufferObjectFlags::LINEAR,
        )
        .expect("gbm buffer")
    };
    let mut root = buffer(ROOT);
    let mut menu = buffer(MENU);
    fill_dmabuf(&mut root, ROOT, [0, 0, 255, 255]);
    fill_dmabuf(&mut menu, MENU, [0, 255, 0, 255]);
    let root_fd = root.fd().expect("root fd");
    let qh = fx.clients[i].queue.handle();
    let _root_buffer = fx.clients[i]
        .client
        .attach_dmabuf(
            &qh,
            root_fd.as_fd(),
            ROOT.0 as i32,
            ROOT.1 as i32,
            root.stride(),
            XRGB,
            u64::from(root.modifier()),
        )
        .expect("root dmabuf");
    let deadline = Instant::now() + Duration::from_secs(5);
    while fx.nested.store().borrow().shows_gpu(window).is_none() {
        assert!(Instant::now() < deadline, "root was never shown");
        rig.frame(&mut fx);
    }
    // As Firefox: the page is a subsurface covering the whole window.
    let mut page = buffer(ROOT);
    fill_dmabuf(&mut page, ROOT, [255, 0, 0, 255]);
    let page_surface = fx.clients[i]
        .client
        .create_subsurface(&qh, (0, 0))
        .expect("subsurface");
    let page_fd = page.fd().expect("page fd");
    let _page_buffer = fx.clients[i]
        .client
        .attach_dmabuf_to(
            &qh,
            &page_surface,
            page_fd.as_fd(),
            ROOT.0 as i32,
            ROOT.1 as i32,
            page.stride(),
            XRGB,
            u64::from(page.modifier()),
        )
        .expect("page dmabuf");
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if let Some(shown) = rig.frame(&mut fx)
            && rig.pixel(&shown, ROOT, (8, 8)) == [255, 0, 0, 255]
        {
            break;
        }
        assert!(Instant::now() < deadline, "the page was never drawn");
    }
    let menu_surface = fx.clients[i]
        .client
        .create_popup(&qh, MENU, MENU_OFFSET)
        .expect("xdg popup");
    let deadline = Instant::now() + Duration::from_secs(5);
    while !fx.clients[i].client.popup_configured {
        assert!(Instant::now() < deadline, "the menu was never configured");
        rig.frame(&mut fx);
    }
    let menu_fd = menu.fd().expect("menu fd");
    let _menu_buffer = fx.clients[i]
        .client
        .attach_dmabuf_to(
            &qh,
            &menu_surface,
            menu_fd.as_fd(),
            MENU.0 as i32,
            MENU.1 as i32,
            menu.stride(),
            ARGB,
            u64::from(menu.modifier()),
        )
        .expect("menu dmabuf");
    let centre = (
        MENU_OFFSET.0 as u32 + MENU.0 / 2,
        MENU_OFFSET.1 as u32 + MENU.1 / 2,
    );
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut last = None;
    loop {
        if let Some(shown) = rig.frame(&mut fx) {
            let pixel = rig.pixel(&shown, ROOT, (centre.0, centre.1));
            if pixel == [0, 255, 0, 255] {
                break;
            }
            last = Some(pixel);
        }
        assert!(
            Instant::now() < deadline,
            "the GPU menu never appeared (last pixel {last:?}, popup done: {}, counts: {:?})",
            fx.clients[i].client.popup_done,
            fx.nested.store().borrow().counts()
        );
    }
    assert!(!fx.clients[i].client.popup_done, "the menu was dismissed");
}

/// A menu that draws its popup surface again (new content after a first
/// frame) shows its new content.
#[test]
fn n103_a_menu_drawn_again_shows_its_new_content() {
    const ROOT: (u32, u32) = (480, 300);
    const MENU: (u32, u32) = (80, 40);
    const MENU_OFFSET: (i32, i32) = (30, 20);
    let Some((instance, adapter, device, queue, _)) = gpu() else {
        return;
    };
    let mut fx = fx();
    let mut rig = Rig::new(
        &fx,
        (&instance, &adapter, &device, &queue),
        (ROOT.0, ROOT.1),
    );
    let i = fx.open("menu");
    let mut first = None;
    for _ in 0..5 {
        first = rig.frame(&mut fx).or(first);
    }
    let first = first.expect("the window's first picture");
    let centre = (
        MENU_OFFSET.0 as u32 + MENU.0 / 2,
        MENU_OFFSET.1 as u32 + MENU.1 / 2,
    );
    let root_centre = rig.pixel(&first, ROOT, (centre.0, centre.1));

    let qh = fx.clients[i].queue.handle();
    let _menu = fx.clients[i]
        .client
        .create_popup(&qh, MENU, MENU_OFFSET)
        .expect("xdg popup");
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let shown = rig.frame(&mut fx);
        if let Some(shown) = shown {
            let pixel = rig.pixel(&shown, ROOT, (centre.0, centre.1));
            if pixel != root_centre {
                assert_eq!(pixel, [180, 120, 40, 255], "the menu's colour (BGRA)");
                break;
            }
        }
        assert!(
            Instant::now() < deadline,
            "the menu never appeared in the window's picture (configured: {}, counts: {:?})",
            fx.clients[i].client.popup_configured,
            fx.nested.store().borrow().counts()
        );
    }
    // The menu draws again after its first frame, and the picture must
    // follow.
    assert!(fx.clients[i].client.redraw_popup(&qh, [20, 200, 90, 255]));
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut last = None;
    loop {
        if let Some(shown) = rig.frame(&mut fx) {
            let pixel = rig.pixel(&shown, ROOT, (centre.0, centre.1));
            if pixel == [20, 200, 90, 255] {
                break;
            }
            last = Some(pixel);
        }
        assert!(
            Instant::now() < deadline,
            "the menu's new content never showed (last {last:?}, counts {:?})",
            fx.nested.store().borrow().counts()
        );
    }
}

/// A shared-memory menu stays over a GPU page placed inside a shared-memory
/// root whose shadow lies outside its geometry, while the page commits
/// every frame: the window Firefox had on the seat (December 10). Its menu
/// draws into the popup surface itself; Firefox's own menus draw into a
/// subsurface of it (n111).
#[test]
fn n105_a_menu_stays_over_a_page_inside_a_shadowed_shared_memory_root() {
    use std::os::fd::AsFd;
    const ROOT: (u32, u32) = (440, 276);
    const MENU: (u32, u32) = (80, 40);
    const MENU_OFFSET: (i32, i32) = (30, 20);
    const ARGB: u32 = 0x3432_5241;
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
    let mut fx = fx_without_xwayland();
    let mut rig = Rig::new(
        &fx,
        (&instance, &adapter, &device, &queue),
        (ROOT.0, ROOT.1),
    );
    let i = fx.open("gpu-menu");
    // As Firefox: the root is shared memory with its shadow outside its
    // geometry (set before its first picture), and the page a GPU
    // subsurface inside that geometry.
    fx.clients[i].client.set_geometry(20, 12, ROOT.0, ROOT.1);
    fx.clients[i].client.commit_surface_state();
    for _ in 0..5 {
        rig.frame(&mut fx);
    }
    let buffer = |size: (u32, u32)| {
        gbm.create_buffer_object::<()>(
            size.0,
            size.1,
            gbm::Format::Argb8888,
            gbm::BufferObjectFlags::LINEAR,
        )
        .expect("gbm buffer")
    };
    let qh = fx.clients[i].queue.handle();
    // As Firefox: the page is a subsurface covering the whole window.
    let mut page = buffer(ROOT);
    fill_dmabuf(&mut page, ROOT, [255, 0, 0, 255]);
    let page_surface = fx.clients[i]
        .client
        .create_subsurface(&qh, (20, 12))
        .expect("subsurface");
    let page_fd = page.fd().expect("page fd");
    let _page_buffer = fx.clients[i]
        .client
        .attach_dmabuf_to(
            &qh,
            &page_surface,
            page_fd.as_fd(),
            ROOT.0 as i32,
            ROOT.1 as i32,
            page.stride(),
            ARGB,
            u64::from(page.modifier()),
        )
        .expect("page dmabuf");
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut seen = None;
    loop {
        if let Some(shown) = rig.frame(&mut fx) {
            let pixel = rig.pixel(&shown, ROOT, (8, 8));
            if pixel == [255, 0, 0, 255] {
                break;
            }
            seen = Some(pixel);
        }
        assert!(
            Instant::now() < deadline,
            "the page was never drawn (pixel {seen:?}, counts {:?})",
            fx.nested.store().borrow().counts()
        );
    }
    let _menu_surface = fx.clients[i]
        .client
        .create_popup(&qh, MENU, MENU_OFFSET)
        .expect("xdg popup");
    let centre = (
        MENU_OFFSET.0 as u32 + MENU.0 / 2,
        MENU_OFFSET.1 as u32 + MENU.1 / 2,
    );
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut last = None;
    loop {
        if let Some(shown) = rig.frame(&mut fx) {
            let pixel = rig.pixel(&shown, ROOT, (centre.0, centre.1));
            if pixel == [180, 120, 40, 255] {
                break;
            }
            last = Some(pixel);
        }
        assert!(
            Instant::now() < deadline,
            "the GPU menu never appeared (last pixel {last:?}, popup done: {}, counts: {:?})",
            fx.clients[i].client.popup_done,
            fx.nested.store().borrow().counts()
        );
    }
    assert!(!fx.clients[i].client.popup_done, "the menu was dismissed");
    // As Firefox: the page commits every frame while the menu, unchanged,
    // is kept. The menu must stay in every picture.
    for step in 0..20 {
        let _again = fx.clients[i]
            .client
            .attach_dmabuf_to(
                &qh,
                &page_surface,
                page_fd.as_fd(),
                ROOT.0 as i32,
                ROOT.1 as i32,
                page.stride(),
                ARGB,
                u64::from(page.modifier()),
            )
            .expect("page dmabuf");
        let before = fx.nested.store().borrow().counts().gpu_compositions;
        let deadline = Instant::now() + Duration::from_secs(5);
        let shown = loop {
            let shown = rig.frame(&mut fx);
            if fx.nested.store().borrow().counts().gpu_compositions > before {
                break shown.expect("a composed picture");
            }
            assert!(
                Instant::now() < deadline,
                "step {step}: the page was not composed"
            );
        };
        let pixel = rig.pixel(&shown, ROOT, (centre.0, centre.1));
        assert_eq!(
            pixel,
            [180, 120, 40, 255],
            "step {step}: the menu left the picture while the page drew (counts {:?})",
            fx.nested.store().borrow().counts()
        );
    }
}

/// R06: a full-screen-sized window shown straight from its buffer (direct
/// scanout) leaves scanout the moment a menu opens over it, is composed with
/// the menu, and may return to scanout once the menu is gone.
#[test]
fn n108_a_menu_over_a_directly_shown_window_ends_direct_scanout_until_it_closes() {
    use std::os::fd::AsFd;
    const XRGB: u32 = 0x3432_5258;
    const ROOT: (u32, u32) = (480, 300);
    const MENU: (u32, u32) = (120, 80);
    const MENU_OFFSET: (i32, i32) = (60, 50);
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
    let mut fx = fx_without_xwayland();
    let mut rig = Rig::new(
        &fx,
        (&instance, &adapter, &device, &queue),
        (ROOT.0, ROOT.1),
    );
    let i = fx.open("scanout-menu");
    let window = WindowId(1);
    let surface = livspeil_ui_core::SurfaceId(1);
    for _ in 0..5 {
        rig.frame(&mut fx);
    }
    let mut root = gbm
        .create_buffer_object::<()>(
            ROOT.0,
            ROOT.1,
            gbm::Format::Xrgb8888,
            gbm::BufferObjectFlags::LINEAR,
        )
        .expect("gbm buffer");
    fill_dmabuf(&mut root, ROOT, [0, 0, 255, 255]);
    let root_fd = root.fd().expect("root fd");
    let qh = fx.clients[i].queue.handle();
    let _root_buffer = fx.clients[i]
        .client
        .attach_dmabuf_with_frame(
            &qh,
            root_fd.as_fd(),
            ROOT.0 as i32,
            ROOT.1 as i32,
            root.stride(),
            XRGB,
            u64::from(root.modifier()),
        )
        .expect("root dmabuf");
    let store = fx.nested.store();
    let deadline = Instant::now() + Duration::from_secs(5);
    while store.borrow().gpu_waiting(window).is_none() {
        assert!(Instant::now() < deadline, "the root never waited");
        fx.step();
    }
    assert!(
        rig.scanout(surface, ROOT).is_some(),
        "an opaque window-sized buffer is shown directly"
    );
    // A menu opens over it.
    let _menu = fx.clients[i]
        .client
        .create_popup(&qh, MENU, MENU_OFFSET)
        .expect("xdg popup");
    let centre = (
        MENU_OFFSET.0 as u32 + MENU.0 / 2,
        MENU_OFFSET.1 as u32 + MENU.1 / 2,
    );
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut seen = None;
    let mut direct_frames = 0;
    loop {
        // As the session host: a frame is shown directly when it may be,
        // and composed otherwise. Direct frames are allowed only until the
        // menu's frame arrives; after that the menu must be composed.
        // The session host asks only while nothing is drawn over the window.
        let covered = !fx.m.live.read(&fx.h.app).popups().is_empty();
        if !covered && rig.scanout(surface, ROOT).is_some() {
            direct_frames += 1;
            fx.step();
            assert!(
                Instant::now() < deadline,
                "the window stayed in direct scanout with a menu open ({direct_frames} direct frames, counts {:?})",
                store.borrow().counts()
            );
            continue;
        }
        if let Some(shown) = rig.frame(&mut fx) {
            let menu = rig.pixel(&shown, ROOT, (centre.0, centre.1));
            if menu == [180, 120, 40, 255] {
                assert_eq!(
                    rig.pixel(&shown, ROOT, (8, 8)),
                    [0, 0, 255, 255],
                    "the window under the menu"
                );
                break;
            }
            seen = Some(menu);
        }
        assert!(
            Instant::now() < deadline,
            "the menu was never composed over the window (last {seen:?}, counts {:?})",
            store.borrow().counts()
        );
    }
    // The menu closes; the next buffer may be shown directly again.
    fx.clients[i].client.destroy_popup();
    for _ in 0..5 {
        rig.frame(&mut fx);
    }
    let mut again = gbm
        .create_buffer_object::<()>(
            ROOT.0,
            ROOT.1,
            gbm::Format::Xrgb8888,
            gbm::BufferObjectFlags::LINEAR,
        )
        .expect("gbm buffer");
    fill_dmabuf(&mut again, ROOT, [0, 255, 0, 255]);
    let again_fd = again.fd().expect("fd");
    let _again_buffer = fx.clients[i]
        .client
        .attach_dmabuf_with_frame(
            &qh,
            again_fd.as_fd(),
            ROOT.0 as i32,
            ROOT.1 as i32,
            again.stride(),
            XRGB,
            u64::from(again.modifier()),
        )
        .expect("dmabuf");
    let deadline = Instant::now() + Duration::from_secs(5);
    while store.borrow().gpu_waiting(window).is_none() {
        assert!(
            Instant::now() < deadline,
            "after the menu closed, the next buffer never waited as a single surface (counts {:?})",
            store.borrow().counts()
        );
        fx.step();
    }
    assert!(
        rig.scanout(surface, ROOT).is_some(),
        "with the menu gone the window is shown directly again"
    );
}

/// A28c: the picture store's inspection reports a window with a menu: the
/// window's desktop surface and both parts, the menu where it is.
#[test]
fn n109_the_picture_store_reports_a_windows_parts_with_its_menu() {
    const ROOT: (u32, u32) = (480, 300);
    const MENU: (u32, u32) = (80, 40);
    const MENU_OFFSET: (i32, i32) = (30, 20);
    let Some((instance, adapter, device, queue, _)) = gpu() else {
        return;
    };
    let mut fx = fx();
    let mut rig = Rig::new(
        &fx,
        (&instance, &adapter, &device, &queue),
        (ROOT.0, ROOT.1),
    );
    let i = fx.open("menu");
    let mut first = None;
    for _ in 0..5 {
        first = rig.frame(&mut fx).or(first);
    }
    let first = first.expect("the window's first picture");
    let centre = (
        MENU_OFFSET.0 as u32 + MENU.0 / 2,
        MENU_OFFSET.1 as u32 + MENU.1 / 2,
    );
    let root_centre = rig.pixel(&first, ROOT, (centre.0, centre.1));

    let qh = fx.clients[i].queue.handle();
    let _menu = fx.clients[i]
        .client
        .create_popup(&qh, MENU, MENU_OFFSET)
        .expect("xdg popup");
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let shown = rig.frame(&mut fx);
        if let Some(shown) = shown {
            let pixel = rig.pixel(&shown, ROOT, (centre.0, centre.1));
            if pixel != root_centre {
                assert_eq!(pixel, [180, 120, 40, 255], "the menu's colour (BGRA)");
                break;
            }
        }
        assert!(
            Instant::now() < deadline,
            "the menu never appeared in the window's picture (configured: {}, counts: {:?})",
            fx.clients[i].client.popup_configured,
            fx.nested.store().borrow().counts()
        );
    }
    // The Debug mode's Pictures inspection: asked, the renderer answers
    // at its next frame. It names the window's desktop surface, and the menu
    // as a surface of its own.
    let report = livspeil_live::nested::PicturesReport::new(fx.nested.store());
    let _ = livspeil_inspect::Inspection::of(&report);
    rig.begin_frame();
    let inspection = livspeil_inspect::Inspection::of(&report);
    let rows = inspection.rows();
    let window = rows
        .iter()
        .find(|r| r.label == "window 1")
        .unwrap_or_else(|| panic!("the window is reported: {rows:#?}"));
    let Some(livspeil_inspect::Subject::Window(_)) = window.subject else {
        panic!("the window row is about its desktop surface: {window:?}");
    };
    assert!(
        rows.iter().any(|r| r.label == "window 2"),
        "the menu is reported: {rows:#?}"
    );
}

/// A22, from the owner's seat: Firefox's menus were clickable but never
/// drawn. GTK and Firefox draw a menu's content in a subsurface of the
/// popup surface, and the Floor took a popup for one surface: a commit to
/// its subsurface found no window and its buffer went back unshown, and
/// the window's frame carried the popup's own (transparent) surface only.
/// A popup is a surface tree, like a window: its desynchronized
/// subsurfaces show on their own commits, its synchronized ones with the
/// popup's.
#[test]
fn n111_a_menu_drawn_in_a_subsurface_of_its_popup_is_drawn() {
    const ROOT: (u32, u32) = (480, 300);
    const MENU: (u32, u32) = (80, 40);
    const MENU_OFFSET: (i32, i32) = (30, 20);
    let Some((instance, adapter, device, queue, _)) = gpu() else {
        return;
    };
    let mut fx = fx();
    let mut rig = Rig::new(
        &fx,
        (&instance, &adapter, &device, &queue),
        (ROOT.0, ROOT.1),
    );
    let i = fx.open("menu");
    let at = |x: u32, y: u32| (MENU_OFFSET.0 as u32 + x, MENU_OFFSET.1 as u32 + y);
    // Wait until the window's picture shows `bgra` at `pixel`.
    let wait_for =
        |fx: &mut Fx, rig: &mut Rig<'_>, pixel: (u32, u32), bgra: [u8; 4], what: &str| {
            let deadline = Instant::now() + Duration::from_secs(5);
            let mut last = None;
            loop {
                if let Some(shown) = rig.frame(fx) {
                    let seen = rig.pixel(&shown, ROOT, (pixel.0, pixel.1));
                    if seen == bgra {
                        return;
                    }
                    last = Some(seen);
                }
                assert!(Instant::now() < deadline, "{what}: last seen {last:?}");
            }
        };
    let qh = fx.clients[i].queue.handle();
    let _menu = fx.clients[i]
        .client
        .create_popup(&qh, MENU, MENU_OFFSET)
        .expect("xdg popup");
    let menu = [180, 120, 40, 255];
    wait_for(&mut fx, &mut rig, at(10, 10), menu, "the popup surface");

    // The content, in a desynchronized subsurface of the popup.
    let popup = fx.clients[i]
        .client
        .popup_surface()
        .expect("the popup's surface");
    let content = fx.clients[i]
        .client
        .create_subsurface_of(&qh, &popup, (0, 0))
        .expect("a subsurface of the popup");
    fx.clients[i]
        .client
        .draw_subsurface(&content, &qh, (40, 40), 200);
    wait_for(
        &mut fx,
        &mut rig,
        at(10, 10),
        [200, 200, 200, 255],
        "the menu's content",
    );
    // The popup is still drawn where the subsurface is not.
    wait_for(&mut fx, &mut rig, at(60, 10), menu, "the popup beside it");

    // A synchronized one shows when the popup commits.
    let sync = fx.clients[i]
        .client
        .create_synchronized_subsurface_of(&qh, &popup, (40, 0))
        .expect("a synchronized subsurface of the popup");
    fx.clients[i]
        .client
        .draw_subsurface(&sync, &qh, (40, 40), 90);
    assert!(
        fx.clients[i].client.redraw_popup(&qh, menu),
        "the popup commits"
    );
    wait_for(
        &mut fx,
        &mut rig,
        at(60, 10),
        [90, 90, 90, 255],
        "the synchronized content",
    );
}

/// From the owner's seat: Firefox's submenus (a menu item that opens
/// another menu) were never drawn. A submenu is a popup whose parent is a
/// popup, and the Floor found a popup's window only through the parent's
/// subsurface chain, which a popup is not part of, so it dismissed every
/// submenu ("popup parent is not a managed window"). One rule now finds
/// the window of any surface, through subsurfaces and popups, at any
/// depth: here a menu with three submenus, each opened from the last.
#[test]
fn n112_submenus_opened_from_a_menu_at_any_depth_are_drawn() {
    use livspeil_floor::testclient::submenu_colour;
    const ROOT: (u32, u32) = (480, 300);
    const MENU: (u32, u32) = (80, 40);
    const MENU_OFFSET: (i32, i32) = (30, 20);
    const SUBMENU: (u32, u32) = (60, 40);
    // From its parent's origin: each overlaps the last by 10 pixels.
    const STEP: (i32, i32) = (50, 8);
    const DEPTH: usize = 3;
    let Some((instance, adapter, device, queue, _)) = gpu() else {
        return;
    };
    let mut fx = fx();
    let mut rig = Rig::new(&fx, (&instance, &adapter, &device, &queue), ROOT);
    let i = fx.open("submenus");
    let wait_for =
        |fx: &mut Fx, rig: &mut Rig<'_>, pixel: (u32, u32), bgra: [u8; 4], what: &str| {
            let deadline = Instant::now() + Duration::from_secs(5);
            let mut last = None;
            loop {
                if let Some(shown) = rig.frame(fx) {
                    let seen = rig.pixel(&shown, ROOT, (pixel.0, pixel.1));
                    if seen == bgra {
                        return;
                    }
                    last = Some(seen);
                }
                let client = &fx.clients[0].client;
                assert!(
                    Instant::now() < deadline,
                    "{what}: last seen {last:?}, submenus configured {}, dismissed {}",
                    client.submenus_configured,
                    client.submenus_done
                );
            }
        };
    // Where the menu at `depth` (None: the menu) shows, clear of the next.
    let inside = |depth: Option<usize>| {
        let n = depth.map_or(0, |d| d as i32 + 1);
        (
            (MENU_OFFSET.0 + STEP.0 * n) as u32 + 20,
            (MENU_OFFSET.1 + STEP.1 * n) as u32 + 20,
        )
    };
    let menu = [180, 120, 40, 255];
    let qh = fx.clients[i].queue.handle();
    fx.clients[i]
        .client
        .create_popup(&qh, MENU, MENU_OFFSET)
        .expect("xdg popup");
    wait_for(&mut fx, &mut rig, inside(None), menu, "the menu");
    for depth in 0..DEPTH {
        fx.clients[i]
            .client
            .create_submenu(&qh, SUBMENU, STEP)
            .expect("a popup of the last popup");
        wait_for(
            &mut fx,
            &mut rig,
            inside(Some(depth)),
            submenu_colour(depth),
            &format!("submenu {depth}"),
        );
    }
    assert_eq!(
        fx.clients[i].client.submenus_done, 0,
        "a submenu was dismissed"
    );
    // Every level is still drawn where the one above it is not.
    wait_for(&mut fx, &mut rig, inside(None), menu, "the menu under them");
    for depth in 0..DEPTH {
        wait_for(
            &mut fx,
            &mut rig,
            inside(Some(depth)),
            submenu_colour(depth),
            &format!("submenu {depth} under the next"),
        );
    }
}

/// N115: a press on Live's own interface (a window's resize edge, the
/// stage around the windows) closes the client's menus at every level,
/// as a press on another window does; a press on the window's content
/// leaves them to the client. No GPU: what is checked is the protocol.
#[test]
fn n115_a_press_on_lives_own_interface_closes_the_clients_menus() {
    let mut fx = fx();
    let i = fx.open("menus");
    fx.until("drawn", |fx| fx.client(i).frames_drawn > 0);
    let qh = fx.clients[i].queue.handle();
    fx.clients[i]
        .client
        .create_popup(&qh, (80, 40), (30, 20))
        .expect("xdg popup");
    fx.until("the menu", |fx| fx.client(i).popup_configured);
    fx.clients[i]
        .client
        .create_submenu(&qh, (60, 30), (70, 10))
        .expect("submenu");
    fx.until("the submenu", |fx| fx.client(i).submenus_configured == 1);

    // On the window's content, away from the menus: the client's to handle.
    let content = part(&fx, "menus", &["content", "wayland"]);
    let (x, y) = (
        content.x + content.width - 40.0,
        content.y + content.height - 30.0,
    );
    fx.h.pointer_move(x, y);
    fx.step();
    fx.h.pointer_down(x, y);
    fx.step();
    fx.h.pointer_up(x, y);
    fx.until("the press reached the client", |fx| {
        fx.client(i).buttons.contains(&(0x110, false))
    });
    for _ in 0..5 {
        fx.step();
    }
    assert!(
        !fx.client(i).popup_done && fx.client(i).submenus_done == 0,
        "a press on the window's own content closed its menus"
    );

    // On the window's resize edge, Live's own: every level closes.
    let edge = part(&fx, "menus", &["right"]).center();
    fx.h.click(edge.x, edge.y);
    fx.until("every menu closed", |fx| {
        fx.client(i).popup_done && fx.client(i).submenus_done == 1
    });
}

/// N254: a desktop key closes the app's menus, as a press on the desktop does.
#[test]
fn n254_a_desktop_key_closes_the_clients_menus() {
    let mut fx = fx();
    let i = fx.open("menus");
    fx.until("drawn", |fx| fx.client(i).frames_drawn > 0);
    let content = part(&fx, "menus", &["content", "wayland"]).center();
    fx.h.pointer_move(content.x, content.y);
    fx.step();
    let qh = fx.clients[i].queue.handle();
    fx.clients[i]
        .client
        .create_popup(&qh, (80, 40), (30, 20))
        .expect("xdg popup");
    fx.until("the menu", |fx| fx.client(i).popup_configured);
    fx.key(Key::Char('b'), Modifiers::NONE, 48);
    fx.until("typed", |fx| fx.client(i).keys.len() == 2);
    assert!(!fx.client(i).popup_done, "the menu's own key");
    let alt = Modifiers {
        alt: true,
        ..Modifiers::NONE
    };
    fx.key(Key::Named(NamedKey::Space), alt, 57);
    assert!(fx.m.shell.shows_launcher(&fx.h.app));
    fx.until("closed", |fx| fx.client(i).popup_done);
}

/// N222 (A15): a menu opened at its window's corner is drawn whole, past the
/// window's edges and over the window beside it, and a press on the part
/// outside is the menu's: not the other window's, which would also take the
/// focus. It goes with its window's workspace.
#[test]
fn n222_a_menu_past_its_windows_edge_is_whole_and_takes_the_press() {
    use livspeil_desk::{Command, Rect};
    let mut fx = fx();
    let beside = fx.open("beside");
    let i = fx.open("menus");
    let place = |fx: &mut Fx, title: &str, x: f32, y: f32| {
        let (surface, live) = (fx.id(title), fx.m.live);
        let at = fx.window(title).expect("open").rect();
        let rect = Rect::new(x, y, at.width, at.height);
        live.update(&mut fx.h.app, |l, cx| {
            l.command(Command::Place { surface, rect }).expect("placed");
            cx.notify();
        });
        fx.h.advance(Duration::from_secs(2));
        fx.step();
    };
    place(&mut fx, "menus", 20.0, 40.0);
    place(&mut fx, "beside", 520.0, 60.0);
    fx.command(Command::Focus(fx.id("menus")));
    fx.until("the keyboard", |fx| fx.client(i).keyboard_focus);

    let qh = fx.clients[i].queue.handle();
    let menu = fx.clients[i]
        .client
        .create_popup(&qh, (120, 80), (470, 100))
        .expect("xdg popup");
    fx.until("the menu", |fx| {
        !fx.m.live.read(&fx.h.app).popups().is_empty()
    });
    fx.step();
    let window = part(&fx, "menus", &["content", "wayland"]);
    let shown = fx.h.app.find("popup").expect("the menu is laid out");
    let bounds = fx.h.app.visual_bounds(shown).expect("drawn");
    let want = (window.x + 470.0, window.y + 100.0, 120.0, 80.0);
    assert_eq!((bounds.x, bounds.y, bounds.width, bounds.height), want);
    let scene = fx.h.scene().expect("a frame").clone();
    let last = scene
        .commands
        .iter()
        .rev()
        .find_map(|command| match command {
            livspeil_ui_core::PaintCmd::Surface(run) => Some(run.rect),
            _ => None,
        });
    let last = last.expect("surfaces");
    assert_eq!(
        (last.x, last.width),
        (bounds.x, 120.0),
        "above every window"
    );

    // Well past its window's edge, over the window beside it.
    let (x, y) = (bounds.right() - 10.0, bounds.y + 30.0);
    assert!(x > window.right() + 40.0);
    fx.h.pointer_move(x, y);
    fx.h.pointer_down(x, y);
    fx.step();
    fx.until("the press", |fx| fx.client(i).buttons == [(0x110, true)]);
    fx.h.pointer_up(x, y);
    fx.step();
    let menu = wayland_client::Proxy::id(&menu);
    assert_eq!(fx.client(i).pointer_surface, Some(menu));
    assert_eq!(fx.client(i).pointer_at, (110.0, 30.0));
    assert!(fx.client(beside).buttons.is_empty(), "the window under it");
    assert!(!fx.client(i).popup_done && fx.client(i).keyboard_focus);
}

/// Two clients' worth of setup for a menu held open by its press: the window,
/// its content's place, and the menu at (30, 20) in it, the button still down.
fn menu_under_a_held_press() -> (
    Fx,
    usize,
    livspeil_ui_layout::Rect,
    wayland_client::backend::ObjectId,
) {
    let mut fx = fx();
    let i = fx.open("menus");
    fx.until("the keyboard", |fx| fx.client(i).keyboard_focus);
    let window = part(&fx, "menus", &["content", "wayland"]);
    let (x, y) = (window.x + 10.0, window.y + 10.0);
    fx.h.pointer_move(x, y);
    fx.h.pointer_down(x, y);
    fx.until("the press", |fx| !fx.client(i).buttons.is_empty());
    let (qh, serial) = (fx.clients[i].queue.handle(), fx.client(i).pointer_serial);
    let menu = fx.clients[i]
        .client
        .create_grabbing_popup(&qh, (80, 40), (30, 20), serial)
        .expect("xdg popup");
    fx.until("the menu", |fx| {
        !fx.m.live.read(&fx.h.app).popups().is_empty()
    });
    fx.step();
    let menu = wayland_client::Proxy::id(&menu);
    (fx, i, window, menu)
}

/// N225 (A15): press, drag into the menu that opened, let go on an item: the
/// menu hears the pointer and the release, though the press was its window's.
#[test]
fn n225_a_menu_opened_by_a_held_press_hears_the_drag_and_the_release() {
    let (mut fx, i, window, menu) = menu_under_a_held_press();
    let (x, y) = (window.x + 50.0, window.y + 40.0);
    fx.h.pointer_move(x, y);
    fx.until("the menu has the pointer", |fx| {
        fx.client(i).pointer_surface.as_ref() == Some(&menu)
    });
    assert_eq!(fx.client(i).pointer_at, (20.0, 20.0));
    fx.h.pointer_up(x, y);
    fx.until("the release", |fx| {
        fx.client(i).buttons == [(0x110, true), (0x110, false)]
    });
    assert_eq!(fx.client(i).pointer_surface.as_ref(), Some(&menu));
    assert!(!fx.client(i).popup_done);
}

/// N226 (A15): a menu closed by its client while it is pressed: the button is
/// let go for the Floor too, and the next click reaches the window.
#[test]
fn n226_a_menu_that_goes_while_pressed_does_not_keep_the_button() {
    let mut fx = fx();
    let i = fx.open("menus");
    fx.until("drawn", |fx| fx.client(i).frames_drawn > 0);
    let qh = fx.clients[i].queue.handle();
    // No grab, as Firefox's.
    fx.clients[i]
        .client
        .create_popup(&qh, (80, 40), (30, 20))
        .expect("xdg popup");
    fx.until("the menu", |fx| {
        !fx.m.live.read(&fx.h.app).popups().is_empty()
    });
    let window = part(&fx, "menus", &["content", "wayland"]);
    let (x, y) = (window.x + 50.0, window.y + 40.0);
    fx.h.pointer_move(x, y);
    fx.h.pointer_down(x, y);
    fx.until("the press", |fx| fx.client(i).buttons == [(0x110, true)]);
    fx.clients[i].client.destroy_popup();
    fx.until("the menu gone", |fx| {
        fx.m.live.read(&fx.h.app).popups().is_empty()
    });
    fx.h.pointer_up(x, y);
    fx.step();
    // At once, not from the next click on.
    let root = wayland_client::Proxy::id(&fx.client(i).window_surface());
    fx.h.pointer_move(x + 2.0, y);
    fx.until("the window has the pointer", |fx| {
        fx.client(i).pointer_focus && fx.client(i).pointer_surface.as_ref() == Some(&root)
    });
    let before = fx.client(i).buttons.len();
    fx.h.pointer_move(x + 5.0, y);
    fx.h.pointer_down(x + 5.0, y);
    fx.h.pointer_up(x + 5.0, y);
    fx.until("the next click", |fx| {
        fx.client(i).buttons[before..] == [(0x110, true), (0x110, false)]
    });
}
