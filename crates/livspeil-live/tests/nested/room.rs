// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! What the person is told when the Floor's budget for apps' GPU buffers
//! has no room for a window (A77): one notice, however often the app is
//! refused. Case ids are those of `docs/test-plan.md`, section N.

use std::os::fd::AsFd;

use livspeil_ui_widgets::Toasts;

use super::*;

const ARGB: u32 = 0x3432_5241;

/// One turn and one frame of the desktop. ([`Fx::step`] runs the desktop
/// until it is idle, and a notice has gone by itself by then.)
fn frame(fx: &mut Fx) {
    for app in &mut fx.clients {
        app.queue.roundtrip(&mut app.client).expect("roundtrip");
    }
    std::thread::sleep(Duration::from_millis(1));
    fx.nested.pump(&mut fx.h.app);
    fx.h.step();
}

/// N188 (A77): an app past its share of a 256 MiB GPU (64 MiB, one buffer
/// of 4096 by 4096) commits 30 buffers more. The desktop shows one notice,
/// with the first, and no other after it is dismissed.
#[test]
fn n188_a_refused_app_is_one_notice() {
    let mut fx = fx_without_xwayland();
    fx.nested.sender().send(ToFloor::Dmabuf {
        render_node: (226 << 8) | 128,
        layouts: vec![DmabufLayout {
            format: ARGB,
            modifier: 0,
            plane_count: 1,
            max_width: 8192,
            max_height: 8192,
        }],
        memory: Some(256 << 20),
    });
    let app = fx.open("one");
    let commit = |fx: &mut Fx| {
        let plane = tempfile_of(4096 * 4096 * 4);
        let qh = fx.clients[app].queue.handle();
        fx.clients[app]
            .client
            .attach_dmabuf(&qh, plane.as_fd(), 4096, 4096, 4096 * 4, ARGB, 0)
            .expect("dmabuf");
        frame(fx);
    };
    let notices = |fx: &Fx| fx.m.toasts.read(&fx.h.app).active();

    commit(&mut fx);
    for _ in 0..5 {
        frame(&mut fx);
    }
    assert!(notices(&fx).is_empty(), "the first buffer fits");

    commit(&mut fx);
    let deadline = Instant::now() + Duration::from_secs(5);
    while notices(&fx).is_empty() {
        assert!(Instant::now() < deadline, "never: the notice");
        frame(&mut fx);
    }
    let shown = notices(&fx);
    for _ in 0..30 {
        commit(&mut fx);
    }
    assert_eq!(shown.len(), 1);
    assert_eq!(notices(&fx), shown, "the same one, and no other");

    let toasts = fx.m.toasts;
    Toasts::clear(toasts, &mut fx.h.app);
    for _ in 0..30 {
        commit(&mut fx);
    }
    assert!(notices(&fx).is_empty(), "told once while it goes on");
}
