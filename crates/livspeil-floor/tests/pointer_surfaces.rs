// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later
#![cfg(target_os = "linux")]

//! Which surface of a window has the pointer: the topmost one there that
//! takes it (A120).

use std::os::unix::net::UnixStream;
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

use livspeil_floor::server::{Constraint, FromFloor, Server, ServerOptions, ToFloor, WindowId};
use livspeil_floor::testclient::{ClientConfig, TestClient};
use wayland_client::protocol::wl_surface::WlSurface;
use wayland_client::{Connection, EventQueue, Proxy};

const LEFT: u32 = 0x110;
/// Where the page is in the window, and how big.
const PAGE: (i32, i32) = (60, 40);
const PAGE_SIZE: (u32, u32) = (200, 150);

struct Fx {
    server: Server,
    told: Receiver<FromFloor>,
    client: TestClient,
    queue: EventQueue<TestClient>,
    window: Option<WindowId>,
    constraint: Option<Constraint>,
}

impl Fx {
    /// A window (480 by 300) that is open and has the keyboard.
    fn new() -> Fx {
        let options = ServerOptions {
            listen: false,
            xwayland: false,
            ..ServerOptions::default()
        };
        let (server, told) = Server::start(options, || {}).expect("server");
        let (ours, theirs) = UnixStream::pair().expect("pair");
        server.send(ToFloor::AddClient(ours));
        let conn = Connection::from_socket(theirs).expect("connection");
        let (client, queue) = TestClient::new(&conn, ClientConfig::default()).expect("client");
        let mut fx = Fx {
            server,
            told,
            client,
            queue,
            window: None,
            constraint: None,
        };
        let start = Instant::now();
        while fx.window.is_none() {
            assert!(start.elapsed() < Duration::from_secs(5), "no window");
            fx.settle();
        }
        let window = fx.window();
        fx.server.send(ToFloor::KeyboardFocus {
            window,
            focused: true,
        });
        fx.settle();
        fx
    }

    fn window(&self) -> WindowId {
        self.window.expect("open")
    }

    /// The client and the server have heard each other, and Live both.
    fn settle(&mut self) {
        for _ in 0..3 {
            self.queue.roundtrip(&mut self.client).expect("alive");
        }
        for told in self.told.try_iter() {
            match told {
                FromFloor::Opened { window, .. } => self.window = Some(window),
                FromFloor::Pointer { constraint, .. } => self.constraint = Some(constraint),
                FromFloor::Frame { window, frame } => {
                    self.server
                        .send(ToFloor::SurfaceFrameDone { window, frame });
                }
                _ => {}
            }
        }
    }

    /// A page in the window, in a surface of its own, drawn.
    fn page(&mut self) -> WlSurface {
        let qh = self.queue.handle();
        let page = self.client.create_subsurface(&qh, PAGE).expect("offered");
        self.client.draw_subsurface(&page, &qh, PAGE_SIZE, 200);
        self.settle();
        page
    }

    /// The window's own surface leaves the page's place to it, and is above it.
    fn above_the_page(&mut self, page: &WlSurface) {
        let root = self.client.window_surface();
        let ((x, y), (w, h)) = (PAGE, PAGE_SIZE);
        let hole = (x, y, w.cast_signed(), h.cast_signed());
        self.client
            .take_pointer_in(&root, &[(0, 0, 1 << 24, 1 << 24)], &[hole]);
        self.client.place_subsurface_below(page, &root);
        root.commit();
        self.settle();
    }

    /// The pointer is at a place in the window.
    fn point(&mut self, x: f64, y: f64) {
        let window = self.window();
        self.server.send(ToFloor::PointerMotion {
            window,
            x,
            y,
            relative: None,
        });
        self.settle();
    }

    fn button(&mut self, pressed: bool) {
        self.server.send(ToFloor::PointerButton {
            button: LEFT,
            pressed,
        });
        self.settle();
    }

    /// The surface with the pointer, and where on it that is.
    fn on(&self, surface: &WlSurface) -> Option<(f64, f64)> {
        let has = self.client.pointer_focus;
        let its = has && self.client.pointer_surface == Some(surface.id());
        its.then_some(self.client.pointer_at)
    }
}

/// N258: Ardia and other browsers built like it. The page is a surface below
/// the window's own, which leaves its place out of what it takes.
#[test]
fn n258_a_page_below_its_windows_surface_has_the_pointer_where_that_leaves_it_out() {
    let mut fx = Fx::new();
    let root = fx.client.window_surface();
    let page = fx.page();
    fx.above_the_page(&page);
    fx.point(10.0, 60.0);
    assert_eq!(fx.on(&root), Some((10.0, 60.0)), "the sidebar");
    fx.point(100.0, 60.0);
    assert_eq!(fx.on(&page), Some((40.0, 20.0)), "the page");
    fx.button(true);
    // A drag out of the page is the page's until the button is let go.
    fx.point(10.0, 60.0);
    assert_eq!(fx.on(&page), Some((-50.0, 20.0)));
    fx.button(false);
    assert_eq!(fx.client.buttons, [(LEFT, true), (LEFT, false)]);
    fx.point(10.0, 60.0);
    assert_eq!(fx.on(&root), Some((10.0, 60.0)));
    fx.point(100.0, 60.0);
    fx.server.send(ToFloor::PointerAxis {
        x: 0.0,
        y: 15.0,
        steps: Some((0, 120)),
    });
    fx.settle();
    assert_eq!(fx.on(&page), Some((40.0, 20.0)));
    assert!(fx.client.scrolled > 0.0, "the wheel turns the page");
}

/// N258, in a window with a shadow around it: the places are in the visible
/// part, and each surface hears its own.
#[test]
fn n258_b_a_window_with_a_shadow_has_its_page_where_it_is_seen() {
    let mut fx = Fx::new();
    let root = fx.client.window_surface();
    let page = fx.page();
    fx.client.set_geometry(20, 12, 440, 276);
    fx.above_the_page(&page);
    fx.point(10.0, 60.0);
    assert_eq!(fx.on(&root), Some((30.0, 72.0)));
    // The page starts at (60, 40) of the surface, (40, 28) of what is seen.
    fx.point(40.0, 28.0);
    assert_eq!(fx.on(&page), Some((0.0, 0.0)));
    fx.point(39.0, 28.0);
    assert_eq!(fx.on(&root), Some((59.0, 40.0)));
}

/// N259: a surface that takes the pointer nowhere (a video, Firefox's page)
/// leaves it to the one below, and one that takes it where it is above.
#[test]
fn n259_a_surface_above_has_the_pointer_unless_it_takes_none() {
    let mut fx = Fx::new();
    let root = fx.client.window_surface();
    let page = fx.page();
    fx.point(100.0, 60.0);
    assert_eq!(fx.on(&page), Some((40.0, 20.0)), "above, and takes all");
    fx.point(259.0, 189.0);
    assert_eq!(fx.on(&page), Some((199.0, 149.0)), "its last pixel");
    fx.point(260.0, 190.0);
    assert_eq!(fx.on(&root), Some((260.0, 190.0)), "beside it");

    fx.client.take_pointer_in(&page, &[], &[]);
    page.commit();
    root.commit();
    fx.settle();
    fx.point(100.0, 60.0);
    assert_eq!(fx.on(&root), Some((100.0, 60.0)));

    // Nothing takes it: nobody has it, and nobody hears the press.
    fx.client.take_pointer_in(&root, &[(0, 0, 50, 50)], &[]);
    root.commit();
    fx.settle();
    fx.point(100.0, 61.0);
    assert!(!fx.client.pointer_focus);
    fx.button(true);
    fx.button(false);
    assert_eq!(fx.client.buttons, []);
    fx.point(20.0, 20.0);
    assert_eq!(fx.on(&root), Some((20.0, 20.0)));
}

/// N260: the page comes, moves and goes under a pointer that stays: with the
/// next press it has it, as Live says the place with each.
#[test]
fn n260_what_changes_under_a_still_pointer_has_it_at_the_next_place() {
    let mut fx = Fx::new();
    let root = fx.client.window_surface();
    fx.point(100.0, 60.0);
    let page = fx.page();
    fx.point(100.0, 60.0);
    assert_eq!(fx.on(&page), Some((40.0, 20.0)));
    fx.client.move_subsurface(&page, (90, 40));
    root.commit();
    fx.settle();
    fx.point(100.0, 60.0);
    assert_eq!(fx.on(&page), Some((10.0, 20.0)));
    fx.client.unmap_subsurface(&page);
    fx.settle();
    fx.point(100.0, 60.0);
    assert_eq!(fx.on(&root), Some((100.0, 60.0)));
}

/// N262: a menu is dismissed by a press in its window, and that press goes on
/// as a drag past the window's edge (a selection in a terminal): the window
/// has the pointer until the button is let go, and hears that it is.
#[test]
fn n262_a_drag_that_closed_a_menu_ends_where_it_began() {
    let mut fx = Fx::new();
    let root = fx.client.window_surface();
    let page = fx.page();
    fx.above_the_page(&page);
    let qh = fx.queue.handle();
    fx.point(100.0, 60.0);
    fx.button(true);
    let press = fx.client.pointer_serial;
    let menu = fx
        .client
        .create_grabbing_popup(&qh, (80, 40), (300, 200), press);
    menu.expect("offered");
    fx.button(false);
    fx.client.buttons.clear();

    fx.point(100.0, 60.0);
    fx.button(true);
    assert_eq!(fx.client.buttons, [(LEFT, true)]);
    fx.client.destroy_popup();
    fx.settle();
    fx.point(10.0, 60.0);
    assert_eq!(fx.on(&page), Some((-50.0, 20.0)), "over the sidebar");
    fx.point(-30.0, 60.0);
    assert_eq!(fx.on(&page), Some((-90.0, 20.0)), "past the edge");
    fx.button(false);
    assert_eq!(fx.client.buttons, [(LEFT, true), (LEFT, false)]);
    fx.point(10.0, 60.0);
    assert_eq!(fx.on(&root), Some((10.0, 60.0)));
}

/// N263: a press opens a menu, and the button is let go past the edge of both:
/// the window hears it. A drag into the menu is the menu's (N114, N129).
#[test]
fn n263_a_press_that_opened_a_menu_is_let_go_outside_both() {
    let mut fx = Fx::new();
    let root = fx.client.window_surface();
    let qh = fx.queue.handle();
    fx.point(100.0, 60.0);
    fx.button(true);
    let press = fx.client.pointer_serial;
    let menu = fx
        .client
        .create_grabbing_popup(&qh, (80, 40), (300, 200), press);
    let menu = menu.expect("offered");
    fx.settle();
    fx.settle();
    fx.point(310.0, 210.0);
    assert_eq!(fx.on(&menu), Some((10.0, 10.0)));
    fx.point(100.0, 60.0);
    assert_eq!(fx.on(&root), Some((100.0, 60.0)));
    fx.point(-30.0, 60.0);
    assert_eq!(fx.on(&root), Some((-30.0, 60.0)));
    fx.button(false);
    assert_eq!(fx.client.buttons, [(LEFT, true), (LEFT, false)]);
}

/// N264: the window's last pixel goes to where Live draws it, which a
/// fraction may put a little further; what sticks out of the window is not
/// drawn, and has no pointer.
#[test]
fn n264_the_pointer_ends_with_what_is_drawn() {
    let mut fx = Fx::new();
    let root = fx.client.window_surface();
    fx.point(480.3, 60.0);
    assert_eq!(fx.on(&root).map(|at| at.0.floor()), Some(480.0));
    fx.point(481.5, 60.0);
    assert!(!fx.client.pointer_focus);
    let page = fx.page();
    fx.client.move_subsurface(&page, (400, 40));
    root.commit();
    fx.settle();
    fx.point(470.0, 60.0);
    assert_eq!(fx.on(&page), Some((70.0, 20.0)));
    fx.point(500.0, 60.0);
    assert!(!fx.client.pointer_focus);
}

/// N261: a page that locks the pointer (a game) holds it, and loses it when
/// the pointer is no longer its own to hold.
#[test]
fn n261_a_page_can_lock_the_pointer() {
    let mut fx = Fx::new();
    let page = fx.page();
    fx.above_the_page(&page);
    let qh = fx.queue.handle();
    assert!(fx.client.constrain_on(&qh, &page, false), "offered");
    fx.point(10.0, 60.0);
    assert_eq!(fx.constraint, None, "the pointer is not on the page");
    fx.point(100.0, 60.0);
    assert_eq!(fx.constraint, Some(Constraint::Locked));
    fx.server.send(ToFloor::RelativeMotion(
        livspeil_floor::server::RelativeMove {
            dx: 3.0,
            dy: 4.0,
            unaccelerated: None,
        },
    ));
    fx.settle();
    assert_eq!(fx.client.relative_moves.len(), 1);
    fx.point(10.0, 60.0);
    assert_eq!(fx.on(&page), Some((40.0, 20.0)), "it stays");
    let window = fx.window();
    fx.server.send(ToFloor::KeyboardFocus {
        window,
        focused: false,
    });
    fx.settle();
    assert_eq!(fx.constraint, Some(Constraint::Released));
}
