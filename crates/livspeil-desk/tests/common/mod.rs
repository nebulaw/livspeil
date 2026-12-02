// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Helpers shared by the desktop's tests. Case ids (`a01`, `g03`, ...) are
//! those of `docs/desk-test-plan.md`.

#![allow(dead_code)]

use livspeil_desk::{
    Actor, ClientId, Command, Desktop, Launch, Layout, Rect, Reply, Request, Size, SurfaceId,
    WindowState,
};

/// The workspace every test starts with.
pub const AREA: Rect = Rect::new(0.0, 0.0, 1200.0, 800.0);

/// A desktop over [`AREA`].
pub fn desk() -> Desktop {
    Desktop::new(AREA)
}

/// A client started by the person.
pub fn client(d: &mut Desktop) -> ClientId {
    d.connect(Launch::User).expect("a client")
}

/// A client that started by itself.
pub fn background(d: &mut Desktop) -> ClientId {
    d.connect(Launch::Background).expect("a client")
}

/// Open a window of `w` by `h` for `c`.
pub fn open(d: &mut Desktop, c: ClientId, title: &str, w: f32, h: f32) -> SurfaceId {
    match d.request(
        c,
        Request::OpenWindow {
            title: title.to_owned(),
            app_id: format!("test.{title}"),
            size: Size::new(w, h),
        },
    ) {
        Ok(Reply::Opened(id)) => id,
        other => panic!("open {title}: {other:?}"),
    }
}

/// A new person-started client with one window.
pub fn window(d: &mut Desktop, title: &str, w: f32, h: f32) -> SurfaceId {
    let c = client(d);
    open(d, c, title, w, h)
}

/// Apply a command from the person; it must succeed.
pub fn user(d: &mut Desktop, cmd: Command) {
    d.command(Actor::User, cmd)
        .unwrap_or_else(|e| panic!("{cmd:?}: {e}"));
}

pub fn rect(d: &Desktop, id: SurfaceId) -> Rect {
    d.surface(id).expect("the window").rect()
}

pub fn state(d: &Desktop, id: SurfaceId) -> WindowState {
    d.surface(id).expect("the window").state()
}

/// The shown windows, back to front.
pub fn shown(d: &Desktop) -> Vec<SurfaceId> {
    d.stack().map(|s| s.id()).collect()
}

/// Tile the shown workspace.
pub fn tile(d: &mut Desktop) {
    user(d, Command::SetLayout(Layout::Dwindle));
}

/// Whether two rectangles are equal within a hundredth of a pixel.
pub fn close(a: Rect, b: Rect) -> bool {
    let near = |x: f32, y: f32| (x - y).abs() < 0.01;
    near(a.x, b.x) && near(a.y, b.y) && near(a.width, b.width) && near(a.height, b.height)
}

#[track_caller]
pub fn assert_rect(d: &Desktop, id: SurfaceId, want: Rect) {
    let got = rect(d, id);
    assert!(close(got, want), "{id}: got {got:?}, want {want:?}");
}
