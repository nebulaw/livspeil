// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Helpers shared by the desktop's tests. Case ids (`a01`, `g03`, ...) are
//! those of `docs/test-plan.md`.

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
            style: livspeil_desk::WindowStyle::Framed,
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

/// Open windows on the shown workspace, which tiles, until no tile has
/// room for another; the windows opened, oldest first.
pub fn fill_tiles(d: &mut Desktop) -> Vec<SurfaceId> {
    let c = client(d);
    let mut opened = Vec::new();
    loop {
        match d.request(
            c,
            Request::OpenWindow {
                title: format!("tile {}", opened.len()),
                app_id: "test.tile".into(),
                size: Size::new(400.0, 300.0),
                style: livspeil_desk::WindowStyle::Framed,
            },
        ) {
            Ok(Reply::Opened(id)) => opened.push(id),
            Err(livspeil_desk::Refused::TilesFull) => return opened,
            other => panic!("open a tile: {other:?}"),
        }
    }
}

/// Every tile on the desktop is at least the smallest window.
#[track_caller]
pub fn assert_tiles_roomy(d: &Desktop) {
    let min = livspeil_desk::limits::MIN_WINDOW;
    for i in 0..d.workspaces().len() {
        for s in d.stack_on(i).filter(|s| s.is_tiled()) {
            let r = s.rect();
            assert!(
                r.width >= min.width - 0.01 && r.height >= min.height - 0.01,
                "{} is {r:?}",
                s.id()
            );
        }
    }
}
