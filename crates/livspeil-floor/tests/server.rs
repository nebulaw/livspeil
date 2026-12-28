// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later
#![cfg(target_os = "linux")]

//! The Floor as Live's protocol-only server (`server`), tested through
//! its messages with a real Wayland client over a socket pair: no display,
//! GPU or compositor. Case ids are those of `docs/test-plan.md`,
//! section N.

use drm::control::Device as _;
use std::{
    fs::{File, OpenOptions},
    os::fd::{AsFd, OwnedFd},
    os::unix::net::UnixStream,
    sync::mpsc::Receiver,
    time::{Duration, Instant},
};

use livspeil_floor::{
    DmabufLayout,
    server::{
        Area, Constraint, ContentKind, Edges, FromFloor, GpuBuffer, MAX_SIDE, Mods, Picture,
        PresentationDiscardReason, PresentedWindow, RelativeMove, Server, ServerOptions,
        SurfaceContent, SurfaceFrame, SurfaceLayout, SurfacePart, SurfacePartId, ToFloor, WindowId,
        XwaylandPolicy,
    },
    testclient::{
        ClientConfig, LayerClientConfig, LayerTestClient, PresentationFeedback, TestClient,
    },
};
use smithay::reexports::wayland_protocols::xdg::xdg_output::zv1::client::{
    zxdg_output_manager_v1::{self, ZxdgOutputManagerV1},
    zxdg_output_v1::{self, ZxdgOutputV1},
};
use smithay_client_toolkit::reexports::csd_frame::WindowState;
use smithay_client_toolkit::reexports::protocols::xdg::shell::client::xdg_positioner;
use smithay_client_toolkit::shell::wlr_layer::KeyboardInteractivity;
use wayland_client::{
    Connection, Dispatch, DispatchError, EventQueue, Proxy, QueueHandle,
    backend::WaylandError,
    globals::{GlobalListContents, registry_queue_init},
    protocol::{wl_buffer::WlBuffer, wl_surface::WlSurface},
    protocol::{wl_output, wl_output::WlOutput, wl_registry::WlRegistry},
};
use wayland_protocols_misc::zwp_input_method_v2::client::{
    zwp_input_method_manager_v2, zwp_input_method_v2,
};

struct Fx {
    server: Server,
    rx: Receiver<FromFloor>,
    log: Vec<FromFloor>,
    client: TestClient,
    queue: EventQueue<TestClient>,
    /// The client's connection broke (it was disconnected).
    broken: bool,
    /// The protocol error it was sent then: its code and interface.
    error: Option<(u32, String)>,
    /// Generations of root-only frames already acknowledged with
    /// [`Fx::show`]: [`Fx::take_frame`] skips them.
    shown: std::collections::HashSet<u64>,
}

fn server() -> (Server, Receiver<FromFloor>) {
    server_with_options(false, false)
}

fn server_with_layer_shell(layer_shell: bool) -> (Server, Receiver<FromFloor>) {
    server_with_options(layer_shell, false)
}

fn server_with_text_input() -> (Server, Receiver<FromFloor>) {
    server_with_options(false, true)
}

fn server_with_options(layer_shell: bool, text_input: bool) -> (Server, Receiver<FromFloor>) {
    server_answering_unrefreshed(layer_shell, text_input, NO_UNREFRESHED_ANSWER)
}

/// The tests see the refresh rule alone: the hidden windows' answer comes
/// long after any test's deadline, but in the tests made for it.
const NO_UNREFRESHED_ANSWER: Duration = Duration::from_secs(600);

fn server_answering_unrefreshed(
    layer_shell: bool,
    text_input: bool,
    unrefreshed_answer: Duration,
) -> (Server, Receiver<FromFloor>) {
    Server::start(
        ServerOptions {
            output: (1280, 800),
            scale: 1.0,
            listen: false,
            xwayland: true,
            xwayland_policy: XwaylandPolicy::default(),
            presentation: false,
            layer_shell,
            text_input,
            unrefreshed_answer,
        },
        || {},
    )
    .expect("server")
}

/// The only fixture that advertises physical presentation feedback. Keeping
/// this opt-in separate from the ordinary server helper makes accidental
/// production-style protocol enablement visible at each acceptance test.
fn presentation_server() -> (Server, Receiver<FromFloor>) {
    Server::start(
        ServerOptions {
            output: (1280, 800),
            scale: 1.0,
            listen: false,
            xwayland: true,
            xwayland_policy: XwaylandPolicy::default(),
            presentation: true,
            layer_shell: false,
            text_input: false,
            unrefreshed_answer: NO_UNREFRESHED_ANSWER,
        },
        || {},
    )
    .expect("presentation server")
}

struct LayerFx {
    server: Server,
    rx: Receiver<FromFloor>,
    log: Vec<FromFloor>,
    client: LayerTestClient,
    queue: EventQueue<LayerTestClient>,
    broken: bool,
    error: Option<(u32, String)>,
}

fn layer_client_of(
    server: &Server,
    cfg: LayerClientConfig,
) -> (LayerTestClient, EventQueue<LayerTestClient>) {
    let (ours, theirs) = UnixStream::pair().expect("socket pair");
    server.send(ToFloor::AddClient(ours));
    let conn = Connection::from_socket(theirs).expect("connection");
    LayerTestClient::new(&conn, cfg).expect("layer client")
}

fn layer_fx() -> LayerFx {
    layer_fx_with(LayerClientConfig::default())
}

fn layer_fx_with(cfg: LayerClientConfig) -> LayerFx {
    let (server, rx) = server_with_layer_shell(true);
    let (client, queue) = layer_client_of(&server, cfg);
    LayerFx {
        server,
        rx,
        log: Vec::new(),
        client,
        queue,
        broken: false,
        error: None,
    }
}

impl LayerFx {
    fn step(&mut self) {
        if !self.broken
            && let Err(error) = self.queue.roundtrip(&mut self.client)
        {
            self.broken = true;
            if let DispatchError::Backend(WaylandError::Protocol(protocol)) = error {
                self.error = Some((protocol.code, protocol.object_interface));
            }
        }
        while let Ok(message) = self.rx.try_recv() {
            self.log.push(message);
        }
        if self.broken {
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn until(&mut self, mut done: impl FnMut(&LayerTestClient) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !done(&self.client) && Instant::now() < deadline {
            self.step();
        }
        assert!(done(&self.client), "layer client never got there");
    }

    fn expect<T>(&mut self, mut f: impl FnMut(&FromFloor) -> Option<T>) -> T {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if let Some(found) = self.log.iter().find_map(&mut f) {
                return found;
            }
            assert!(
                Instant::now() < deadline,
                "layer message not said; server said {:?}",
                self.log
            );
            self.step();
        }
    }
}

fn client_of(server: &Server, cfg: ClientConfig) -> (TestClient, EventQueue<TestClient>) {
    let (ours, theirs) = UnixStream::pair().expect("socket pair");
    server.send(ToFloor::AddClient(ours));
    let conn = Connection::from_socket(theirs).expect("connection");
    TestClient::new(&conn, cfg).expect("client")
}

/// Minimal input-method client used only by the opt-in protocol lifecycle
/// tests. It deliberately does not create a popup or keyboard grab: the
/// activation/deactivation events are enough to prove that Floor withdraws
/// Smithay's text-input state across focus and VT transitions.
struct InputMethodClient {
    _manager: zwp_input_method_manager_v2::ZwpInputMethodManagerV2,
    _seat: wayland_client::protocol::wl_seat::WlSeat,
    _input_method: zwp_input_method_v2::ZwpInputMethodV2,
    pub activated: u32,
    pub deactivated: u32,
    pub done: u32,
}

impl InputMethodClient {
    /// Commit the text-input state serial supplied by the IME. The fixture
    /// uses both an impossible serial and the first valid serial to exercise
    /// Smithay's discard-state boundary without fabricating compositor state.
    fn commit(&self, serial: u32) {
        self._input_method.commit(serial);
    }
}

fn input_method_client_of(server: &Server) -> (InputMethodClient, EventQueue<InputMethodClient>) {
    let (ours, theirs) = UnixStream::pair().expect("socket pair");
    server.send(ToFloor::AddClient(ours));
    let conn = Connection::from_socket(theirs).expect("input-method connection");
    let (globals, queue) = registry_queue_init(&conn).expect("input-method globals");
    let qh = queue.handle();
    let seat = globals
        .bind::<wayland_client::protocol::wl_seat::WlSeat, _, _>(&qh, 1..=5, ())
        .expect("seat");
    let manager = globals
        .bind::<zwp_input_method_manager_v2::ZwpInputMethodManagerV2, _, _>(&qh, 1..=1, ())
        .expect("input-method manager");
    let input_method = manager.get_input_method(&seat, &qh, ());
    (
        InputMethodClient {
            _manager: manager,
            _seat: seat,
            _input_method: input_method,
            activated: 0,
            deactivated: 0,
            done: 0,
        },
        queue,
    )
}

impl Dispatch<wayland_client::protocol::wl_seat::WlSeat, ()> for InputMethodClient {
    fn event(
        _: &mut Self,
        _: &wayland_client::protocol::wl_seat::WlSeat,
        _: wayland_client::protocol::wl_seat::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wayland_client::protocol::wl_registry::WlRegistry, GlobalListContents>
    for InputMethodClient
{
    fn event(
        _: &mut Self,
        _: &wayland_client::protocol::wl_registry::WlRegistry,
        _: wayland_client::protocol::wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<zwp_input_method_manager_v2::ZwpInputMethodManagerV2, ()> for InputMethodClient {
    fn event(
        _: &mut Self,
        _: &zwp_input_method_manager_v2::ZwpInputMethodManagerV2,
        _: zwp_input_method_manager_v2::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<zwp_input_method_v2::ZwpInputMethodV2, ()> for InputMethodClient {
    fn event(
        state: &mut Self,
        _: &zwp_input_method_v2::ZwpInputMethodV2,
        event: zwp_input_method_v2::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            zwp_input_method_v2::Event::Activate => {
                state.activated = state.activated.saturating_add(1);
            }
            zwp_input_method_v2::Event::Deactivate => {
                state.deactivated = state.deactivated.saturating_add(1);
            }
            zwp_input_method_v2::Event::Done => state.done = state.done.saturating_add(1),
            _ => {}
        }
    }
}

fn fx() -> Fx {
    fx_from(server())
}

fn text_input_fx() -> Fx {
    fx_from(server_with_text_input())
}

fn presentation_fx() -> Fx {
    fx_from(presentation_server())
}

fn fx_from(server: (Server, Receiver<FromFloor>)) -> Fx {
    fx_with(server, ClientConfig::default())
}

fn fx_with((server, rx): (Server, Receiver<FromFloor>), cfg: ClientConfig) -> Fx {
    let (client, queue) = client_of(&server, cfg);
    Fx {
        server,
        rx,
        log: Vec::new(),
        client,
        queue,
        broken: false,
        error: None,
        shown: std::collections::HashSet::new(),
    }
}

/// Let the application and input-method clients both drain their protocol
/// queues. Keeping this in one fixture helper makes lifecycle assertions
/// deterministic and ensures a test never observes only one side of the
/// paired text-input/IME transition.
fn text_input_step(
    fx: &mut Fx,
    input_method: &mut InputMethodClient,
    input_method_queue: &mut EventQueue<InputMethodClient>,
) {
    fx.step();
    input_method_queue
        .roundtrip(input_method)
        .expect("input-method client");
}

impl Fx {
    /// Let the client and the server talk once.
    fn step(&mut self) {
        if !self.broken
            && let Err(e) = self.queue.roundtrip(&mut self.client)
        {
            self.broken = true;
            if let DispatchError::Backend(WaylandError::Protocol(p)) = e {
                self.error = Some((p.code, p.object_interface));
            }
        }
        while let Ok(m) = self.rx.try_recv() {
            self.log.push(m);
        }
        if self.broken {
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// Talk until `done` holds of the client, or five seconds pass.
    fn until(&mut self, mut done: impl FnMut(&TestClient) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !done(&self.client) && Instant::now() < deadline {
            self.step();
        }
        assert!(done(&self.client), "the client never got there");
    }

    /// Talk until the server said something `f` picks, and return it.
    fn expect<T>(&mut self, mut f: impl FnMut(&FromFloor) -> Option<T>) -> T {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if let Some(found) = self.log.iter().find_map(&mut f) {
                return found;
            }
            assert!(
                Instant::now() < deadline,
                "not said; the server said {:?}",
                self.log
            );
            self.step();
        }
    }

    /// The pictures sent so far.
    fn pictures(&self) -> Vec<&Picture> {
        self.log
            .iter()
            .filter_map(|m| root_picture(m).map(|(_, picture)| picture))
            .collect()
    }

    /// Wait for picture number `n` (from 1), and give it back as Live does
    /// once a frame showed it.
    fn show(&mut self, window: WindowId, n: usize) -> Picture {
        let deadline = Instant::now() + Duration::from_secs(5);
        while self.pictures().len() < n {
            assert!(Instant::now() < deadline, "picture {n} never came");
            self.step();
        }
        let (frame, picture) = self
            .log
            .iter()
            .filter_map(|m| match m {
                FromFloor::Frame { frame, .. } => {
                    root_picture(m).map(|(_, picture)| (as_returned(frame), picture.clone()))
                }
                _ => None,
            })
            .nth(n - 1)
            .expect("picture counted above");
        self.shown.insert(frame.generation);
        let generation = frame.generation;
        self.server
            .send(ToFloor::SurfaceFrameDone { window, frame });
        self.refresh(window, generation);
        picture
    }

    /// How the root of the newest frame with a picture of it is shown.
    fn newest_layout(&self) -> SurfaceLayout {
        let mut layouts = self.log.iter().rev().filter_map(root_layout);
        layouts.next().expect("a picture")
    }

    /// The popup last told to be at `at` of its window: its number.
    fn popup_at(&mut self, at: (i32, i32)) -> WindowId {
        self.expect(|m| match m {
            FromFloor::Popup { window, x, y, .. } if (*x, *y) == at => Some(*window),
            _ => None,
        })
    }

    /// The pointer is at a place in `window`, a popup for its own part.
    fn point(&mut self, window: WindowId, (x, y): (f64, f64)) {
        self.server.send(ToFloor::PointerMotion {
            window,
            x,
            y,
            relative: None,
        });
    }

    /// A refresh of the output that shows `window` at `generation`, as a
    /// host sends once per frame it shows: the only thing that answers
    /// frame callbacks (`specs/floor.md`, part 6, invariant 1).
    fn refresh(&mut self, window: WindowId, generation: u64) {
        self.server.send(ToFloor::Presented {
            windows: vec![PresentedWindow {
                window,
                generation,
                zero_copy: false,
            }],
            time: None,
            sequence: 0,
            refresh_mhz: 0,
        });
    }

    /// Give back the root-only frame that lent `picture`, as Live does
    /// once it uploaded it.
    fn return_picture(&mut self, window: WindowId, picture: &Picture) {
        let frame = frame_lending(&self.log, window, picture).expect("the frame that lent it");
        self.server
            .send(ToFloor::SurfaceFrameDone { window, frame });
    }

    /// Give back the window's latest GPU root frame as Live does once it
    /// shows the buffer: with `Keep` in its place, held by the showing
    /// until [`ToFloor::Release`].
    fn return_gpu_root(&mut self, window: WindowId) {
        let frame = self
            .log
            .iter()
            .rev()
            .find_map(|m| match m {
                FromFloor::Frame { window: w, frame } if *w == window => {
                    root_buffer(m).map(|_| as_returned(frame))
                }
                _ => None,
            })
            .expect("a GPU root frame");
        let generation = frame.generation;
        self.server
            .send(ToFloor::SurfaceFrameDone { window, frame });
        self.refresh(window, generation);
    }

    /// Remove every frame for `window` sent so far.
    fn drop_frames(&mut self, window: WindowId) {
        self.log.retain(
            |message| !matches!(message, FromFloor::Frame { window: w, .. } if *w == window),
        );
    }

    /// Take the window's first root picture frame, not returned yet.
    fn root_frame(&mut self, window: WindowId) -> SurfaceFrame {
        let frame = self.take_frame(window);
        assert!(frame.is_root_only(), "a root-only frame");
        frame
    }

    /// Remove and return the next complete surface frame for `window`.
    fn take_frame(&mut self, window: WindowId) -> SurfaceFrame {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if let Some(position) = self.log.iter().position(|message| {
                matches!(message, FromFloor::Frame { window: w, frame }
                    if *w == window && !self.shown.contains(&frame.generation))
            }) {
                let FromFloor::Frame { frame, .. } = self.log.remove(position) else {
                    unreachable!();
                };
                return frame;
            }
            assert!(Instant::now() < deadline, "surface frame never came");
            self.step();
        }
    }

    /// The client's window, once it is open.
    fn opened(&mut self) -> WindowId {
        self.expect(|m| match m {
            FromFloor::Opened { window, .. } => Some(*window),
            _ => None,
        })
    }

    /// Map the fixture window and retire its bootstrap frame so subsequent
    /// commits can be associated with presentation feedback independently.
    fn presentation_window(&mut self) -> WindowId {
        let window = self.opened();
        self.until(|client| {
            client.configured && client.frames_drawn > 0 && client.presentation_clock_id.is_some()
        });
        let frame = self.take_frame(window);
        let generation = frame.generation;
        self.server
            .send(ToFloor::SurfaceFrameDone { window, frame });
        self.refresh(window, generation);
        self.until(|client| client.frames_done > 0);
        window
    }

    /// Request feedback and commit one new root buffer, returning its exact
    /// Floor generation after the real client/server socket exchange.
    fn next_presentation_generation(&mut self, window: WindowId) -> u64 {
        let qh = self.queue.handle();
        assert!(
            self.client.request_presentation_feedback(&qh),
            "presentation global was not advertised"
        );
        self.client.draw_now(&qh);
        let frame = self.take_frame(window);
        let generation = frame.generation;
        self.server
            .send(ToFloor::SurfaceFrameDone { window, frame });
        generation
    }

    fn wait_for_presentation_feedback(&mut self, count: usize) {
        self.until(|client| client.presentation_feedbacks.len() >= count);
    }
}

/// A file of `len` bytes, already unlinked.
fn file(len: u64) -> File {
    static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let path = std::env::temp_dir().join(format!("livspeil-floor-test-{}-{n}", std::process::id()));
    let f = OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .open(&path)
        .expect("temp file");
    let _ = std::fs::remove_file(&path);
    f.set_len(len).expect("size");
    f
}

#[test]
fn n01_a_toplevel_opens_with_its_title_size_and_picture() {
    let mut fx = fx();
    let (title, app_id, size) = fx.expect(|m| match m {
        FromFloor::Opened {
            title,
            app_id,
            size,
            ..
        } => Some((title.clone(), app_id.clone(), *size)),
        _ => None,
    });
    assert_eq!(title, "floor-test-client");
    assert_eq!(app_id, "org.livspeil.floor-test-client");
    assert_eq!(size, (480, 300));
    let picture = fx.expect(|m| root_picture(m).map(|(_, picture)| picture.clone()));
    assert_eq!((picture.width, picture.height), (480, 300));
    assert_eq!(picture.pixels.len(), 480 * 300 * 4);
    // The light block of the fixture, opaque.
    let at = |x: usize, y: usize| {
        let i = (y * 480 + x) * 4;
        picture.pixels[i..i + 4].to_vec()
    };
    assert_eq!(at(30, 30), vec![200, 200, 200, 255]);
    // Server-side decorations: Live draws the frame.
    assert_eq!(
        fx.client.decoration_mode,
        Some(smithay_client_toolkit::shell::xdg::window::DecorationMode::Server)
    );
}

/// Live asks again for a tree it cannot compose (a `Keep` named a part it
/// does not hold, as after losing its GPU): the next frame lends every
/// shared-memory part again instead of keeping them.
#[test]
fn n02b_r_a_resend_lends_a_trees_parts_again() {
    let mut fx = fx();
    let window = fx.opened();
    fx.until(|client| client.configured);
    let qh = fx.queue.handle();
    let child = fx
        .client
        .create_subsurface(&qh, (24, 18))
        .expect("wl_subcompositor");
    fx.client.draw_subsurface(&child, &qh, (32, 20), 220);
    fx.show(window, 1);
    let tree = frame_of(&mut fx, window, 2);
    fx.server.send(ToFloor::SurfaceFrameDone {
        window,
        frame: tree,
    });
    fx.client.move_subsurface(&child, (48, 30));
    let kept = frame_of(&mut fx, window, 2);
    assert!(
        kept.parts
            .iter()
            .all(|part| matches!(part.content, SurfaceContent::Keep))
    );
    fx.server.send(ToFloor::SurfaceFrameDone {
        window,
        frame: kept,
    });

    fx.server.send(ToFloor::Resend {
        window,
        has: Vec::new(),
    });
    let resent = frame_of(&mut fx, window, 2);
    assert!(
        resent
            .parts
            .iter()
            .all(|part| matches!(part.content, SurfaceContent::Picture(_))),
        "a resent tree still kept parts Live asked for"
    );
    fx.server.send(ToFloor::SurfaceFrameDone {
        window,
        frame: resent,
    });
}

/// Create a subsurface of the window and draw it; its part, once Live has it.
fn drawn_child(fx: &mut Fx, window: WindowId, parts: usize) -> (WlSurface, SurfacePartId) {
    let qh = fx.queue.handle();
    let child = fx.client.create_subsurface(&qh, (24, 18));
    let child = child.expect("wl_subcompositor");
    fx.client.draw_subsurface(&child, &qh, (8, 8), 220);
    let frame = frame_of(fx, window, parts);
    let part = frame.parts.last().expect("a part").id;
    fx.server.send(ToFloor::SurfaceFrameDone { window, frame });
    (child, part)
}

/// N269 (A123): a frame names the surfaces taken off the window, so that Live
/// keeps their pictures: not one that was destroyed, and no more than 16, those
/// longest off left out. One left out is lent again, whole, when it is put back.
#[test]
fn n269_a_frame_names_what_was_taken_off_the_window() {
    let mut fx = fx();
    let window = fx.opened();
    fx.until(|client| client.configured);
    fx.show(window, 1);
    let mut off = Vec::new();
    for _ in 0..18 {
        let (child, part) = drawn_child(&mut fx, window, 2);
        fx.client.take_off(&child);
        let frame = frame_of(&mut fx, window, 1);
        off.push((child, part));
        let aside: std::collections::HashSet<_> = frame.aside.iter().map(|part| part.id).collect();
        let newest = off.iter().rev().take(16).map(|(_, part)| *part);
        assert_eq!(aside, newest.collect(), "after {}", off.len());
        fx.server.send(ToFloor::SurfaceFrameDone { window, frame });
    }

    let qh = fx.queue.handle();
    for (at, lent) in [(0, true), (17, false)] {
        let (child, part) = off[at].clone();
        fx.client.put_back(&qh, &child, (24, 18));
        let frame = frame_of(&mut fx, window, 2);
        assert_eq!(frame.parts[1].id, part);
        let picture = match &frame.parts[1].content {
            SurfaceContent::Picture(picture) => {
                assert_eq!(picture.changed, picture.whole(), "{at}");
                true
            }
            _ => false,
        };
        assert_eq!(picture, lent, "{at}");
        fx.server.send(ToFloor::SurfaceFrameDone { window, frame });
        // The surface is the oldest, but the last to be taken off.
        fx.client.take_off(&child);
        let frame = frame_of(&mut fx, window, 1);
        assert!(frame.aside.iter().any(|aside| aside.id == part), "{at}");
        fx.server.send(ToFloor::SurfaceFrameDone { window, frame });
        fx.client.put_back(&qh, &child, (24, 18));
        let frame = frame_of(&mut fx, window, 2);
        assert!(matches!(frame.parts[1].content, SurfaceContent::Keep));
        fx.server.send(ToFloor::SurfaceFrameDone { window, frame });
        fx.client.destroy_subsurface(&child);
        let frame = frame_of(&mut fx, window, 1);
        assert!(frame.aside.iter().all(|aside| aside.id != part), "{at}");
        fx.server.send(ToFloor::SurfaceFrameDone { window, frame });
    }
}

/// N273 (A123): Live lost the picture of a window whose page is off it: the
/// window is one surface now, and its picture is lent again.
#[test]
fn n273_a_window_whose_page_is_off_it_is_sent_again() {
    let mut fx = fx();
    let window = fx.opened();
    fx.until(|client| client.configured);
    fx.show(window, 1);
    let (page, part) = drawn_child(&mut fx, window, 2);
    fx.client.take_off(&page);
    let frame = frame_of(&mut fx, window, 1);
    fx.server.send(ToFloor::SurfaceFrameDone { window, frame });
    let has = vec![part];
    fx.server.send(ToFloor::Resend { window, has });
    let frame = frame_of(&mut fx, window, 1);
    let SurfaceContent::Picture(picture) = &frame.parts[0].content else {
        panic!("not sent again: {frame:?}");
    };
    assert_eq!(picture.changed, picture.whole());
    fx.server.send(ToFloor::SurfaceFrameDone { window, frame });
}

/// N274 (A123): surfaces drawn and taken off while Live returns nothing (its
/// window is on a hidden workspace): no more are named than otherwise. The oldest
/// is put back before its picture is returned, and comes whole once it is.
#[test]
fn n274_what_is_lent_and_taken_off_is_counted_too() {
    let mut fx = fx();
    let window = fx.opened();
    fx.until(|client| client.configured);
    fx.show(window, 1);
    let qh = fx.queue.handle();
    let (mut off, mut waiting) = (Vec::new(), Vec::new());
    let next = |fx: &mut Fx, waiting: &mut Vec<_>, parts: usize| loop {
        let frame = fx.take_frame(window);
        let done = frame.parts.len() == parts;
        assert!(frame.aside.len() <= 16, "{}", frame.aside.len());
        waiting.push(frame);
        if done {
            break;
        }
    };
    for _ in 0..18 {
        let child = fx.client.create_subsurface(&qh, (24, 18)).expect("one");
        fx.client.draw_subsurface(&child, &qh, (8, 8), 220);
        next(&mut fx, &mut waiting, 2);
        fx.client.take_off(&child);
        next(&mut fx, &mut waiting, 1);
        off.push(child);
    }
    fx.client.put_back(&qh, &off[0], (24, 18));
    for _ in 0..5 {
        fx.step();
    }
    for frame in waiting {
        fx.server.send(ToFloor::SurfaceFrameDone { window, frame });
    }
    let frame = frame_of(&mut fx, window, 2);
    let SurfaceContent::Picture(picture) = &frame.parts[1].content else {
        panic!("not lent: {frame:?}");
    };
    assert_eq!(picture.changed, picture.whole());
    fx.server.send(ToFloor::SurfaceFrameDone { window, frame });
}

/// N275 (A123, D109): Live shows the window's buffer and has no memory for its
/// own copy of it, and asks again and again. The buffer comes each time, however
/// often, and is the client's again once Live gives it back once.
#[test]
fn n275_a_buffer_asked_for_many_times_is_held_once() {
    let mut fx = fx_offering(vec![(ARGB, LINEAR)]);
    let window = fx.opened();
    fx.until(|client| client.configured);
    let qh = fx.queue.handle();
    fx.show(window, 1);
    let plane = file(480 * 300 * 4);
    let buffer = fx
        .client
        .dmabuf_buffer(&qh, plane.as_fd(), 480, 300, 480 * 4, ARGB, LINEAR)
        .expect("dmabuf buffer");
    fx.client.attach(&buffer, 480, 300);
    let mut frame = frame_with_buffer(&mut fx, window);
    let shown = std::mem::replace(&mut frame.parts[0].content, SurfaceContent::Keep);
    let SurfaceContent::Buffer(shown) = shown else {
        panic!("not a buffer");
    };
    fx.server.send(ToFloor::SurfaceFrameDone { window, frame });
    let child = fx.client.create_subsurface(&qh, (24, 18)).expect("one");
    fx.client.draw_subsurface(&child, &qh, (8, 8), 220);
    for _ in 0..20 {
        let mut frame = frame_with_buffer(&mut fx, window);
        for part in &mut frame.parts {
            if matches!(part.content, SurfaceContent::Buffer(_)) {
                part.content = SurfaceContent::Keep;
            }
        }
        fx.server.send(ToFloor::SurfaceFrameDone { window, frame });
        let has = Vec::new();
        fx.server.send(ToFloor::Resend { window, has });
    }
    let id = wayland_client::Proxy::id(&buffer);
    assert!(!fx.client.released.contains(&id), "still shown");
    fx.server.send(ToFloor::Release {
        id: shown.id,
        upto: shown.commit,
    });
    fx.until(|client| client.released.contains(&id));
}

/// N270 (A123): Live lost one part of a window and says which it has: only the
/// lost one is lent again.
#[test]
fn n270_only_what_live_does_not_have_is_sent_again() {
    let mut fx = fx();
    let window = fx.opened();
    fx.until(|client| client.configured);
    fx.show(window, 1);
    let (_, kept) = drawn_child(&mut fx, window, 2);
    let (_, lost) = drawn_child(&mut fx, window, 3);
    fx.server.send(ToFloor::Resend {
        window,
        has: vec![kept],
    });
    let frame = frame_of(&mut fx, window, 3);
    for part in &frame.parts {
        let lent = matches!(part.content, SurfaceContent::Picture(_));
        assert_eq!(lent, part.id != kept, "{part:?}; lost {lost:?}");
    }
    fx.server.send(ToFloor::SurfaceFrameDone { window, frame });
}

#[test]
fn n02b_a_subsurface_is_emitted_in_painter_order_and_can_be_returned() {
    let mut fx = fx();
    let window = fx.opened();
    fx.until(|client| client.configured);
    let qh = fx.queue.handle();
    let child = fx
        .client
        .create_subsurface(&qh, (24, 18))
        .expect("wl_subcompositor");
    fx.client.draw_subsurface(&child, &qh, (32, 20), 220);

    // The initial root picture is still lent through the legacy single-part
    // path. Returning it must let the pending tree frame continue, rather
    // than losing the child update.
    fx.show(window, 1);
    let frame = fx.take_frame(window);
    // The initial legacy root picture already crossed the content boundary,
    // so the first complete tree snapshot may legitimately be generation 2.
    assert_ne!(frame.generation, 0);
    assert_eq!(frame.parts.len(), 2);
    assert_eq!(frame.parts[0].offset, (0, 0));
    assert_eq!(frame.parts[1].offset, (24, 18));
    assert!(matches!(frame.parts[0].content, SurfaceContent::Picture(_)));
    assert!(matches!(frame.parts[1].content, SurfaceContent::Picture(_)));
    fx.server.send(ToFloor::SurfaceFrameDone { window, frame });

    fx.client.move_subsurface(&child, (48, 30));
    let frame = fx.take_frame(window);
    assert_eq!(frame.parts[1].offset, (48, 30));
    assert!(matches!(frame.parts[0].content, SurfaceContent::Keep));
    assert!(matches!(frame.parts[1].content, SurfaceContent::Keep));
    fx.server.send(ToFloor::SurfaceFrameDone { window, frame });

    let second = fx
        .client
        .create_subsurface(&qh, (8, 10))
        .expect("wl_subcompositor");
    fx.client.draw_subsurface(&second, &qh, (16, 12), 140);
    let frame = fx.take_frame(window);
    assert_eq!(frame.parts.len(), 3);
    fx.server.send(ToFloor::SurfaceFrameDone { window, frame });

    fx.client.place_subsurface_above(&child, &second);
    let frame = fx.take_frame(window);
    assert_eq!(frame.parts.len(), 3);
    assert_eq!(frame.parts[1].offset, (8, 10));
    assert_eq!(frame.parts[2].offset, (48, 30));
    assert!(
        frame
            .parts
            .iter()
            .all(|part| matches!(part.content, SurfaceContent::Keep))
    );
    fx.server.send(ToFloor::SurfaceFrameDone { window, frame });

    fx.client.place_subsurface_below(&child, &second);
    let frame = fx.take_frame(window);
    assert_eq!(frame.parts.len(), 3);
    assert_eq!(frame.parts[1].offset, (48, 30));
    assert_eq!(frame.parts[2].offset, (8, 10));
    assert!(
        frame
            .parts
            .iter()
            .all(|part| matches!(part.content, SurfaceContent::Keep))
    );
    fx.server.send(ToFloor::SurfaceFrameDone { window, frame });

    fx.client.unmap_subsurface(&child);
    let frame = fx.take_frame(window);
    assert_eq!(frame.parts.len(), 2);
    assert_eq!(frame.parts[0].offset, (0, 0));
    assert_eq!(frame.parts[1].offset, (8, 10));
    assert!(matches!(frame.parts[0].content, SurfaceContent::Keep));
    fx.server.send(ToFloor::SurfaceFrameDone { window, frame });

    // Replacing the null buffer remaps the same role and keeps its tree order.
    fx.client.draw_subsurface(&child, &qh, (48, 30), 180);
    let frame = fx.take_frame(window);
    assert_eq!(frame.parts.len(), 3);
    assert_eq!(frame.parts[1].offset, (48, 30));
    assert_eq!(frame.parts[2].offset, (8, 10));
    assert!(matches!(frame.parts[0].content, SurfaceContent::Keep));
    fx.server.send(ToFloor::SurfaceFrameDone { window, frame });

    // Destroying a mapped child must also publish a replacement snapshot;
    // no parent commit follows to act as an incidental wake-up.
    let child = fx
        .client
        .create_subsurface(&qh, (24, 18))
        .expect("wl_subcompositor");
    fx.client.draw_subsurface(&child, &qh, (32, 20), 180);
    let frame = fx.take_frame(window);
    fx.server.send(ToFloor::SurfaceFrameDone { window, frame });
    fx.client.destroy_subsurface(&child);
    let frame = fx.take_frame(window);
    assert_eq!(frame.parts.len(), 3);
    assert_eq!(frame.parts[0].offset, (0, 0));
    assert_eq!(frame.parts[1].offset, (48, 30));
    assert_eq!(frame.parts[2].offset, (8, 10));
    assert!(matches!(frame.parts[0].content, SurfaceContent::Keep));
    fx.server.send(ToFloor::SurfaceFrameDone { window, frame });
}

#[test]
fn n02b_c_root_only_and_tree_frames_transfer_the_root_once() {
    let mut fx = fx();
    let window = fx.opened();
    fx.until(|client| client.configured);
    let qh = fx.queue.handle();

    // Establish the legacy root-only presentation first. The root picture is
    // now Floor-owned and must be transferred into the first complete tree
    // frame when a child appears, rather than being duplicated or released
    // before Live can compose it.
    fx.show(window, 1);
    let child = fx
        .client
        .create_subsurface(&qh, (24, 18))
        .expect("wl_subcompositor");
    fx.client.draw_subsurface(&child, &qh, (32, 20), 220);
    let tree = fx.take_frame(window);
    assert_eq!(tree.parts.len(), 2);
    assert!(matches!(tree.parts[0].content, SurfaceContent::Picture(_)));
    assert!(matches!(tree.parts[1].content, SurfaceContent::Picture(_)));
    fx.server.send(ToFloor::SurfaceFrameDone {
        window,
        frame: tree,
    });

    // Removing the child must publish a root-only control frame. Its Keep is
    // a state transition, not a second ownership transfer of the root
    // picture; the client remains connected and the root can be shown again.
    fx.client.destroy_subsurface(&child);
    let root = fx.take_frame(window);
    assert_eq!(root.parts.len(), 1);
    assert!(matches!(root.parts[0].content, SurfaceContent::Keep));
    fx.server.send(ToFloor::SurfaceFrameDone {
        window,
        frame: root,
    });
    assert!(!fx.broken, "root/tree transition disconnected the client");
}

#[test]
fn n02b_q_repeated_move_only_frames_retain_content_without_new_pictures() {
    let mut fx = fx();
    let window = fx.opened();
    fx.until(|client| client.configured);
    let qh = fx.queue.handle();
    let child = fx
        .client
        .create_subsurface(&qh, (24, 18))
        .expect("wl_subcompositor");
    fx.client.draw_subsurface(&child, &qh, (64, 48), 220);
    fx.show(window, 1);
    let frame = fx.take_frame(window);
    fx.server.send(ToFloor::SurfaceFrameDone { window, frame });
    let pictures = fx.pictures().len();

    // Reordering/position-only commits must transfer no new SHM picture.
    // This is the adversarial path that previously took a returned picture
    // before deciding that the part could remain Keep-owned.
    for step in 0..32 {
        fx.client.move_subsurface(&child, (64 + step, 48 + step));
        let frame = fx.take_frame(window);
        assert!(
            frame
                .parts
                .iter()
                .all(|part| matches!(part.content, SurfaceContent::Keep))
        );
        fx.server.send(ToFloor::SurfaceFrameDone { window, frame });
    }
    assert_eq!(fx.pictures().len(), pictures);
}

/// Talk a few times, so the server acts on what was sent to it.
fn settle(fx: &mut Fx) {
    for _ in 0..5 {
        fx.step();
    }
}

/// Live giving frames back answers no callback, nor does a stale or
/// duplicate return: only a refresh that shows the window does
/// (`specs/floor.md`, part 6, invariant 1).
#[test]
fn n02b_p_a_returned_frame_answers_no_callback() {
    let mut fx = fx();
    let window = fx.opened();
    fx.until(|client| client.configured);
    let qh = fx.queue.handle();
    let child = fx
        .client
        .create_subsurface(&qh, (24, 18))
        .expect("wl_subcompositor");
    fx.client.draw_subsurface(&child, &qh, (32, 20), 220);
    fx.show(window, 1);
    let first = fx.take_frame(window);
    settle(&mut fx);
    let before = fx.client.frames_done;

    fx.client.paint(&qh, (0, 0, 1, 1), |_, _| 80);
    settle(&mut fx);
    let old_generation = first.generation;
    fx.server.send(ToFloor::SurfaceFrameDone {
        window,
        frame: first,
    });
    let second = fx.take_frame(window);
    let stale = SurfaceFrame {
        generation: old_generation,
        root: second.root,
        parts: second
            .parts
            .iter()
            .map(|part| SurfacePart {
                id: part.id,
                offset: part.offset,
                layout: part.layout,
                content: SurfaceContent::Keep,
            })
            .collect(),
        aside: Vec::new(),
    };
    fx.server.send(ToFloor::SurfaceFrameDone {
        window,
        frame: stale,
    });
    let generation = second.generation;
    fx.server.send(ToFloor::SurfaceFrameDone {
        window,
        frame: second,
    });
    settle(&mut fx);
    assert_eq!(
        fx.client.frames_done, before,
        "a return answered a callback"
    );

    fx.refresh(window, generation);
    fx.until(|client| client.frames_done > before);
}

/// A window that is one surface follows the same rule: callbacks made
/// while its picture is lent wait for the refresh, not for the picture.
#[test]
fn n02b_p_root_picture_callbacks_wait_for_the_refresh() {
    let mut fx = fx();
    let window = fx.opened();
    fx.until(|client| client.configured);
    let qh = fx.queue.handle();
    let first = fx.root_frame(window);
    let before = fx.client.frames_done;

    fx.client.paint(&qh, (0, 0, 1, 1), |_, _| 80);
    settle(&mut fx);
    assert!(matches!(first.parts[0].content, SurfaceContent::Picture(_)));
    fx.server.send(ToFloor::SurfaceFrameDone {
        window,
        frame: first,
    });
    let second = fx.take_frame(window);
    assert!(matches!(
        second.parts[0].content,
        SurfaceContent::Picture(_)
    ));
    let generation = second.generation;
    fx.server.send(ToFloor::SurfaceFrameDone {
        window,
        frame: second,
    });
    settle(&mut fx);
    assert_eq!(
        fx.client.frames_done, before,
        "a return answered a callback"
    );

    // Both commits' callbacks: the one filed with the first frame and the
    // one filed with the second.
    fx.refresh(window, generation);
    fx.until(|client| client.frames_done >= before + 2);
    settle(&mut fx);
    assert_eq!(fx.client.frames_done, before + 2);
}

/// A popup is shown for itself: the refresh that shows it answers its callback.
#[test]
fn n02b_r_a_popups_frame_callback_waits_for_a_refresh_that_shows_it() {
    let mut fx = fx();
    let window = fx.opened();
    fx.until(|client| client.configured);
    let qh = fx.queue.handle();
    let popup = fx
        .client
        .create_popup(&qh, (80, 40), (30, 20))
        .expect("xdg popup");
    let menu = fx.popup_at((30, 20));
    fx.show(window, 1);
    let first = fx.take_frame(menu);
    settle(&mut fx);
    let before = fx.client.frames_done;

    fx.client.request_frame_on(&popup, &qh);
    settle(&mut fx);
    fx.server.send(ToFloor::SurfaceFrameDone {
        window: menu,
        frame: first,
    });
    let second = fx.take_frame(menu);
    let generation = second.generation;
    fx.server.send(ToFloor::SurfaceFrameDone {
        window: menu,
        frame: second,
    });
    settle(&mut fx);
    assert_eq!(fx.client.frames_done, before);

    fx.refresh(menu, generation);
    fx.until(|client| client.frames_done > before);
}

/// A commit that only asks for a callback (a client pacing itself on an
/// idle window) is sent as a `Keep` frame and answered at the next refresh,
/// even before Live takes the frame; giving it back answers nothing more.
#[test]
fn n02b_q_callback_only_commit_is_answered_at_the_refresh() {
    let mut fx = fx();
    let window = fx.opened();
    fx.until(|client| client.configured);
    let qh = fx.queue.handle();
    fx.show(window, 1);
    settle(&mut fx);
    let before = fx.client.frames_done;
    fx.client.request_frame(&qh);

    let frame = fx.take_frame(window);
    assert!(frame.is_root_only());
    assert!(matches!(frame.parts[0].content, SurfaceContent::Keep));
    settle(&mut fx);
    assert_eq!(fx.client.frames_done, before);

    fx.refresh(window, frame.generation);
    fx.until(|client| client.frames_done == before + 1);
    fx.server.send(ToFloor::SurfaceFrameDone { window, frame });
    settle(&mut fx);
    assert_eq!(fx.client.frames_done, before + 1);
}

/// Live may show a newer frame of a window before it takes an older one (a
/// single pending store folds a superseded frame into the newer one): the
/// refresh answers the callbacks of every generation filed, and the late
/// returns answer nothing twice.
#[test]
fn n02b_q_a_refresh_answers_every_generation_filed() {
    let mut fx = fx();
    let window = fx.opened();
    fx.until(|client| client.configured);
    let qh = fx.queue.handle();
    fx.show(window, 1);
    settle(&mut fx);
    let before = fx.client.frames_done;

    fx.client.request_frame(&qh);
    let older = fx.take_frame(window);
    fx.client.request_frame(&qh);
    let newer = fx.take_frame(window);
    assert!(older.generation < newer.generation);
    assert_eq!(fx.client.frames_done, before);

    fx.refresh(window, newer.generation);
    fx.until(|client| client.frames_done >= before + 2);
    for frame in [newer, older] {
        fx.server.send(ToFloor::SurfaceFrameDone { window, frame });
    }
    settle(&mut fx);
    assert_eq!(fx.client.frames_done, before + 2);
}

/// A mapped window no refresh shows (hidden, or a host that draws nothing)
/// is answered by the slow tick, so its client goes on; an unmapped one is
/// not.
#[test]
fn n02b_s_an_unrefreshed_window_is_answered_by_the_slow_tick() {
    let mut fx = fx_from(server_answering_unrefreshed(
        false,
        false,
        Duration::from_millis(100),
    ));
    let window = fx.opened();
    fx.until(|client| client.configured);
    let qh = fx.queue.handle();
    fx.show(window, 1);
    settle(&mut fx);
    let before = fx.client.frames_done;

    fx.client.request_frame(&qh);
    let _kept = fx.take_frame(window);
    fx.until(|client| client.frames_done > before);

    let answered = fx.client.frames_done;
    fx.client.request_frame(&qh);
    fx.client.unmap();
    let deadline = Instant::now() + Duration::from_millis(500);
    while Instant::now() < deadline {
        fx.step();
    }
    assert_eq!(
        fx.client.frames_done, answered,
        "an unmapped window was answered"
    );
}

#[test]
fn n02b_s_hidden_root_callback_is_not_completed_while_unmapped() {
    let mut fx = fx();
    let window = fx.opened();
    fx.until(|client| client.configured);
    let qh = fx.queue.handle();

    fx.show(window, 1);
    fx.step();
    fx.client.request_frame(&qh);
    let first = fx.take_frame(window);
    let callbacks_before = fx.client.frames_done;

    // A callback requested by the last mapped commit must not be completed
    // by the unmap itself: there is no visible generation to present while
    // the root has no buffer.
    fx.client.request_frame(&qh);
    fx.client.unmap();
    for _ in 0..5 {
        fx.step();
    }
    assert_eq!(fx.client.frames_done, callbacks_before);

    // Return the held mapped generation so the fixture can release its
    // ownership cleanly. The later-generation callback rule is covered by
    // the delayed-root and popup tests above; this case isolates visibility.
    fx.server.send(ToFloor::SurfaceFrameDone {
        window,
        frame: first,
    });
    for _ in 0..5 {
        fx.step();
    }
}

#[test]
fn n02b_l_an_xdg_popup_is_a_surface_of_its_own() {
    let mut fx = fx();
    let window = fx.opened();
    fx.until(|client| client.configured);
    let qh = fx.queue.handle();
    fx.client
        .create_popup(&qh, (80, 40), (30, 20))
        .expect("xdg popup");
    fx.until(|client| client.popup_configured);
    assert_eq!(fx.client.popup_geometry, Some(((30, 20), (80, 40))));
    let (menu, over, size) = fx.expect(|m| match m {
        FromFloor::Popup {
            window,
            over,
            x: 30,
            y: 20,
            size,
            ..
        } => Some((*window, *over, *size)),
        _ => None,
    });
    assert_eq!((over, size), (window, (80, 40)));
    let frame = fx.take_frame(menu);
    assert_eq!(frame.parts.len(), 1);
    assert!(matches!(frame.parts[0].content, SurfaceContent::Picture(_)));
    fx.server.send(ToFloor::SurfaceFrameDone {
        window: menu,
        frame,
    });
    // Its window's frames do not change for it.
    fx.show(window, 1);
    let root = frames_sent(&mut fx, window);
    assert!(root.iter().all(|frame| frame.parts.len() == 1));
    assert!(!fx.client.popup_done);

    assert!(fx.client.reposition_popup((60, 25), 7));
    fx.until(|client| client.popup_geometry == Some(((60, 25), (80, 40))));
    assert_eq!(fx.popup_at((60, 25)), menu);

    fx.client.destroy_popup();
    fx.expect(|m| matches!(m, FromFloor::Closed(w) if *w == menu).then_some(()));
}

#[test]
fn n02b_l_popup_constraints_keep_an_edge_menu_inside_the_output() {
    let mut fx = fx();
    let _window = fx.opened();
    fx.until(|client| client.configured);
    let qh = fx.queue.handle();
    let _popup = fx
        .client
        .create_popup_with_constraints(
            &qh,
            (80, 40),
            (1260, 780),
            xdg_positioner::ConstraintAdjustment::SlideX
                | xdg_positioner::ConstraintAdjustment::SlideY,
        )
        .expect("xdg popup");
    fx.until(|client| client.popup_configured);

    assert_eq!(fx.client.popup_geometry, Some(((1200, 760), (80, 40))));
}

#[test]
fn n02b_l_popup_constraints_follow_an_output_resize() {
    let mut fx = fx();
    let _window = fx.opened();
    fx.until(|client| client.configured);
    let qh = fx.queue.handle();
    let _popup = fx
        .client
        .create_reactive_popup_with_constraints(
            &qh,
            (80, 40),
            (1260, 780),
            xdg_positioner::ConstraintAdjustment::SlideX
                | xdg_positioner::ConstraintAdjustment::SlideY,
        )
        .expect("xdg popup");
    fx.until(|client| client.popup_configured);
    assert_eq!(fx.client.popup_geometry, Some(((1200, 760), (80, 40))));
    for _ in 0..20 {
        fx.step();
    }

    // The output becomes smaller while the popup stays mapped. A reactive
    // popup configure must move it to the new edge instead of leaving the
    // rendered and hit-tested geometry outside the output.
    fx.server.send(ToFloor::Output {
        width: 1000,
        height: 700,
        scale: 1.0,
    });
    let deadline = Instant::now() + Duration::from_secs(5);
    while fx.client.popup_geometry != Some(((920, 660), (80, 40))) && Instant::now() < deadline {
        fx.step();
    }
    assert_eq!(
        fx.client.popup_geometry,
        Some(((920, 660), (80, 40))),
        "reactive popup geometry after output resize"
    );
}

#[test]
fn n02b_m_xdg_popup_grab_routes_pointer_and_keys_and_ends_on_a_press_outside() {
    let mut fx = fx();
    let window = fx.opened();
    fx.until(TestClient::has_seat);

    // The grab serial must come from a real pointer press delivered to this
    // client. A popup cannot manufacture authority to capture input.
    fx.server.send(ToFloor::PointerMotion {
        window,
        x: 10.0,
        y: 10.0,
        relative: None,
    });
    fx.until(|client| client.pointer_focus);
    fx.server.send(ToFloor::PointerButton {
        button: 0x110,
        pressed: true,
    });
    fx.until(|client| client.buttons == [(0x110, true)]);
    let grab_serial = fx.client.pointer_serial;
    fx.server.send(ToFloor::PointerButton {
        button: 0x110,
        pressed: false,
    });
    fx.until(|client| client.buttons == [(0x110, true), (0x110, false)]);

    let qh = fx.queue.handle();
    let popup = fx
        .client
        .create_grabbing_popup(&qh, (80, 40), (30, 20), grab_serial)
        .expect("xdg popup");
    fx.until(|client| client.popup_configured);
    // One roundtrip more: the Floor has the menu's buffer (it takes the
    // pointer once drawn).
    fx.step();
    assert!(!fx.client.popup_done);

    // The popup is the hit target and receives coordinates in its own
    // surface-local space, not in the parent window's coordinates.
    let menu = fx.popup_at((30, 20));
    fx.point(menu, (5.0, 5.0));
    for _ in 0..5 {
        fx.step();
    }
    assert_eq!(fx.client.pointer_surface, Some(popup.id()));
    assert_eq!(fx.client.pointer_at, (5.0, 5.0));

    // Under the grab a key goes to the menu (arrow keys, typing).
    fx.server.send(ToFloor::Key {
        code: 108,
        pressed: true,
        mods: Mods::default(),
    });
    fx.until(|client| client.keys.contains(&(108, true)));
    assert_eq!(
        fx.client.keyboard_surface,
        Some(popup.id()),
        "the key went to the menu"
    );
    fx.server.send(ToFloor::Key {
        code: 108,
        pressed: false,
        mods: Mods::default(),
    });

    // The pointer leaving the window keeps the menu open (it may be on its
    // way to a submenu past the window's edge): no desktop closes a menu on
    // a move.
    fx.server.send(ToFloor::PointerLeave);
    for _ in 0..10 {
        fx.step();
    }
    assert!(!fx.client.popup_done, "a move closed the menu");

    // A press where no client window is (Live's own UI) closes it.
    fx.server.send(ToFloor::CloseMenus);
    fx.until(|client| client.popup_done);
}

/// N129: a menu closed by its role alone goes, and
/// its surface made a menu again is drawn and takes the pointer where the
/// new menu is.
#[test]
fn n129_a_menu_on_a_reused_surface_takes_the_pointer() {
    let mut fx = fx();
    fx.opened();
    fx.until(|client| client.configured && client.has_seat());
    let qh = fx.queue.handle();
    fx.client
        .create_popup(&qh, (80, 40), (30, 20))
        .expect("xdg popup");
    fx.until(|client| client.popup_configured);
    let first = fx.popup_at((30, 20));
    let surface = fx.client.drop_popup_role().expect("the menu");
    fx.expect(|m| matches!(m, FromFloor::Closed(w) if *w == first).then_some(()));

    fx.client
        .recreate_popup(&qh, &surface, (60, 30), (200, 100))
        .expect("a menu again");
    let again = fx.popup_at((200, 100));
    assert_ne!(first, again);
    fx.point(again, (5.0, 5.0));
    fx.until(|client| client.pointer_surface.is_some());
    fx.step();
    assert_eq!(fx.client.pointer_surface, Some(surface.id()));
    assert_eq!(fx.client.pointer_at, (5.0, 5.0));
}

/// N220 (A15): menus go with what they were opened from, the deepest first:
/// the first menu closed, the window unmapped, the window destroyed.
#[test]
fn n220_menus_close_with_their_parent_deepest_first() {
    let ways: [fn(&mut TestClient); 3] = [
        |client| drop(client.drop_popup_role()),
        |client| client.unmap(),
        |client| client.drop_role(),
    ];
    for (n, close) in ways.into_iter().enumerate() {
        let mut fx = fx();
        fx.opened();
        menu_chain(&mut fx);
        let menu = fx.popup_at((30, 20));
        let submenu = fx.popup_at((100, 30));
        close(&mut fx.client);
        fx.expect(|m| matches!(m, FromFloor::Closed(w) if *w == menu).then_some(()));
        let closed: Vec<WindowId> = fx
            .log
            .iter()
            .filter_map(|m| match m {
                FromFloor::Closed(window) => Some(*window),
                _ => None,
            })
            .filter(|w| [menu, submenu].contains(w))
            .collect();
        assert_eq!(closed, [submenu, menu], "way {n}");
    }
}

/// N223 (A15): a chain of submenus as deep as a client can make it: past a
/// limit a new one is refused, and the window's unmapping closes them all at
/// once, each told that it is done.
#[test]
fn n223_a_deep_chain_of_menus_closes_at_once() {
    let mut fx = fx();
    fx.opened();
    fx.until(|client| client.configured);
    let qh = fx.queue.handle();
    fx.client
        .create_popup(&qh, (80, 40), (30, 20))
        .expect("xdg popup");
    for _ in 0..40 {
        fx.client
            .create_submenu(&qh, (60, 30), (2, 2))
            .expect("submenu");
    }
    settle(&mut fx);
    let refused = fx.client.submenus_done;
    assert!((1..40).contains(&refused), "{refused} refused");
    let start = Instant::now();
    fx.client.unmap();
    fx.until(|client| client.popup_done && client.submenus_done == 40);
    assert!(start.elapsed() < Duration::from_secs(1), "it took too long");
}

/// N224 (A15): one client opens menus without end; another can open its own.
#[test]
fn n224_a_clients_menus_do_not_take_anothers() {
    let mut fx = fx();
    let (mut other, _) = fx.other();
    let qh = fx.queue.handle();
    for _ in 0..300 {
        // Kept by the server: each needs only its window.
        fx.client.leak_popup(&qh, (8, 8), (1, 1));
    }
    settle(&mut fx);
    assert!(fx.client.leaked_done > 0, "no limit");
    let qh = other.queue.handle();
    other
        .client
        .create_popup(&qh, (80, 40), (30, 20))
        .expect("xdg popup");
    fx.until_other(&mut other, |c| c.popup_configured);
    for _ in 0..3 {
        fx.both(&mut other);
    }
    assert!(!other.client.popup_done, "refused for the other's");
}

/// N221 (A15): a menu and its submenu are placed on the output, past their
/// window's edges, and follow it: their places in it are told once while they
/// stay the same, and again when the output's edge moves them.
#[test]
fn n221_menus_are_kept_on_the_output_and_not_in_their_window() {
    use smithay_client_toolkit::reexports::protocols::xdg::shell::client::xdg_positioner::ConstraintAdjustment;
    let mut fx = fx();
    let window = fx.opened();
    fx.until(|client| client.configured);
    fx.server.send(ToFloor::Position {
        window,
        x: 100,
        y: 100,
    });
    let qh = fx.queue.handle();
    let slide = ConstraintAdjustment::SlideX | ConstraintAdjustment::SlideY;
    fx.client
        .create_reactive_popup_with_constraints(&qh, (200, 100), (470, 290), slide)
        .expect("xdg popup");
    // The window is 480 by 300: nearly all of the menu is past its corner.
    let menu = fx.popup_at((470, 290));
    let told = |fx: &Fx| {
        let of_menu =
            |m: &&FromFloor| matches!(m, FromFloor::Popup { window, .. } if *window == menu);
        fx.log.iter().filter(of_menu).count()
    };
    let position = |x, y| ToFloor::Position { window, x, y };
    fx.server.send(position(120, 130));
    settle(&mut fx);
    assert_eq!(told(&fx), 1, "it stays where it was in its window");
    // 1280 by 800: at (900, 500) the menu would pass both edges.
    fx.server.send(position(900, 500));
    assert_eq!(fx.popup_at((1280 - 200 - 900, 800 - 100 - 500)), menu);
}

/// A menu and its submenu, opened without a grab (as Firefox does).
fn menu_chain(fx: &mut Fx) {
    let qh = fx.queue.handle();
    fx.client
        .create_popup(&qh, (80, 40), (30, 20))
        .expect("xdg popup");
    fx.until(|client| client.popup_configured);
    fx.client
        .create_submenu(&qh, (60, 30), (70, 10))
        .expect("submenu");
    fx.until(|client| client.submenus_configured == 1);
    fx.step();
}

/// N113: a press closes every menu but those of the window it lands in, at
/// every level and with or without a grab. A press in the menu's own window
/// is its client's to handle (a click on the menu's parent item, or one
/// that closes the menu itself); a press on another window closes it, and
/// that press still reaches the window.
#[test]
fn n113_a_press_closes_every_menu_but_those_of_the_window_it_lands_in() {
    let mut fx = fx();
    let (mut other, second) = fx.other();
    let first = fx.opened();
    menu_chain(&mut fx);

    let press = |fx: &mut Fx, window, x| {
        fx.server.send(ToFloor::PointerMotion {
            window,
            x,
            y: 5.0,
            relative: None,
        });
        for pressed in [true, false] {
            fx.server.send(ToFloor::PointerButton {
                button: 0x110,
                pressed,
            });
        }
    };
    press(&mut fx, first, 5.0);
    fx.until(|client| client.buttons.contains(&(0x110, false)));
    for _ in 0..5 {
        fx.step();
    }
    assert!(
        !fx.client.popup_done && fx.client.submenus_done == 0,
        "a press in the menu's own window closed it"
    );

    press(&mut fx, second, 5.0);
    fx.until(|client| client.popup_done && client.submenus_done == 1);
    fx.until_other(&mut other, |client| client.buttons.contains(&(0x110, true)));
}

/// N114: a press where no client window is (Live's own interface, the
/// empty desktop) closes every menu at every level, and the pointer leaving
/// a window closes none.
/// What the window says it shows, as Live is told it.
fn contents(fx: &Fx) -> Vec<ContentKind> {
    fx.log
        .iter()
        .filter_map(|m| match m {
            FromFloor::Content { kind, .. } => Some(*kind),
            _ => None,
        })
        .collect()
}

#[test]
fn n118_what_a_window_says_it_shows_reaches_live_once_open_and_on_each_change() {
    use livspeil_floor::testclient::ContentType;
    let mut fx = fx_with(
        server(),
        ClientConfig {
            content: Some(ContentType::Game),
            ..ClientConfig::default()
        },
    );
    let window = fx.opened();
    // Said before the window opened: told right after `Opened`.
    let opened_at = fx
        .log
        .iter()
        .position(|m| matches!(m, FromFloor::Opened { .. }))
        .expect("opened");
    let told_at = fx
        .log
        .iter()
        .position(|m| matches!(m, FromFloor::Content { window: w, kind: ContentKind::Game } if *w == window))
        .expect("told");
    assert_eq!(told_at, opened_at + 1, "with the opening, not before it");
    // A change applies with a commit.
    assert!(fx.client.set_content_type(ContentType::Video));
    fx.step();
    assert_eq!(contents(&fx), [ContentKind::Game], "not before the commit");
    fx.client.commit_surface_state();
    fx.expect(|m| {
        matches!(
            m,
            FromFloor::Content {
                kind: ContentKind::Video,
                ..
            }
        )
        .then_some(())
    });
    // A commit that changes nothing says nothing.
    fx.client.commit_surface_state();
    fx.client.set_title("still a video");
    fx.expect(|m| matches!(m, FromFloor::Retitled { .. }).then_some(()));
    assert_eq!(contents(&fx), [ContentKind::Game, ContentKind::Video]);
    // Saying nothing again is a change too.
    assert!(fx.client.set_content_type(ContentType::None));
    fx.client.commit_surface_state();
    fx.expect(|m| {
        matches!(
            m,
            FromFloor::Content {
                kind: ContentKind::None,
                ..
            }
        )
        .then_some(())
    });
}

#[test]
fn n118b_a_window_that_says_nothing_is_never_announced() {
    let mut fx = fx();
    let window = fx.opened();
    fx.show(window, 1);
    fx.client.commit_surface_state();
    fx.client.set_title("plain");
    fx.expect(|m| matches!(m, FromFloor::Retitled { .. }).then_some(()));
    assert!(contents(&fx).is_empty());
}

#[test]
fn n114_a_press_outside_every_window_closes_every_menu() {
    let mut fx = fx();
    fx.opened();
    menu_chain(&mut fx);
    fx.server.send(ToFloor::PointerLeave);
    for _ in 0..5 {
        fx.step();
    }
    assert!(!fx.client.popup_done, "the pointer leaving closed a menu");
    fx.server.send(ToFloor::CloseMenus);
    fx.until(|client| client.popup_done && client.submenus_done == 1);
}

/// A grab asked for after the popup's initial commit is too late for
/// xdg-shell: the menu is closed (popup_done) and its client stays
/// connected, instead of being ended with a protocol error.
#[test]
fn n02b_m_a_late_popup_grab_is_refused_without_ending_the_client() {
    let mut fx = fx();
    let window = fx.opened();
    fx.until(TestClient::has_seat);
    fx.server.send(ToFloor::PointerMotion {
        window,
        x: 10.0,
        y: 10.0,
        relative: None,
    });
    fx.until(|client| client.pointer_focus);
    fx.server.send(ToFloor::PointerButton {
        button: 0x110,
        pressed: true,
    });
    fx.until(|client| client.buttons == [(0x110, true)]);
    let grab_serial = fx.client.pointer_serial;
    let qh = fx.queue.handle();
    fx.client
        .create_popup(&qh, (80, 40), (30, 20))
        .expect("xdg popup");
    assert!(fx.client.grab_popup_on_configure(grab_serial));
    fx.until(|client| client.popup_done);
    // Still connected: the window answers a title change.
    fx.client.set_title("still here");
    let title = fx.expect(|m| match m {
        FromFloor::Retitled { window: w, title } if *w == window => Some(title.clone()),
        _ => None,
    });
    assert_eq!(title, "still here");
}

#[test]
fn n02b_m_a_window_geometry_translates_pointer_and_popup_coordinates() {
    let mut fx = fx();
    let window = fx.opened();
    fx.until(TestClient::has_seat);
    fx.show(window, 1);

    // Firefox-like clients can place the visible client rectangle inside a
    // larger root surface with CSD/title-bar geometry. Live reports pointer
    // positions in the visible rectangle, while Wayland surface-local input
    // must include this root geometry origin.
    fx.client.set_geometry(20, 12, 440, 276);
    fx.client.commit_surface_state();
    for _ in 0..5 {
        fx.step();
    }
    fx.server.send(ToFloor::PointerMotion {
        window,
        x: 10.0,
        y: 10.0,
        relative: None,
    });
    fx.until(|client| client.pointer_focus);
    assert_eq!(fx.client.pointer_at, (30.0, 22.0));

    fx.server.send(ToFloor::PointerButton {
        button: 0x110,
        pressed: true,
    });
    fx.until(|client| client.buttons == [(0x110, true)]);
    let grab_serial = fx.client.pointer_serial;
    fx.server.send(ToFloor::PointerButton {
        button: 0x110,
        pressed: false,
    });
    fx.until(|client| client.buttons == [(0x110, true), (0x110, false)]);

    let qh = fx.queue.handle();
    let popup = fx
        .client
        .create_grabbing_popup(&qh, (80, 40), (30, 20), grab_serial)
        .expect("xdg popup");
    fx.until(|client| client.popup_configured);
    // One roundtrip more: the Floor has the menu's buffer (it takes the
    // pointer once drawn).
    fx.step();

    // xdg-shell places the popup's window geometry at the parent's window
    // geometry plus the positioner location: (30,20) in the visible
    // rectangle, whatever the root geometry (20,12) is.
    let menu = fx.popup_at((30, 20));
    fx.point(menu, (5.0, 5.0));
    for _ in 0..5 {
        fx.step();
    }
    assert_eq!(fx.client.pointer_surface, Some(popup.id()));
    assert_eq!(fx.client.pointer_at, (5.0, 5.0));
}

/// A menu that draws its own shadow (GTK, Firefox) in a window that draws
/// its own: the popup is drawn and hit-tested at the same place, its window
/// geometry, and the pointer reaches it in its surface's coordinates.
#[test]
fn n02b_m_a_popup_with_its_own_shadow_is_drawn_and_hit_where_it_is() {
    let mut fx = fx();
    let window = fx.opened();
    fx.until(TestClient::has_seat);
    fx.show(window, 1);
    fx.client.set_geometry(20, 12, 440, 276);
    fx.client.commit_surface_state();
    for _ in 0..5 {
        fx.step();
    }
    fx.server.send(ToFloor::PointerMotion {
        window,
        x: 10.0,
        y: 10.0,
        relative: None,
    });
    fx.until(|client| client.pointer_focus);
    fx.server.send(ToFloor::PointerButton {
        button: 0x110,
        pressed: true,
    });
    fx.until(|client| client.buttons == [(0x110, true)]);
    let grab_serial = fx.client.pointer_serial;
    fx.server.send(ToFloor::PointerButton {
        button: 0x110,
        pressed: false,
    });
    fx.until(|client| client.buttons == [(0x110, true), (0x110, false)]);

    let qh = fx.queue.handle();
    fx.client.popup_shadow((6, 4));
    let popup = fx
        .client
        .create_grabbing_popup(&qh, (80, 40), (30, 20), grab_serial)
        .expect("xdg popup");
    fx.until(|client| client.popup_configured);
    // One roundtrip more: the Floor has the menu's buffer (it takes the
    // pointer once drawn).
    fx.step();

    // Shown at its window geometry, (30,20) in the visible rectangle, and as
    // large as that.
    let (menu, size) = fx.expect(|m| match m {
        FromFloor::Popup {
            window,
            x: 30,
            y: 20,
            size,
            ..
        } => Some((*window, *size)),
        _ => None,
    });
    assert_eq!(size, (80, 40));

    // Hit near its bottom-right corner, inside the menu as drawn; the
    // client hears surface coordinates, shadow included.
    for ((x, y), local) in [((5.0, 5.0), (11.0, 9.0)), ((75.0, 35.0), (81.0, 39.0))] {
        fx.point(menu, (x, y));
        for _ in 0..5 {
            fx.step();
        }
        assert_eq!(
            fx.client.pointer_surface,
            Some(popup.id()),
            "({x}, {y}) inside the menu missed it"
        );
        assert_eq!(fx.client.pointer_at, local);
    }
}

#[test]
fn n02b_n_xdg_popup_grab_rejects_an_untrusted_serial() {
    let mut fx = fx();
    fx.opened();
    fx.until(TestClient::has_seat);
    let qh = fx.queue.handle();
    fx.client
        .create_popup(&qh, (80, 40), (30, 20))
        .expect("xdg popup");

    // No pointer press produced this serial. The server must not let an
    // arbitrary client claim a grab, even before the popup is mapped.
    assert!(fx.client.grab_popup(u32::MAX));
    fx.until(|client| client.popup_done);
}

/// N227 (A98): a menu opened with a key (the Menu key) takes the grab with that
/// key's press and stays, and so does one opened after a click as a key is
/// pressed: each kind of press counts for itself. A key another client heard is
/// no authority.
#[test]
fn n227_a_menu_opened_with_a_key_takes_the_grab() {
    const MENU: u32 = 127;
    let mut fx = fx();
    let (mut other, second) = fx.other();
    let window = fx.opened();
    fx.until(TestClient::has_seat);
    fx.focus(window, true);
    fx.until(|client| client.keyboard_focus);
    let key = |fx: &Fx, code, pressed| {
        fx.server.send(ToFloor::Key {
            code,
            pressed,
            mods: Mods::default(),
        });
    };
    key(&fx, MENU, true);
    fx.until(|client| client.keys.contains(&(MENU, true)));
    let with_key = fx.client.key_serial;

    // The other client heard no press, and may not use this one's.
    let qh = other.queue.handle();
    other
        .client
        .create_grabbing_popup(&qh, (80, 40), (30, 20), with_key)
        .expect("xdg popup");
    fx.until_other(&mut other, |c| c.popup_done);

    let qh = fx.queue.handle();
    fx.client
        .create_grabbing_popup(&qh, (80, 40), (30, 20), with_key)
        .expect("xdg popup");
    fx.until(|client| client.popup_configured);
    key(&fx, MENU, false);
    settle(&mut fx);
    assert!(!fx.client.popup_done, "the menu was dismissed");
    fx.client.destroy_popup();
    settle(&mut fx);

    // A click, then a key: the click still opens a menu.
    button_at(&fx, window, (10.0, 10.0), 0x111, true);
    fx.until(|client| client.buttons.contains(&(0x111, true)));
    let with_click = fx.client.pointer_serial;
    key(&fx, 42, true);
    fx.until(|client| client.keys.contains(&(42, true)));
    fx.client.popup_configured = false;
    fx.client
        .create_grabbing_popup(&qh, (80, 40), (30, 20), with_click)
        .expect("xdg popup");
    fx.until(|client| client.popup_configured);
    settle(&mut fx);
    assert!(!fx.client.popup_done, "the click's menu was dismissed");

    // The person turns to the other app: a key heard before is no authority.
    let old_key = fx.client.key_serial;
    button_at(&fx, second, (10.0, 10.0), 0x110, true);
    fx.focus(window, false);
    fx.focus(second, true);
    fx.until_other(&mut other, |c| c.keyboard_focus && !c.buttons.is_empty());
    fx.until(|client| client.popup_done);
    fx.client.destroy_popup();
    settle(&mut fx);
    fx.client.popup_done = false;
    fx.client
        .create_grabbing_popup(&qh, (80, 40), (30, 20), old_key)
        .expect("xdg popup");
    fx.until(|client| client.popup_done);
}

#[test]
fn n02b_f_synchronized_children_publish_with_the_parent_commit() {
    let mut fx = fx();
    let window = fx.opened();
    fx.until(|client| client.configured);
    let qh = fx.queue.handle();
    fx.show(window, 1);

    let first = fx
        .client
        .create_synchronized_subsurface(&qh, (12, 14))
        .expect("wl_subcompositor");
    let second = fx
        .client
        .create_synchronized_subsurface(&qh, (48, 20))
        .expect("wl_subcompositor");
    fx.client.draw_subsurface(&first, &qh, (20, 16), 180);
    fx.client.draw_subsurface(&second, &qh, (16, 12), 140);
    for _ in 0..5 {
        fx.step();
    }
    assert!(
        !fx.log
            .iter()
            .any(|message| { unshown_frame(&fx.shown, message, window) })
    );

    fx.client.paint(&qh, (0, 0, 1, 1), |_, _| 60);
    let frame = fx.take_frame(window);
    assert_eq!(frame.parts.len(), 3);
    assert_eq!(frame.parts[0].offset, (0, 0));
    assert_eq!(frame.parts[1].offset, (12, 14));
    assert_eq!(frame.parts[2].offset, (48, 20));
    assert!(
        frame
            .parts
            .iter()
            .all(|part| matches!(part.content, SurfaceContent::Picture(_)))
    );
    fx.server.send(ToFloor::SurfaceFrameDone { window, frame });
}

#[test]
fn n02b_b_nested_subsurface_offsets_accumulate_in_painter_order() {
    let mut fx = fx();
    let window = fx.opened();
    fx.until(|client| client.configured);
    let qh = fx.queue.handle();
    let child = fx
        .client
        .create_subsurface(&qh, (24, 18))
        .expect("wl_subcompositor");
    fx.client.draw_subsurface(&child, &qh, (32, 20), 220);
    fx.show(window, 1);
    let frame = fx.take_frame(window);
    assert_eq!(frame.parts.len(), 2);
    fx.server.send(ToFloor::SurfaceFrameDone { window, frame });

    let grandchild = fx
        .client
        .create_subsurface_of(&qh, &child, (6, 7))
        .expect("wl_subcompositor");
    fx.client.draw_subsurface(&grandchild, &qh, (12, 9), 140);
    fx.step();
    assert!(
        !fx.broken,
        "nested subsurface protocol error: {:?}",
        fx.error
    );
    let frame = fx.take_frame(window);
    assert_eq!(frame.parts.len(), 3);
    assert_eq!(frame.parts[0].offset, (0, 0));
    assert_eq!(frame.parts[1].offset, (24, 18));
    assert_eq!(frame.parts[2].offset, (30, 25));
    assert!(frame.parts.iter().all(|part| matches!(
        part.content,
        SurfaceContent::Keep | SurfaceContent::Picture(_)
    )));
    fx.server.send(ToFloor::SurfaceFrameDone { window, frame });
}

#[test]
fn n02b_o_state_only_geometry_commit_rebases_child_offsets() {
    let mut fx = fx();
    let window = fx.opened();
    fx.until(|client| client.configured);
    let qh = fx.queue.handle();
    let child = fx
        .client
        .create_subsurface(&qh, (24, 18))
        .expect("wl_subcompositor");
    fx.client.draw_subsurface(&child, &qh, (32, 20), 220);
    fx.show(window, 1);
    let frame = fx.take_frame(window);
    assert_eq!(frame.parts[1].offset, (24, 18));
    fx.server.send(ToFloor::SurfaceFrameDone { window, frame });

    // Geometry is double-buffered and may be committed without attaching a
    // buffer. The child picture remains Keep-owned, but its visible origin
    // must be normalized against the new root geometry.
    fx.client.set_geometry(20, 12, 440, 276);
    fx.client.commit_surface_state();
    let frame = fx.take_frame(window);
    assert!(matches!(frame.parts[0].content, SurfaceContent::Keep));
    assert!(matches!(frame.parts[1].content, SurfaceContent::Keep));
    assert_eq!(
        frame.parts[0].layout.crop,
        Area {
            x: 20,
            y: 12,
            width: 440,
            height: 276,
        }
    );
    assert_eq!(frame.parts[0].layout.logical, (440, 276));
    assert_eq!(frame.parts[1].offset, (4, 6));
    fx.server.send(ToFloor::SurfaceFrameDone { window, frame });
}

/// N214 (A02): a shared-memory picture is the client's whole buffer, and the
/// layout says what of it is shown, as for a GPU buffer. A commit without a
/// buffer changes the layout alone; one whose geometry shows nothing of the
/// buffer leaves what is shown.
#[test]
fn n214_a_picture_is_lent_whole_with_its_crop_beside_it() {
    let mut fx = fx();
    let window = fx.opened();
    fx.until(|client| client.configured);
    fx.show(window, 1);
    let qh = fx.queue.handle();
    fx.client.set_geometry(20, 12, 440, 276);
    let mark = |x: i32, y: i32| if (x, y) == (470, 290) { 9 } else { 70 };
    fx.client.paint(&qh, (0, 0, 480, 300), mark);
    let picture = fx.show(window, 2);
    assert_eq!((picture.width, picture.height), (480, 300));
    assert_eq!(grey(&picture, 470, 290), 9, "outside the geometry");
    let shown = Area {
        x: 20,
        y: 12,
        width: 440,
        height: 276,
    };
    let layout = fx.newest_layout();
    assert_eq!((layout.crop, layout.logical), (shown, (440, 276)));

    for (geometry, crop) in [
        ((0, 0, 480, 300), Area::whole(480, 300)),
        // Past the buffer: nothing of it.
        ((600, 400, 50, 50), Area::whole(480, 300)),
    ] {
        let (x, y, width, height) = geometry;
        fx.client.set_geometry(x, y, width, height);
        let qh = fx.queue.handle();
        let surface = fx.client.window_surface();
        surface.frame(&qh, surface.clone());
        fx.client.commit_surface_state();
        let frame = fx.take_frame(window);
        assert!(matches!(frame.parts[0].content, SurfaceContent::Keep));
        assert_eq!(frame.parts[0].layout.crop, crop, "{geometry:?}");
        fx.server.send(ToFloor::SurfaceFrameDone { window, frame });
    }
}

#[test]
fn n02b_p_state_only_viewport_commit_updates_keep_layout_without_ownership() {
    let mut fx = fx();
    let window = fx.opened();
    fx.until(|client| client.configured);
    let qh = fx.queue.handle();
    let child = fx
        .client
        .create_subsurface(&qh, (24, 18))
        .expect("wl_subcompositor");
    fx.client.draw_subsurface(&child, &qh, (32, 20), 220);
    fx.show(window, 1);
    let frame = fx.take_frame(window);
    fx.server.send(ToFloor::SurfaceFrameDone { window, frame });

    // The viewport is now established on an attached root buffer. Changing
    // only its destination must update the retained root layout; no picture
    // or DMA-BUF ownership may be transferred for this commit.
    fx.client.draw_scaled(&qh, (720, 450), 1, Some((480, 300)));
    let frame = fx.take_frame(window);
    assert_eq!(frame.parts[0].layout.logical, (480, 300));
    fx.server.send(ToFloor::SurfaceFrameDone { window, frame });

    assert!(fx.client.set_viewport_destination(360, 225));
    fx.client.commit_surface_state();
    let frame = fx.take_frame(window);
    assert!(matches!(frame.parts[0].content, SurfaceContent::Keep));
    assert!(matches!(frame.parts[1].content, SurfaceContent::Keep));
    assert_eq!(frame.parts[0].layout.logical, (360, 225));
    fx.server.send(ToFloor::SurfaceFrameDone { window, frame });
}

#[test]
fn n02b_p_child_scale_only_commit_updates_keep_layout_without_ownership() {
    let mut fx = fx();
    let window = fx.opened();
    fx.until(|client| client.configured);
    let qh = fx.queue.handle();
    let child = fx
        .client
        .create_subsurface(&qh, (24, 18))
        .expect("wl_subcompositor");
    fx.client.draw_subsurface(&child, &qh, (480, 300), 220);
    fx.show(window, 1);
    let frame = fx.take_frame(window);
    fx.server.send(ToFloor::SurfaceFrameDone { window, frame });

    // A child can change only its buffer scale. The retained picture remains
    // owned by Live, while the child layout changes from 480x300 to 240x150.
    fx.client.set_surface_buffer_scale(&child, 2);
    child.commit();
    let frame = fx.take_frame(window);
    assert!(matches!(frame.parts[0].content, SurfaceContent::Keep));
    assert!(matches!(frame.parts[1].content, SurfaceContent::Keep));
    assert_eq!(frame.parts[1].layout.logical, (240, 150));
    fx.server.send(ToFloor::SurfaceFrameDone { window, frame });
}

#[test]
fn n02b_r_unsupported_buffer_transform_is_rejected() {
    let mut fx = fx();
    fx.opened();
    fx.client.set_buffer_transform(wl_output::Transform::_90);
    fx.client.commit_surface_state();
    fx.expect(|message| matches!(message, FromFloor::Disconnected(_)).then_some(()));
    assert!(fx.broken, "the client must observe invalid_transform");
    assert_eq!(
        fx.error.as_ref().map(|(_, interface)| interface.as_str()),
        Some("wl_surface")
    );
}

#[test]
fn n02b_i_large_negative_subsurface_geometry_is_preserved() {
    let mut fx = fx();
    let window = fx.opened();
    fx.until(|client| client.configured);
    let qh = fx.queue.handle();
    let child = fx
        .client
        .create_subsurface(&qh, (-120, -80))
        .expect("wl_subcompositor");
    fx.client.draw_subsurface(&child, &qh, (640, 400), 170);

    fx.show(window, 1);
    let frame = fx.take_frame(window);
    assert_eq!(frame.parts.len(), 2);
    assert_eq!(frame.parts[1].offset, (-120, -80));
    let SurfaceContent::Picture(picture) = &frame.parts[1].content else {
        panic!("large negative subsurface was not a picture");
    };
    assert_eq!((picture.width, picture.height), (640, 400));
    fx.server.send(ToFloor::SurfaceFrameDone { window, frame });
}

#[test]
fn n02b_v_a_tiny_root_keeps_a_large_child_in_logical_geometry() {
    let mut fx = fx();
    let window = fx.opened();
    fx.until(|client| client.configured);
    let qh = fx.queue.handle();
    let child = fx
        .client
        .create_subsurface(&qh, (8, 6))
        .expect("wl_subcompositor");
    fx.client.draw_subsurface(&child, &qh, (640, 400), 220);

    // A root may be almost empty while a child carries the visible content.
    // The child must remain in the complete frame instead of being clipped
    // away or causing root-sized normalization to underflow.
    fx.client.draw_scaled(&qh, (1, 1), 1, None);
    fx.show(window, 1);
    let frame = fx.take_frame(window);
    assert_eq!(frame.parts.len(), 2);
    assert_eq!(frame.parts[0].offset, (0, 0));
    assert_eq!(frame.parts[0].layout.logical, (1, 1));
    assert_eq!(frame.parts[1].offset, (8, 6));
    assert_eq!(frame.parts[1].layout.logical, (640, 400));
    assert!(
        frame
            .parts
            .iter()
            .all(|part| matches!(part.content, SurfaceContent::Picture(_)))
    );
    fx.server.send(ToFloor::SurfaceFrameDone { window, frame });
}

#[test]
fn n02b_j_destroyed_subsurface_can_leave_a_held_frame() {
    let mut fx = fx();
    let window = fx.opened();
    fx.until(|client| client.configured);
    let qh = fx.queue.handle();
    let child = fx
        .client
        .create_subsurface(&qh, (16, 12))
        .expect("wl_subcompositor");
    fx.client.draw_subsurface(&child, &qh, (220, 140), 190);

    fx.show(window, 1);
    let held = fx.take_frame(window);
    assert_eq!(held.parts.len(), 2);
    fx.client.destroy_subsurface(&child);

    let replacement = fx.take_frame(window);
    assert_eq!(replacement.parts.len(), 1);
    assert!(matches!(replacement.parts[0].content, SurfaceContent::Keep));
    fx.server.send(ToFloor::SurfaceFrameDone {
        window,
        frame: replacement,
    });

    // The old snapshot is still a valid return even though its child no
    // longer exists in the current Smithay tree.
    fx.server.send(ToFloor::SurfaceFrameDone {
        window,
        frame: held,
    });
    fx.step();
    assert!(!fx.broken, "late destroyed-child return broke the client");
}

#[test]
fn n02b_k_invalid_returned_frame_still_reclaims_its_pictures() {
    let mut fx = fx();
    let window = fx.opened();
    fx.until(|client| client.configured);
    let qh = fx.queue.handle();
    let child = fx
        .client
        .create_subsurface(&qh, (16, 12))
        .expect("wl_subcompositor");
    fx.client.draw_subsurface(&child, &qh, (220, 140), 190);

    fx.show(window, 1);
    let mut returned = fx.take_frame(window);
    returned.generation = 0;
    fx.server.send(ToFloor::SurfaceFrameDone {
        window,
        frame: returned,
    });

    // A malformed frame is rejected semantically, but its valid lend
    // numbers still return the root and child pictures. A later child commit
    // must therefore produce a replacement instead of waiting forever.
    fx.client.draw_subsurface(&child, &qh, (220, 140), 180);
    let replacement = fx.take_frame(window);
    assert_eq!(replacement.parts.len(), 2);
    fx.server.send(ToFloor::SurfaceFrameDone {
        window,
        frame: replacement,
    });
}

#[test]
fn n02b_g_deep_subsurface_trees_do_not_use_the_call_stack() {
    const DEPTH: i32 = 128;

    let mut fx = fx();
    let window = fx.opened();
    fx.until(|client| client.configured);
    let qh = fx.queue.handle();
    fx.show(window, 1);

    let mut parent = fx
        .client
        .create_subsurface(&qh, (1, 2))
        .expect("wl_subcompositor");
    for _ in 1..DEPTH {
        parent = fx
            .client
            .create_subsurface_of(&qh, &parent, (1, 2))
            .expect("wl_subcompositor");
    }
    fx.client.draw_subsurface(&parent, &qh, (8, 8), 180);
    let frame = fx.take_frame(window);
    assert_eq!(frame.parts.len(), 2);
    assert_eq!(frame.parts[1].offset, (1, 2));
    fx.server.send(ToFloor::SurfaceFrameDone { window, frame });
}

#[test]
fn n02b_t_over_deep_surface_trees_are_rejected_before_recursive_traversal() {
    const DEPTH: usize = 300;

    let mut fx = fx();
    let window = fx.opened();
    fx.until(|client| client.configured);
    let qh = fx.queue.handle();
    let mut deepest = fx
        .client
        .create_subsurface(&qh, (1, 2))
        .expect("wl_subcompositor");
    for _ in 1..DEPTH {
        deepest = fx
            .client
            .create_subsurface_of(&qh, &deepest, (1, 2))
            .expect("wl_subcompositor");
    }

    // The root picture is initially lent through the compatibility path. The
    // deepest commit must fail closed before Smithay's recursive effective-sync
    // lookup can consume the server stack.
    fx.show(window, 1);
    fx.step();
    fx.client.draw_subsurface(&deepest, &qh, (8, 8), 180);
    for _ in 0..32 {
        fx.step();
        if fx.broken {
            break;
        }
    }
    assert!(
        fx.broken,
        "over-deep surface tree must be rejected; error={:?}, log={:?}",
        fx.error, fx.log
    );
    assert_eq!(
        fx.error.as_ref().map(|(_, interface)| interface.as_str()),
        Some("wl_surface"),
        "unexpected client termination; error={:?}, log={:?}",
        fx.error,
        fx.log
    );
}

#[test]
fn n02b_u_over_deep_tree_keeps_a_bounded_root_snapshot() {
    const DEPTH: usize = 300;

    let mut fx = fx();
    let window = fx.opened();
    fx.until(|client| client.configured);
    let qh = fx.queue.handle();
    fx.show(window, 1);

    let mut deepest = fx
        .client
        .create_subsurface(&qh, (1, 2))
        .expect("wl_subcompositor");
    for _ in 1..DEPTH {
        deepest = fx
            .client
            .create_subsurface_of(&qh, &deepest, (1, 2))
            .expect("wl_subcompositor");
    }

    // A root-only state commit can expose the deep topology without asking
    // any descendant to commit. The snapshot must preserve the valid root,
    // omit the unrenderable deep descendants, and keep the client connected.
    fx.client.commit_surface_state();
    let frame = fx.take_frame(window);
    assert_eq!(frame.parts.len(), 1);
    assert!(matches!(frame.parts[0].content, SurfaceContent::Keep));
    fx.server.send(ToFloor::SurfaceFrameDone { window, frame });
    assert!(
        !fx.broken,
        "bounded snapshot must not disconnect the client"
    );
}

#[test]
fn n02b_c_mixed_shm_and_dmabuf_parts_share_one_frame_lifetime() {
    let mut fx = fx_offering(vec![(ARGB, LINEAR)]);
    let window = fx.opened();
    fx.until(|client| client.configured);
    let qh = fx.queue.handle();
    let child = fx
        .client
        .create_subsurface(&qh, (24, 18))
        .expect("wl_subcompositor");
    let plane = file(480 * 300 * 4);
    let buffer = fx
        .client
        .attach_dmabuf_to(&qh, &child, plane.as_fd(), 480, 300, 480 * 4, ARGB, LINEAR)
        .expect("dmabuf buffer");
    fx.show(window, 1);
    let frame = fx.take_frame(window);
    assert_eq!(frame.parts.len(), 2);
    assert!(matches!(frame.parts[0].content, SurfaceContent::Picture(_)));
    assert!(matches!(frame.parts[1].content, SurfaceContent::Buffer(_)));
    fx.server.send(ToFloor::SurfaceFrameDone { window, frame });
    let buffer_id = wayland_client::Proxy::id(&buffer);
    fx.until(|client| client.released.contains(&buffer_id));
}

#[test]
fn n02b_c_gpu_root_and_shm_child_share_one_frame_lifetime() {
    let mut fx = fx_offering(vec![(ARGB, LINEAR)]);
    let window = fx.opened();
    fx.until(|client| client.configured);
    let qh = fx.queue.handle();
    fx.show(window, 1);

    let child = fx
        .client
        .create_subsurface(&qh, (24, 18))
        .expect("wl_subcompositor");
    fx.client.draw_subsurface(&child, &qh, (480, 300), 220);
    let plane = file(480 * 300 * 4);
    let root_buffer = fx
        .client
        .attach_dmabuf(&qh, plane.as_fd(), 480, 300, 480 * 4, ARGB, LINEAR)
        .expect("root dmabuf buffer");
    let root_id = wayland_client::Proxy::id(&root_buffer);

    let frame = fx.take_frame(window);
    assert_eq!(frame.parts.len(), 2);
    assert!(matches!(frame.parts[0].content, SurfaceContent::Buffer(_)));
    assert!(matches!(frame.parts[1].content, SurfaceContent::Picture(_)));
    fx.server.send(ToFloor::SurfaceFrameDone { window, frame });

    // The root is held by the complete frame, not by the standalone path.
    fx.until(|client| client.released.contains(&root_id));
}

#[test]
fn n02b_c_gpu_root_and_gpu_child_release_as_one_frame() {
    let mut fx = fx_offering(vec![(ARGB, LINEAR)]);
    let window = fx.opened();
    fx.until(|client| client.configured);
    let qh = fx.queue.handle();
    fx.show(window, 1);

    let child = fx
        .client
        .create_subsurface(&qh, (24, 18))
        .expect("wl_subcompositor");
    let child_plane = file(480 * 300 * 4);
    let child_buffer = fx
        .client
        .attach_dmabuf_to(
            &qh,
            &child,
            child_plane.as_fd(),
            480,
            300,
            480 * 4,
            ARGB,
            LINEAR,
        )
        .expect("child dmabuf buffer");
    let root_plane = file(480 * 300 * 4);
    let root_buffer = fx
        .client
        .attach_dmabuf(&qh, root_plane.as_fd(), 480, 300, 480 * 4, ARGB, LINEAR)
        .expect("root dmabuf buffer");
    let child_id = wayland_client::Proxy::id(&child_buffer);
    let root_id = wayland_client::Proxy::id(&root_buffer);

    let frame = fx.take_frame(window);
    assert_eq!(frame.parts.len(), 2);
    assert!(
        frame
            .parts
            .iter()
            .all(|part| matches!(part.content, SurfaceContent::Buffer(_)))
    );
    fx.server.send(ToFloor::SurfaceFrameDone { window, frame });
    fx.until(|client| client.released.contains(&child_id) && client.released.contains(&root_id));
}

#[test]
fn n02b_c_gpu_tree_recommit_keeps_each_commit_held_until_consumed() {
    let mut fx = fx_offering(vec![(ARGB, LINEAR)]);
    let window = fx.opened();
    fx.until(|client| client.configured);
    let qh = fx.queue.handle();
    fx.show(window, 1);

    let child = fx
        .client
        .create_subsurface(&qh, (24, 18))
        .expect("wl_subcompositor");
    let child_plane = file(480 * 300 * 4);
    let child_buffer = fx
        .client
        .dmabuf_buffer(&qh, child_plane.as_fd(), 480, 300, 480 * 4, ARGB, LINEAR)
        .expect("child dmabuf buffer");
    let root_plane = file(480 * 300 * 4);
    let root_buffer = fx
        .client
        .dmabuf_buffer(&qh, root_plane.as_fd(), 480, 300, 480 * 4, ARGB, LINEAR)
        .expect("root dmabuf buffer");
    let child_id = wayland_client::Proxy::id(&child_buffer);
    let root_id = wayland_client::Proxy::id(&root_buffer);

    // The complete GPU tree is held by Live. Reusing both client buffers is
    // legal protocol traffic; each complete generation gets its own bounded
    // hold and must be acknowledged independently.
    fx.client.attach_to(&child, &child_buffer, 480, 300);
    fx.client.attach(&root_buffer, 480, 300);
    let first = fx.take_frame(window);
    assert_eq!(first.parts.len(), 2);
    let first_commits: Vec<_> = first
        .parts
        .iter()
        .map(|part| match &part.content {
            SurfaceContent::Buffer(buffer) => buffer.commit,
            _ => panic!("initial GPU tree part was not a buffer"),
        })
        .collect();

    // Both commits happen while the first complete tree is still held. GPU
    // trees may be pipelined up to the global hold budget, unlike SHM parts
    // whose pictures cannot be duplicated without another allocation.
    fx.client.attach_to(&child, &child_buffer, 480, 300);
    fx.client.attach(&root_buffer, 480, 300);
    let second = fx.take_frame(window);

    assert_eq!(second.parts.len(), 2);
    let second_commits: Vec<_> = second
        .parts
        .iter()
        .map(|part| match &part.content {
            SurfaceContent::Buffer(buffer) => buffer.commit,
            _ => panic!("rewritten GPU tree part was not a buffer"),
        })
        .collect();
    assert!(
        second_commits
            .iter()
            .zip(first_commits)
            .all(|(second, first)| second > &first)
    );

    // Returning A alone must not release either reused wl_buffer: B still
    // owns the newer commit of each one.
    fx.server.send(ToFloor::SurfaceFrameDone {
        window,
        frame: first,
    });
    for _ in 0..10 {
        fx.step();
    }
    assert!(fx.client.released.is_empty());

    fx.server.send(ToFloor::SurfaceFrameDone {
        window,
        frame: second,
    });
    fx.until(|client| client.released.contains(&child_id) && client.released.contains(&root_id));
}

#[test]
fn n02b_c_gpu_tree_hold_budget_defers_the_seventeenth_generation() {
    const MAX_HELD: usize = 16;

    let mut fx = fx_offering(vec![(ARGB, LINEAR)]);
    let window = fx.opened();
    fx.until(|client| client.configured);
    let qh = fx.queue.handle();
    fx.show(window, 1);

    let child = fx
        .client
        .create_subsurface(&qh, (24, 18))
        .expect("wl_subcompositor");
    let child_plane = file(480 * 300 * 4);
    let child_buffer = fx
        .client
        .dmabuf_buffer(&qh, child_plane.as_fd(), 480, 300, 480 * 4, ARGB, LINEAR)
        .expect("child dmabuf buffer");
    let root_plane = file(480 * 300 * 4);
    let root_buffer = fx
        .client
        .dmabuf_buffer(&qh, root_plane.as_fd(), 480, 300, 480 * 4, ARGB, LINEAR)
        .expect("root dmabuf buffer");
    let child_id = wayland_client::Proxy::id(&child_buffer);
    let root_id = wayland_client::Proxy::id(&root_buffer);

    let mut held = Vec::with_capacity(MAX_HELD);
    for _ in 0..MAX_HELD {
        fx.client.attach_to(&child, &child_buffer, 480, 300);
        fx.client.attach(&root_buffer, 480, 300);
        let frame = fx.take_frame(window);
        assert_eq!(frame.parts.len(), 2);
        assert!(
            frame
                .parts
                .iter()
                .all(|part| matches!(part.content, SurfaceContent::Buffer(_)))
        );
        held.push(frame);
    }

    // The seventeenth complete frame needs one new hold for each part. It
    // must remain deferred as a whole; neither buffer may be released to
    // make room for it.
    fx.client.attach_to(&child, &child_buffer, 480, 300);
    fx.client.attach(&root_buffer, 480, 300);
    for _ in 0..10 {
        fx.step();
    }
    assert!(
        !fx.log
            .iter()
            .any(|message| { unshown_frame(&fx.shown, message, window) })
    );
    assert!(fx.client.released.is_empty());

    let first = held.remove(0);
    let first_commit = first.parts.iter().filter_map(|part| match &part.content {
        SurfaceContent::Buffer(buffer) => Some(buffer.commit),
        _ => None,
    });
    assert_eq!(first_commit.count(), 2);
    fx.server.send(ToFloor::SurfaceFrameDone {
        window,
        frame: first,
    });
    let deferred = fx.take_frame(window);
    assert_eq!(deferred.parts.len(), 2);
    assert!(deferred.parts.iter().all(|part| {
        matches!(part.content, SurfaceContent::Buffer(ref buffer) if buffer.commit > 16)
    }));
    assert!(fx.client.released.is_empty());

    for frame in held {
        fx.server.send(ToFloor::SurfaceFrameDone { window, frame });
    }
    fx.server.send(ToFloor::SurfaceFrameDone {
        window,
        frame: deferred,
    });
    fx.until(|client| client.released.contains(&child_id) && client.released.contains(&root_id));
}

#[test]
fn n02b_c_one_dmabuf_shared_by_root_and_child_is_released_once() {
    let mut fx = fx_offering(vec![(ARGB, LINEAR)]);
    let window = fx.opened();
    fx.until(|client| client.configured);
    fx.show(window, 1);
    let qh = fx.queue.handle();
    let child = fx
        .client
        .create_subsurface(&qh, (24, 18))
        .expect("wl_subcompositor");
    let plane = file(480 * 300 * 4);
    let buffer = fx
        .client
        .dmabuf_buffer(&qh, plane.as_fd(), 480, 300, 480 * 4, ARGB, LINEAR)
        .expect("shared dmabuf buffer");
    let buffer_id = wayland_client::Proxy::id(&buffer);

    // Both surfaces reference the same client buffer before Floor publishes
    // the complete tree. Its two frame parts must share one lifetime.
    fx.client.attach_to(&child, &buffer, 480, 300);
    fx.client.attach(&buffer, 480, 300);
    let frame = fx.take_frame(window);
    assert_eq!(frame.parts.len(), 2);
    let gpu_parts: Vec<_> = frame
        .parts
        .iter()
        .filter_map(|part| match &part.content {
            SurfaceContent::Buffer(buffer) => Some((buffer.id, buffer.commit)),
            _ => None,
        })
        .collect();
    assert_eq!(gpu_parts.len(), 2);
    assert_eq!(gpu_parts[0].0, gpu_parts[1].0);
    assert_ne!(gpu_parts[0].1, gpu_parts[1].1);
    fx.server.send(ToFloor::SurfaceFrameDone { window, frame });
    fx.until(|client| client.released.contains(&buffer_id));
}

#[test]
fn n02b_c_child_only_animation_keeps_the_root_content() {
    let mut fx = fx();
    let window = fx.opened();
    fx.until(|client| client.configured);
    let qh = fx.queue.handle();
    let child = fx
        .client
        .create_subsurface(&qh, (24, 18))
        .expect("wl_subcompositor");
    fx.client.draw_subsurface(&child, &qh, (32, 20), 220);

    fx.show(window, 1);
    let first = fx.take_frame(window);
    assert_eq!(first.parts.len(), 2);
    fx.server.send(ToFloor::SurfaceFrameDone {
        window,
        frame: first,
    });

    // Only the child commits a new buffer. The root is still the same
    // complete-tree part and must remain Keep-owned in the replacement.
    fx.client.draw_subsurface(&child, &qh, (32, 20), 140);
    let second = fx.take_frame(window);
    assert_eq!(second.parts.len(), 2);
    assert!(matches!(second.parts[0].content, SurfaceContent::Keep));
    let SurfaceContent::Picture(picture) = &second.parts[1].content else {
        panic!("child-only animation did not provide new SHM content");
    };
    assert_eq!(picture.pixels[0], 140);
    fx.server.send(ToFloor::SurfaceFrameDone {
        window,
        frame: second,
    });
}

#[test]
fn n02b_c_child_buffer_type_transition_preserves_tree_ownership() {
    let mut fx = fx_offering(vec![(ARGB, LINEAR)]);
    let window = fx.opened();
    fx.until(|client| client.configured);
    let qh = fx.queue.handle();
    let child = fx
        .client
        .create_subsurface(&qh, (24, 18))
        .expect("wl_subcompositor");

    fx.client.draw_subsurface(&child, &qh, (32, 20), 220);
    fx.show(window, 1);
    let first = fx.take_frame(window);
    assert_eq!(first.parts.len(), 2);
    assert!(matches!(first.parts[0].content, SurfaceContent::Picture(_)));
    assert!(matches!(first.parts[1].content, SurfaceContent::Picture(_)));
    fx.server.send(ToFloor::SurfaceFrameDone {
        window,
        frame: first,
    });

    // Replace the child SHM buffer with a DMA-BUF while retaining the root.
    let plane = file(480 * 300 * 4);
    let gpu_buffer = fx
        .client
        .attach_dmabuf_to(&qh, &child, plane.as_fd(), 480, 300, 480 * 4, ARGB, LINEAR)
        .expect("child dmabuf buffer");
    let gpu_id = wayland_client::Proxy::id(&gpu_buffer);
    // The client may repaint its root meanwhile (a frame callback was
    // answered): such a frame carries no buffer and is given back.
    let second = frame_with_buffer(&mut fx, window);
    let kinds = content_kinds(&second);
    assert_eq!(kinds, "KB", "root kept, child the new DMA-BUF");
    fx.server.send(ToFloor::SurfaceFrameDone {
        window,
        frame: second,
    });
    fx.until(|client| client.released.contains(&gpu_id));

    // And replace it back with SHM. This catches stale GPU ownership being
    // retained when a later complete tree no longer contains that buffer.
    fx.client.draw_subsurface(&child, &qh, (32, 20), 180);
    let third = fx.take_frame(window);
    assert_eq!(third.parts.len(), 2);
    assert!(matches!(third.parts[0].content, SurfaceContent::Keep));
    let SurfaceContent::Picture(picture) = &third.parts[1].content else {
        panic!("SHM replacement after DMA-BUF was not emitted as a picture");
    };
    assert_eq!(picture.pixels[0], 180);
    fx.server.send(ToFloor::SurfaceFrameDone {
        window,
        frame: third,
    });
}

#[test]
fn n02b_h_subsurface_dmabuf_commits_release_in_order() {
    let mut fx = fx_offering(vec![(ARGB, LINEAR)]);
    let window = fx.opened();
    fx.until(|client| client.configured);
    let qh = fx.queue.handle();
    let child = fx
        .client
        .create_subsurface(&qh, (24, 18))
        .expect("wl_subcompositor");
    let plane = file(480 * 300 * 4);
    let buffer = fx
        .client
        .attach_dmabuf_to(&qh, &child, plane.as_fd(), 480, 300, 480 * 4, ARGB, LINEAR)
        .expect("dmabuf buffer");
    let buffer_id = wayland_client::Proxy::id(&buffer);
    fx.show(window, 1);
    let first = fx.take_frame(window);

    fx.client.attach_to(&child, &buffer, 480, 300);
    let second = fx.take_frame(window);
    assert_eq!(second.parts.len(), 2);
    assert!(matches!(second.parts[1].content, SurfaceContent::Buffer(_)));

    fx.server.send(ToFloor::SurfaceFrameDone {
        window,
        frame: first,
    });
    fx.step();
    assert!(!fx.client.released.contains(&buffer_id));
    fx.server.send(ToFloor::SurfaceFrameDone {
        window,
        frame: second,
    });
    fx.until(|client| client.released.contains(&buffer_id));
}

#[test]
fn n02b_d_child_recommit_waits_for_the_previous_frame() {
    let mut fx = fx();
    let window = fx.opened();
    fx.until(|client| client.configured);
    let qh = fx.queue.handle();
    let child = fx
        .client
        .create_subsurface(&qh, (24, 18))
        .expect("wl_subcompositor");
    fx.client.draw_subsurface(&child, &qh, (32, 20), 220);
    fx.show(window, 1);
    let previous = fx.take_frame(window);
    fx.client.draw_subsurface(&child, &qh, (32, 20), 140);
    fx.step();
    assert!(
        !fx.log
            .iter()
            .any(|message| { unshown_frame(&fx.shown, message, window) })
    );

    fx.server.send(ToFloor::SurfaceFrameDone {
        window,
        frame: previous,
    });
    let replacement = fx.take_frame(window);
    assert_eq!(replacement.parts.len(), 2);
    let SurfaceContent::Picture(picture) = &replacement.parts[1].content else {
        panic!("replacement child content was not SHM");
    };
    assert_eq!(picture.pixels[0], 140);
    fx.server.send(ToFloor::SurfaceFrameDone {
        window,
        frame: replacement,
    });
}

#[test]
fn n02b_e_multiple_child_recommits_coalesce_behind_one_held_frame() {
    let mut fx = fx();
    let window = fx.opened();
    fx.until(|client| client.configured);
    let qh = fx.queue.handle();
    let child = fx
        .client
        .create_subsurface(&qh, (24, 18))
        .expect("wl_subcompositor");

    fx.client.draw_subsurface(&child, &qh, (32, 20), 220);
    fx.show(window, 1);
    let previous = fx.take_frame(window);
    let pictures = fx.pictures().len();

    // A client may render several times while Live is still consuming the
    // previous complete-tree frame. Only the newest child buffer belongs in
    // the replacement; superseded buffers must be released at the protocol
    // boundary and must not allocate another SHM picture.
    for value in [140, 160, 180] {
        fx.client.draw_subsurface(&child, &qh, (32, 20), value);
        fx.step();
        assert!(
            !fx.log
                .iter()
                .any(|message| { unshown_frame(&fx.shown, message, window) }),
            "a held tree frame must block intermediate child snapshots"
        );
    }
    assert_eq!(fx.pictures().len(), pictures);

    fx.server.send(ToFloor::SurfaceFrameDone {
        window,
        frame: previous,
    });
    let replacement = fx.take_frame(window);
    assert_eq!(replacement.parts.len(), 2);
    let SurfaceContent::Picture(picture) = &replacement.parts[1].content else {
        panic!("coalesced child replacement was not shared memory");
    };
    assert_eq!(picture.pixels[0], 180);
    fx.server.send(ToFloor::SurfaceFrameDone {
        window,
        frame: replacement,
    });
}

#[test]
fn n02b_e_a_superseded_unsent_child_dmabuf_is_released() {
    const MAX_HELD: usize = 16;

    let mut fx = fx_offering(vec![(ARGB, LINEAR)]);
    let window = fx.opened();
    fx.until(|client| client.configured);
    let qh = fx.queue.handle();
    fx.show(window, 1);
    let child = fx
        .client
        .create_subsurface(&qh, (24, 18))
        .expect("wl_subcompositor");
    let root_plane = file(480 * 300 * 4);
    let root_buffer = fx
        .client
        .dmabuf_buffer(&qh, root_plane.as_fd(), 480, 300, 480 * 4, ARGB, LINEAR)
        .expect("root dmabuf buffer");
    let first_plane = file(32 * 20 * 4);
    let first = fx
        .client
        .dmabuf_buffer(&qh, first_plane.as_fd(), 32, 20, 32 * 4, ARGB, LINEAR)
        .expect("child dmabuf buffer");
    fx.client.attach_to(&child, &first, 32, 20);
    let mut held = Vec::with_capacity(MAX_HELD);
    for _ in 0..MAX_HELD {
        fx.client.attach(&root_buffer, 480, 300);
        held.push(fx.take_frame(window));
    }

    // The root's seventeenth commit defers the whole tree frame. While it
    // waits, the child commits `x` and then `y`. `x` never reaches Live
    // and no commit of it is held, so only the Floor can give it back.
    fx.client.attach(&root_buffer, 480, 300);
    let x_plane = file(32 * 20 * 4);
    let x = fx
        .client
        .attach_dmabuf_to(&qh, &child, x_plane.as_fd(), 32, 20, 32 * 4, ARGB, LINEAR)
        .expect("dmabuf buffer");
    for _ in 0..5 {
        fx.step();
    }
    let y_plane = file(32 * 20 * 4);
    let y = fx
        .client
        .attach_dmabuf_to(&qh, &child, y_plane.as_fd(), 32, 20, 32 * 4, ARGB, LINEAR)
        .expect("dmabuf buffer");
    let x_id = wayland_client::Proxy::id(&x);
    let y_id = wayland_client::Proxy::id(&y);
    let root_id = wayland_client::Proxy::id(&root_buffer);
    fx.until(|client| client.released.contains(&x_id));
    assert!(!fx.client.released.contains(&y_id));
    assert!(!fx.client.released.contains(&root_id));

    let oldest = held.remove(0);
    fx.server.send(ToFloor::SurfaceFrameDone {
        window,
        frame: oldest,
    });
    let deferred = fx.take_frame(window);
    assert!(
        deferred
            .parts
            .iter()
            .all(|part| matches!(part.content, SurfaceContent::Buffer(_)))
    );
    for frame in held {
        fx.server.send(ToFloor::SurfaceFrameDone { window, frame });
    }
    fx.server.send(ToFloor::SurfaceFrameDone {
        window,
        frame: deferred,
    });
    fx.until(|client| client.released.contains(&y_id) && client.released.contains(&root_id));
}

#[test]
fn n02b_w_a_regrown_tree_sends_root_content_shown_alone_meanwhile() {
    let mut fx = fx_offering(vec![(ARGB, LINEAR)]);
    let window = fx.opened();
    fx.until(|client| client.configured);
    let qh = fx.queue.handle();
    let dmabuf = |fx: &mut Fx| {
        let plane = file(480 * 300 * 4);
        fx.client
            .dmabuf_buffer(&qh, plane.as_fd(), 480, 300, 480 * 4, ARGB, LINEAR)
            .expect("root dmabuf buffer")
    };
    let first = dmabuf(&mut fx);
    fx.client.attach(&first, 480, 300);
    let alone = frame_of(&mut fx, window, 1);
    fx.server.send(ToFloor::SurfaceFrameDone {
        window,
        frame: alone,
    });
    let child = fx
        .client
        .create_subsurface(&qh, (24, 18))
        .expect("wl_subcompositor");
    fx.client.draw_subsurface(&child, &qh, (32, 20), 220);
    let tree = frame_of(&mut fx, window, 2);
    fx.server.send(ToFloor::SurfaceFrameDone {
        window,
        frame: tree,
    });

    // The child goes (a popup or tooltip closing). A root-only frame that
    // keeps the root leaves Live's tree copy of it current.
    fx.client.unmap_subsurface(&child);
    let shrunk = frame_of(&mut fx, window, 1);
    assert!(matches!(shrunk.parts[0].content, SurfaceContent::Keep));
    fx.server.send(ToFloor::SurfaceFrameDone {
        window,
        frame: shrunk,
    });

    // New root content shown while the window is one surface is not in
    // Live's tree copy: the regrown tree must carry it, not keep it.
    let second = dmabuf(&mut fx);
    fx.client.attach(&second, 480, 300);
    let replaced = frame_of(&mut fx, window, 1);
    assert!(matches!(
        replaced.parts[0].content,
        SurfaceContent::Buffer(_)
    ));
    fx.server.send(ToFloor::SurfaceFrameDone {
        window,
        frame: replaced,
    });
    fx.client.draw_subsurface(&child, &qh, (32, 20), 140);
    let regrown = frame_of(&mut fx, window, 2);
    let root = regrown
        .parts
        .iter()
        .find(|part| part.id == regrown.root)
        .expect("root part");
    assert!(
        matches!(root.content, SurfaceContent::Buffer(_)),
        "the regrown tree kept a root Live only showed alone"
    );
    fx.server.send(ToFloor::SurfaceFrameDone {
        window,
        frame: regrown,
    });
}

/// A window with a child surface redraws only its root (a resize, a
/// blinking cursor): the root goes out in a tree frame that keeps the
/// child. A root-only frame would tell Live the window is one surface and
/// the child's next `Keep` would name a part Live dropped.
#[test]
fn n02b_t_a_root_redraw_in_a_tree_keeps_the_tree() {
    let mut fx = fx();
    let window = fx.opened();
    fx.until(|client| client.configured);
    let qh = fx.queue.handle();
    let child = fx
        .client
        .create_subsurface(&qh, (24, 18))
        .expect("wl_subcompositor");
    fx.client.draw_subsurface(&child, &qh, (32, 20), 220);
    fx.show(window, 1);
    let tree = frame_of(&mut fx, window, 2);
    // The root redraws while Live still holds the tree's root picture: the
    // Floor holds the new buffer until the picture comes back.
    fx.client.draw_now(&qh);
    for _ in 0..5 {
        fx.step();
    }
    fx.server.send(ToFloor::SurfaceFrameDone {
        window,
        frame: tree,
    });
    // Every frame after it keeps the tree; one carries the new root.
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        assert!(Instant::now() < deadline, "the new root never came");
        let frame = fx.take_frame(window);
        assert_eq!(
            frame.parts.len(),
            2,
            "a root redraw left the tree as a root-only frame"
        );
        let carries_root = frame.parts.iter().any(|part| {
            part.id == frame.root && matches!(part.content, SurfaceContent::Picture(_))
        });
        fx.server.send(ToFloor::SurfaceFrameDone { window, frame });
        if carries_root {
            break;
        }
    }
}

/// The next frame of `window` with `parts` parts; frames of another shape
/// before it are returned as Live would.
fn frame_of(fx: &mut Fx, window: WindowId, parts: usize) -> SurfaceFrame {
    loop {
        let frame = fx.take_frame(window);
        if frame.parts.len() == parts {
            return frame;
        }
        fx.server.send(ToFloor::SurfaceFrameDone { window, frame });
    }
}

#[test]
fn n02b_e_returned_frame_cannot_release_another_windows_dmabuf() {
    let mut fx = fx_offering(vec![(ARGB, LINEAR)]);
    let window = fx.opened();
    fx.until(|client| client.configured);

    let (mut other, mut other_queue) = client_of(&fx.server, ClientConfig::default());
    let other_window = loop {
        other_queue
            .roundtrip(&mut other)
            .expect("second client roundtrip");
        if let Ok(FromFloor::Opened { window, .. }) = fx.rx.recv_timeout(Duration::from_secs(1)) {
            break window;
        }
    };

    let qh = fx.queue.handle();
    let child = fx
        .client
        .create_subsurface(&qh, (24, 18))
        .expect("wl_subcompositor");
    let plane = file(480 * 300 * 4);
    let buffer = fx
        .client
        .attach_dmabuf_to(&qh, &child, plane.as_fd(), 480, 300, 480 * 4, ARGB, LINEAR)
        .expect("dmabuf buffer");
    let buffer_id = wayland_client::Proxy::id(&buffer);
    fx.show(window, 1);
    let frame = fx.take_frame(window);
    let (id, commit) = frame
        .parts
        .iter()
        .find_map(|part| match &part.content {
            SurfaceContent::Buffer(buffer) => Some((buffer.id, buffer.commit)),
            _ => None,
        })
        .expect("child DMA-BUF frame part");

    // This structurally valid return is for another window. It must not
    // release the commit owned by `window`.
    fx.server.send(ToFloor::SurfaceFrameDone {
        window: other_window,
        frame: SurfaceFrame {
            generation: 1,
            root: SurfacePartId(1),
            parts: vec![SurfacePart {
                id: SurfacePartId(1),
                offset: (0, 0),
                layout: SurfaceLayout {
                    crop: Area::whole(480, 300),
                    logical: (480, 300),
                    opaque: true,
                },
                content: SurfaceContent::Buffer(GpuBuffer {
                    id,
                    commit,
                    planes: None,
                    size: (480, 300),
                    crop: Area::whole(480, 300),
                    logical: (480, 300),
                    opaque: true,
                }),
            }],
            aside: Vec::new(),
        },
    });
    fx.step();
    assert!(!fx.client.released.contains(&buffer_id));

    fx.server.send(ToFloor::SurfaceFrameDone { window, frame });
    fx.until(|client| client.released.contains(&buffer_id));
    drop(other_queue);
    drop(other);
}

#[test]
fn n02_a_new_title_is_told() {
    let mut fx = fx();
    let window = fx.opened();
    fx.client.set_title("hello");
    let title = fx.expect(|m| match m {
        FromFloor::Retitled { window: w, title } if *w == window => Some(title.clone()),
        _ => None,
    });
    assert_eq!(title, "hello");
}

#[test]
fn n03_a_configure_sizes_the_client_with_its_states() {
    let mut fx = fx();
    let window = fx.opened();
    let before = fx.client.configures;
    fx.server.send(ToFloor::Configure {
        window,
        size: (600, 400),
        activated: true,
        maximized: false,
        tiled: Edges::ALL,
        resizing: false,
        fullscreen: false,
    });
    fx.until(|c| c.configures > before);
    assert_eq!(fx.client.asked, (Some(600), Some(400)));
    let state = fx.client.state.expect("state");
    assert!(state.contains(WindowState::ACTIVATED));
    assert!(state.contains(WindowState::TILED));
    assert!(!state.contains(WindowState::MAXIMIZED));
    // The client draws at the new size when its frame is done.
    fx.show(window, 1);
    let size = fx.expect(|m| {
        root_picture(m)
            .filter(|(_, picture)| picture.width == 600)
            .map(|(_, picture)| (picture.width, picture.height))
    });
    assert_eq!(size, (600, 400));

    fx.server.send(ToFloor::Configure {
        window,
        size: (1280, 764),
        activated: false,
        maximized: true,
        tiled: Edges::default(),
        resizing: false,
        fullscreen: false,
    });
    let before = fx.client.configures;
    fx.until(|c| c.configures > before);
    let state = fx.client.state.expect("state");
    assert!(state.contains(WindowState::MAXIMIZED));
    assert!(!state.contains(WindowState::ACTIVATED));
}

#[test]
fn n04_close_from_live_reaches_the_client() {
    let mut fx = fx();
    let window = fx.opened();
    fx.server.send(ToFloor::Close(window));
    fx.until(|c| c.closed);
}

#[test]
fn n05_a_disconnect_closes_the_window() {
    let mut fx = fx();
    let window = fx.opened();
    let Fx {
        client,
        queue,
        mut log,
        rx,
        server,
        ..
    } = fx;
    drop(queue);
    drop(client);
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline && !log.iter().any(|m| matches!(m, FromFloor::Disconnected(_)))
    {
        if let Ok(m) = rx.recv_timeout(Duration::from_millis(50)) {
            log.push(m);
        }
    }
    let closed = log
        .iter()
        .position(|m| matches!(m, FromFloor::Closed(w) if *w == window));
    let gone = log
        .iter()
        .position(|m| matches!(m, FromFloor::Disconnected(_)));
    assert!(closed.is_some() && gone.is_some(), "{log:?}");
    assert!(closed < gone, "its windows close first: {log:?}");
    drop(server);
}

#[test]
fn n05_b_disconnect_reclaims_a_held_subsurface_frame() {
    let mut fx = fx();
    let window = fx.opened();
    fx.until(|client| client.configured);
    let qh = fx.queue.handle();
    let child = fx
        .client
        .create_subsurface(&qh, (24, 18))
        .expect("wl_subcompositor");
    fx.client.draw_subsurface(&child, &qh, (32, 20), 220);
    fx.show(window, 1);
    let _held_frame = fx.take_frame(window);

    let Fx {
        client,
        queue,
        mut log,
        rx,
        server,
        ..
    } = fx;
    drop(queue);
    drop(client);
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline
        && !log
            .iter()
            .any(|message| matches!(message, FromFloor::Disconnected(_)))
    {
        if let Ok(message) = rx.recv_timeout(Duration::from_millis(50)) {
            log.push(message);
        }
    }
    assert!(
        log.iter()
            .any(|message| matches!(message, FromFloor::Closed(id) if *id == window)),
        "the held tree window did not close: {log:?}"
    );
    assert!(
        log.iter()
            .any(|message| matches!(message, FromFloor::Disconnected(_))),
        "the held tree client did not disconnect: {log:?}"
    );
    drop(server);
}

#[test]
fn n05_c_disconnect_reclaims_a_held_dmabuf_subsurface_frame() {
    let mut fx = fx_offering(vec![(ARGB, LINEAR)]);
    let window = fx.opened();
    fx.until(|client| client.configured);
    let qh = fx.queue.handle();
    let child = fx
        .client
        .create_subsurface(&qh, (24, 18))
        .expect("wl_subcompositor");
    let plane = file(480 * 300 * 4);
    fx.client
        .attach_dmabuf_to(&qh, &child, plane.as_fd(), 480, 300, 480 * 4, ARGB, LINEAR)
        .expect("dmabuf buffer");
    fx.show(window, 1);
    let _held_frame = fx.take_frame(window);

    let Fx {
        client,
        queue,
        mut log,
        rx,
        server,
        ..
    } = fx;
    drop(queue);
    drop(client);
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline
        && !log
            .iter()
            .any(|message| matches!(message, FromFloor::Disconnected(_)))
    {
        if let Ok(message) = rx.recv_timeout(Duration::from_millis(50)) {
            log.push(message);
        }
    }
    assert!(
        log.iter()
            .any(|message| matches!(message, FromFloor::Closed(id) if *id == window)),
        "the held DMA-BUF tree window did not close: {log:?}"
    );
    assert!(
        log.iter()
            .any(|message| matches!(message, FromFloor::Disconnected(_))),
        "the held DMA-BUF tree client did not disconnect: {log:?}"
    );
    drop(server);
}

#[test]
fn n05_d_disconnect_reclaims_a_held_gpu_tree_and_keeps_server_alive() {
    let mut fx = fx_offering(vec![(ARGB, LINEAR)]);
    let window = fx.opened();
    fx.until(|client| client.configured);
    let qh = fx.queue.handle();
    fx.show(window, 1);

    let child = fx
        .client
        .create_subsurface(&qh, (24, 18))
        .expect("wl_subcompositor");
    let child_plane = file(480 * 300 * 4);
    let child_buffer = fx
        .client
        .dmabuf_buffer(&qh, child_plane.as_fd(), 480, 300, 480 * 4, ARGB, LINEAR)
        .expect("child dmabuf buffer");
    let root_plane = file(480 * 300 * 4);
    let root_buffer = fx
        .client
        .dmabuf_buffer(&qh, root_plane.as_fd(), 480, 300, 480 * 4, ARGB, LINEAR)
        .expect("root dmabuf buffer");
    fx.client.attach_to(&child, &child_buffer, 480, 300);
    fx.client.attach(&root_buffer, 480, 300);
    let held = fx.take_frame(window);
    assert_eq!(held.parts.len(), 2);
    assert!(
        held.parts
            .iter()
            .all(|part| matches!(part.content, SurfaceContent::Buffer(_)))
    );

    let Fx {
        client,
        queue,
        mut log,
        rx,
        server,
        ..
    } = fx;
    drop(queue);
    drop(client);
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline
        && !log
            .iter()
            .any(|message| matches!(message, FromFloor::Disconnected(_)))
    {
        if let Ok(message) = rx.recv_timeout(Duration::from_millis(50)) {
            log.push(message);
        }
    }
    assert!(
        log.iter()
            .any(|message| matches!(message, FromFloor::Closed(id) if *id == window)),
        "the held GPU tree window did not close: {log:?}"
    );
    assert!(
        log.iter()
            .any(|message| matches!(message, FromFloor::Disconnected(_))),
        "the held GPU tree client did not disconnect: {log:?}"
    );

    // Reclaiming both complete-frame GPU leases must not terminate the
    // protocol server or poison its global hold ledger.
    let (mut next, mut next_queue) = client_of(&server, ClientConfig::default());
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut opened = false;
    while Instant::now() < deadline && !opened {
        next_queue
            .roundtrip(&mut next)
            .expect("next client roundtrip");
        while let Ok(message) = rx.try_recv() {
            opened |= matches!(message, FromFloor::Opened { .. });
        }
    }
    assert!(
        opened,
        "server did not accept a client after GPU-tree disconnect"
    );
    drop(next_queue);
    drop(next);
    drop(server);
}

#[test]
fn n06_a_a_returned_frame_answers_the_frame_callback() {
    let mut fx = fx();
    let window = fx.opened();
    fx.until(|c| c.frames_drawn > 0);
    assert_eq!(fx.client.frames_done, 0, "no frame was shown yet");
    fx.show(window, 1);
    fx.until(|c| c.frames_done > 0);
}

#[test]
fn n06_b_gpu_frame_done_answers_the_callback_for_that_commit() {
    let mut fx = fx_offering(vec![(ARGB, LINEAR)]);
    let window = fx.opened();
    fx.until(|client| client.configured);
    let plane = file(480 * 300 * 4);
    let qh = fx.queue.handle();
    let buffer = fx
        .client
        .attach_dmabuf_with_frame(&qh, plane.as_fd(), 480, 300, 480 * 4, ARGB, LINEAR)
        .expect("dmabuf buffer");
    fx.expect(|message| root_buffer(message).is_some().then_some(()));
    let gpu_id = gpu_sent(&fx)[0].1;

    // The DMA-BUF is in Live's ownership ledger, but the callback belongs to
    // the physical presentation boundary. A protocol-side buffer emission
    // must not answer it early.
    assert_eq!(fx.client.frames_done, 0, "GPU commit was not shown yet");
    fx.return_gpu_root(window);
    fx.until(|client| client.frames_done > 0);

    // The frame's return is not the DMA-BUF release boundary. Live still returns the
    // commit through its explicit release ledger after it is no longer held.
    let id = wayland_client::Proxy::id(&buffer);
    fx.server.send(ToFloor::Release {
        id: gpu_id,
        upto: 1,
    });
    fx.until(|client| client.released.contains(&id));
}

#[test]
fn n14_pictures_wait_for_the_frame_that_shows_the_last() {
    let mut fx = fx();
    let window = fx.opened();
    let pictures = |fx: &Fx| {
        fx.log
            .iter()
            .filter(|m| root_picture(m).is_some_and(|(w, _)| *w == window))
            .count()
    };
    fx.expect(|m| root_picture(m).is_some().then_some(()));
    // Two more commits before Live showed the first: none is sent yet,
    // the newest is kept.
    let qh = fx.queue.handle();
    fx.client.draw_now(&qh);
    fx.client.draw_now(&qh);
    for _ in 0..5 {
        fx.step();
    }
    assert_eq!(pictures(&fx), 1);
    fx.show(window, 1);
    let deadline = Instant::now() + Duration::from_secs(5);
    while pictures(&fx) < 2 && Instant::now() < deadline {
        fx.step();
    }
    for _ in 0..5 {
        fx.step();
    }
    assert_eq!(pictures(&fx), 2, "only the newest of the two");
}

/// The grey of pixel (x, y) of `picture` (its first byte, B).
fn grey(picture: &Picture, x: u32, y: u32) -> u8 {
    picture.pixels[((y * picture.width + x) * 4) as usize]
}

#[test]
fn n40_only_the_damaged_part_is_read() {
    let mut fx = fx();
    let window = fx.opened();
    let first = fx.show(window, 1);
    let before = grey(&first, 5, 5);
    // A buffer that is 99 in the damaged part and 7 elsewhere: only the
    // damage may be read, so no 7 shows.
    let qh = fx.queue.handle();
    fx.client.paint(&qh, (10, 20, 30, 5), |x, y| {
        if (10..40).contains(&x) && (20..25).contains(&y) {
            99
        } else {
            7
        }
    });
    let second = fx.show(window, 2);
    assert_eq!(
        second.changed,
        Area {
            x: 10,
            y: 20,
            width: 30,
            height: 5
        }
    );
    assert_eq!(grey(&second, 10, 20), 99);
    assert_eq!(grey(&second, 39, 24), 99);
    assert_eq!(grey(&second, 5, 5), before, "outside the damage is kept");
    assert_eq!(grey(&second, 40, 24), grey(&first, 40, 24));
}

#[test]
fn n41_buffers_wait_while_live_has_the_picture_and_join_their_damage() {
    let mut fx = fx();
    let window = fx.opened();
    fx.show(window, 1);
    fx.expect(|m| root_picture(m).is_some().then_some(()));
    let n = fx.pictures().len();
    // The second picture is with Live (not given back) while the client
    // commits twice more: nothing is sent, the newest buffer waits.
    let qh = fx.queue.handle();
    fx.client.paint(&qh, (0, 0, 480, 300), |_, _| 50);
    fx.step();
    let lent = fx.pictures().len();
    assert_eq!(lent, n + 1, "the first commit goes at once");
    // A client that keeps what it drew: area A is 60, then B is 70.
    fx.client.paint(
        &qh,
        (0, 0, 10, 10),
        |x, y| {
            if x < 10 && y < 10 { 60 } else { 50 }
        },
    );
    fx.client.paint(&qh, (100, 100, 10, 10), |x, y| {
        if x < 10 && y < 10 {
            60
        } else if (100..110).contains(&x) && (100..110).contains(&y) {
            70
        } else {
            50
        }
    });
    for _ in 0..5 {
        fx.step();
    }
    assert_eq!(fx.pictures().len(), lent, "nothing sent while lent");
    // Live gives it back: the newest buffer is read, both damages joined.
    let given = fx.show(window, lent);
    assert_eq!(grey(&given, 200, 200), 50);
    let next = fx.show(window, lent + 1);
    assert_eq!(
        next.changed,
        Area {
            x: 0,
            y: 0,
            width: 110,
            height: 110
        }
    );
    assert_eq!((grey(&next, 5, 5), grey(&next, 105, 105)), (60, 70));
}

#[test]
fn n42_an_xrgb_picture_is_opaque() {
    let (server, rx) = server();
    let (client, queue) = client_of(
        &server,
        ClientConfig {
            opaque: true,
            ..ClientConfig::default()
        },
    );
    let mut fx = Fx {
        server,
        rx,
        log: Vec::new(),
        client,
        queue,
        broken: false,
        error: None,
        shown: std::collections::HashSet::new(),
    };
    assert!(fx.expect(root_layout).opaque);
    // ARGB is not (the fixture's default).
    let mut argb = fx_default();
    assert!(!argb.expect(root_layout).opaque);
}

fn fx_default() -> Fx {
    fx()
}

/// Configure `window` to `size`.
fn configure(fx: &Fx, window: WindowId, size: (u32, u32)) {
    fx.server.send(ToFloor::Configure {
        window,
        size,
        activated: true,
        maximized: false,
        tiled: Edges::default(),
        resizing: true,
        fullscreen: false,
    });
}

#[test]
fn n43_a_newer_size_waits_until_the_client_answered_the_last() {
    let mut fx = fx();
    let window = fx.opened();
    fx.show(window, 1);
    configure(&fx, window, (600, 400));
    fx.until(|c| c.asked == (Some(600), Some(400)));
    // The client acked but has not drawn: 700 waits.
    configure(&fx, window, (700, 500));
    configure(&fx, window, (710, 510));
    for _ in 0..5 {
        fx.step();
    }
    assert_eq!(fx.client.asked, (Some(600), Some(400)), "not asked yet");
    // It draws at 600 (committing after its ack): the newest size goes,
    // not 700.
    let qh = fx.queue.handle();
    fx.client.draw_now(&qh);
    fx.until(|c| c.asked == (Some(710), Some(510)));
    let asked: Vec<_> = fx.client.history.iter().map(|c| (c.0, c.1)).collect();
    assert!(!asked.contains(&(Some(700), Some(500))), "{asked:?}");
}

#[test]
fn n44_a_client_that_does_not_answer_gets_the_newest_size_after_100_ms() {
    let mut fx = fx();
    let window = fx.opened();
    configure(&fx, window, (600, 400));
    fx.until(|c| c.asked == (Some(600), Some(400)));
    // Its frames are never done, so it never draws at 600.
    let sent = Instant::now();
    configure(&fx, window, (700, 500));
    fx.until(|c| c.asked == (Some(700), Some(500)));
    assert!(
        sent.elapsed() >= Duration::from_millis(90),
        "{:?}",
        sent.elapsed()
    );
}

#[test]
fn n45_at_scale_2_clients_are_told_it_and_pictures_are_half_as_large_logically() {
    let mut fx = fx();
    let window = fx.opened();
    fx.server.send(ToFloor::Output {
        width: 1280,
        height: 800,
        scale: 2.0,
    });
    fx.until(|c| c.scale_told == 2 && c.fraction_told == Some(240));
    fx.show(window, 1);
    let qh = fx.queue.handle();
    fx.client.draw_scaled(&qh, (960, 600), 2, None);
    let picture = fx.show(window, 2);
    assert_eq!((picture.width, picture.height), (960, 600));
    assert_eq!(fx.newest_layout().logical, (480, 300));
}

#[test]
fn n46_a_viewport_gives_the_logical_size_at_a_fractional_scale() {
    let mut fx = fx();
    let window = fx.opened();
    fx.server.send(ToFloor::Output {
        width: 1280,
        height: 800,
        scale: 1.5,
    });
    // 1.5 is 180 in 120ths; the integer scale is rounded up.
    fx.until(|c| c.fraction_told == Some(180) && c.scale_told == 2);
    fx.show(window, 1);
    let qh = fx.queue.handle();
    fx.client.draw_scaled(&qh, (720, 450), 1, Some((480, 300)));
    let picture = fx.show(window, 2);
    assert_eq!((picture.width, picture.height), (720, 450));
    assert_eq!(fx.newest_layout().logical, (480, 300));
}

#[test]
fn n46_b_fractional_output_scale_preserves_tree_geometry_in_logical_pixels() {
    let mut fx = fx();
    let window = fx.opened();
    fx.until(|client| client.configured);
    fx.show(window, 1);

    fx.server.send(ToFloor::Output {
        width: 1280,
        height: 800,
        scale: 1.5,
    });
    fx.until(|client| client.fraction_told == Some(180) && client.scale_told == 2);

    let qh = fx.queue.handle();
    let child = fx
        .client
        .create_subsurface(&qh, (24, 18))
        .expect("wl_subcompositor");
    fx.client.draw_subsurface(&child, &qh, (120, 80), 220);
    let frame = fx.take_frame(window);

    assert_eq!(frame.parts.len(), 2);
    assert_eq!(frame.parts[0].offset, (0, 0));
    assert_eq!(frame.parts[0].layout.logical, (480, 300));
    assert_eq!(frame.parts[1].offset, (24, 18));
    assert_eq!(frame.parts[1].layout.logical, (120, 80));
    fx.server.send(ToFloor::SurfaceFrameDone { window, frame });
}

#[test]
fn n46_c_tree_geometry_stays_logical_at_scale_1_25_and_2() {
    for (scale, fraction) in [(1.25, 150), (2.0, 240)] {
        let mut fx = fx();
        let window = fx.opened();
        fx.until(|client| client.configured);
        fx.show(window, 1);
        fx.server.send(ToFloor::Output {
            width: 1280,
            height: 800,
            scale,
        });
        fx.until(|client| client.fraction_told == Some(fraction) && client.scale_told == 2);

        let qh = fx.queue.handle();
        let child = fx
            .client
            .create_subsurface(&qh, (24, 18))
            .expect("wl_subcompositor");
        fx.client.draw_subsurface(&child, &qh, (120, 80), 220);
        let frame = fx.take_frame(window);
        assert_eq!(frame.parts[0].offset, (0, 0));
        assert_eq!(frame.parts[0].layout.logical, (480, 300));
        assert_eq!(frame.parts[1].offset, (24, 18));
        assert_eq!(frame.parts[1].layout.logical, (120, 80));
        fx.server.send(ToFloor::SurfaceFrameDone { window, frame });
    }
}

#[test]
fn n47_only_the_picture_lent_last_ends_the_lending() {
    let mut fx = fx();
    let window = fx.opened();
    let first = fx.show(window, 1);
    fx.expect(|m| root_picture(m).is_some().then_some(()));
    let qh = fx.queue.handle();
    fx.client.paint(&qh, (0, 0, 8, 8), |_, _| 50);
    fx.step();
    let lent = fx.pictures().len();
    // A frame that did not take the picture, and the first picture given
    // back a second time: neither ends the lending, so the next commit
    // waits.
    fx.refresh(window, 1);
    fx.return_picture(window, &first);
    fx.client.paint(&qh, (0, 0, 8, 8), |_, _| 60);
    for _ in 0..5 {
        fx.step();
    }
    assert_eq!(fx.pictures().len(), lent, "still lent");
    let given = fx.show(window, lent);
    assert_eq!(grey(&given, 1, 1), 50);
    let next = fx.show(window, lent + 1);
    assert_eq!(grey(&next, 1, 1), 60);
}

/// The render node the fixtures offer as Live's (226:128, `dev_t`).
const RENDER_DEV: u64 = (226 << 8) | 128;

/// DRM `ARGB8888` and the linear modifier.
const ARGB: u32 = 0x3432_5241;
const LINEAR: u64 = 0;

/// Live offers its GPU, with `layouts` and `memory`.
fn dmabuf(layouts: Vec<(u32, u64)>, memory: Option<u64>) -> ToFloor {
    let layouts = layouts.into_iter();
    ToFloor::Dmabuf {
        render_node: RENDER_DEV,
        layouts: layouts
            .map(|(format, modifier)| DmabufLayout {
                format,
                modifier,
                plane_count: 1,
                max_width: MAX_SIDE as u32,
                max_height: MAX_SIDE as u32,
            })
            .collect(),
        memory,
    }
}

/// The fixture with `linux-dmabuf-v1` offered for `layouts` before the
/// client connects, as Live does once its GPU is known.
fn fx_offering(layouts: Vec<(u32, u64)>) -> Fx {
    let (server, rx) = server();
    server.send(dmabuf(layouts, None));
    let (client, queue) = client_of(&server, ClientConfig::default());
    Fx {
        server,
        rx,
        log: Vec::new(),
        client,
        queue,
        broken: false,
        error: None,
        shown: std::collections::HashSet::new(),
    }
}

/// The GPU buffers sent so far, without their planes: (window, id, has
/// planes, size, crop, logical).
type Sent = (WindowId, u64, bool, (u32, u32), Area, (u32, u32));

/// How the root is shown in a frame with a picture of it.
fn root_layout(message: &FromFloor) -> Option<SurfaceLayout> {
    root_picture(message)?;
    match message {
        FromFloor::Frame { frame, .. } => {
            let root = frame.parts.iter().find(|part| part.id == frame.root)?;
            Some(root.layout)
        }
        _ => None,
    }
}

fn gpu_sent(fx: &Fx) -> Vec<Sent> {
    fx.log
        .iter()
        .filter_map(|m| {
            root_buffer(m).map(|(window, buffer)| {
                (
                    *window,
                    buffer.id,
                    buffer.planes.is_some(),
                    buffer.size,
                    buffer.crop,
                    buffer.logical,
                )
            })
        })
        .collect()
}

/// The GPU buffers sent so far: (id, commit).
/// A frame for `window` that the test has not acknowledged with
/// [`Fx::show`].
fn unshown_frame(
    shown: &std::collections::HashSet<u64>,
    message: &FromFloor,
    window: WindowId,
) -> bool {
    matches!(message, FromFloor::Frame { window: w, frame }
        if *w == window && !shown.contains(&frame.generation))
}

/// `frame` as Live gives it back once shown: pictures with it, GPU buffers
/// as `Keep` (a buffer shown alone is held by the showing until
/// [`ToFloor::Release`]).
fn as_returned(frame: &SurfaceFrame) -> SurfaceFrame {
    SurfaceFrame {
        generation: frame.generation,
        root: frame.root,
        parts: frame
            .parts
            .iter()
            .map(|part| SurfacePart {
                id: part.id,
                offset: part.offset,
                layout: part.layout,
                content: match &part.content {
                    SurfaceContent::Picture(picture) => SurfaceContent::Picture(picture.clone()),
                    SurfaceContent::Buffer(_) | SurfaceContent::Keep => SurfaceContent::Keep,
                },
            })
            .collect(),
        aside: Vec::new(),
    }
}

/// A frame's parts as letters, for assertion messages: `K` keep, `P` a
/// picture, `B` a GPU buffer.
fn content_kinds(frame: &SurfaceFrame) -> String {
    frame
        .parts
        .iter()
        .map(|part| match part.content {
            SurfaceContent::Keep => 'K',
            SurfaceContent::Picture(_) => 'P',
            SurfaceContent::Buffer(_) => 'B',
        })
        .collect()
}

/// The root-only frame in `log` that lent `picture` to Live, as returned.
fn frame_lending(log: &[FromFloor], window: WindowId, picture: &Picture) -> Option<SurfaceFrame> {
    log.iter().find_map(|m| match m {
        FromFloor::Frame { window: w, frame } if *w == window => root_picture(m)
            .filter(|(_, lent)| lent.lend == picture.lend)
            .map(|_| as_returned(frame)),
        _ => None,
    })
}

/// A root-only frame's window and picture: the content of a window that is
/// one surface.
fn root_picture(message: &FromFloor) -> Option<(&WindowId, &Picture)> {
    let FromFloor::Frame { window, frame } = message else {
        return None;
    };
    if !frame.is_root_only() {
        return None;
    }
    match &frame.parts[0].content {
        SurfaceContent::Picture(picture) => Some((window, picture)),
        _ => None,
    }
}

/// A root-only frame's window and GPU buffer.
fn root_buffer(message: &FromFloor) -> Option<(&WindowId, &GpuBuffer)> {
    let FromFloor::Frame { window, frame } = message else {
        return None;
    };
    if !frame.is_root_only() {
        return None;
    }
    match &frame.parts[0].content {
        SurfaceContent::Buffer(buffer) => Some((window, buffer)),
        _ => None,
    }
}

fn commits(fx: &Fx) -> Vec<(u64, u64)> {
    fx.log
        .iter()
        .filter_map(|m| root_buffer(m).map(|(_, buffer)| (buffer.id, buffer.commit)))
        .collect()
}

#[test]
fn n50_without_lives_gpu_there_is_no_dmabuf() {
    let mut fx = fx();
    fx.opened();
    assert!(fx.client.dmabuf.is_none());
}

#[test]
fn n51_a_gpu_buffer_is_sent_once_with_its_plane_and_released_when_live_says() {
    let mut fx = fx_offering(vec![(ARGB, LINEAR)]);
    let window = fx.opened();
    assert!(fx.client.dmabuf.is_some(), "offered");
    let f = file(480 * 300 * 4);
    let qh = fx.queue.handle();
    let buffer = fx
        .client
        .attach_dmabuf(&qh, f.as_fd(), 480, 300, 480 * 4, ARGB, LINEAR)
        .expect("dmabuf buffer");
    fx.expect(|m| root_buffer(m).is_some().then_some(()));
    let plane = fx.log.iter().find_map(|m| {
        root_buffer(m).and_then(|(_, buffer)| {
            buffer.planes.as_ref().and_then(|planes| {
                planes
                    .first()
                    .map(|p| (p.format, p.modifier, p.offset, p.stride))
            })
        })
    });
    assert_eq!(plane, Some((ARGB, LINEAR, 0, 480 * 4)));
    let first = gpu_sent(&fx)[0];
    assert_eq!(
        first,
        (
            window,
            first.1,
            true,
            (480, 300),
            Area::whole(480, 300),
            (480, 300)
        )
    );
    // Committed again: the same number, no plane; never released by the
    // server itself.
    fx.client.attach(&buffer, 480, 300);
    while gpu_sent(&fx).len() < 2 {
        fx.step();
    }
    let second = gpu_sent(&fx)[1];
    assert_eq!((second.1, second.2), (first.1, false));
    for _ in 0..5 {
        fx.step();
    }
    assert!(
        fx.client.released.is_empty(),
        "the client's until Live says"
    );
    // Commits 1 and 2: Live is done with both.
    assert_eq!(commits(&fx), [(first.1, 1), (first.1, 2)]);
    fx.server.send(ToFloor::Release {
        id: first.1,
        upto: 2,
    });
    let id = wayland_client::Proxy::id(&buffer);
    fx.until(|c| c.released.contains(&id));
}

#[test]
fn n51b_gpu_hold_budget_defers_the_seventeenth_commit_until_release() {
    const MAX_HELD: usize = 16;

    let mut fx = fx_offering(vec![(ARGB, LINEAR)]);
    let window = fx.opened();
    let plane = file(480 * 300 * 4);
    let qh = fx.queue.handle();
    let buffer = fx
        .client
        .dmabuf_buffer(&qh, plane.as_fd(), 480, 300, 480 * 4, ARGB, LINEAR)
        .expect("dmabuf buffer");

    for commit in 1..=MAX_HELD {
        fx.client.attach(&buffer, 480, 300);
        while commits(&fx).len() < commit {
            fx.step();
        }
    }
    let sent = commits(&fx);
    assert_eq!(sent.len(), MAX_HELD);
    let id = sent[0].0;

    // The next commit remains in Floor's deferred ledger. It must not be
    // sent or released while all sixteen prior holds are outstanding.
    fx.client.attach(&buffer, 480, 300);
    for _ in 0..10 {
        fx.step();
    }
    assert_eq!(commits(&fx).len(), MAX_HELD);
    assert!(fx.client.released.is_empty());

    // Earlier root-only frames were counted above; the next one is
    // the deferred commit.
    fx.drop_frames(window);
    fx.server.send(ToFloor::Release { id, upto: 1 });
    let frame = fx.take_frame(window);
    let SurfaceContent::Buffer(deferred) = &frame.parts[0].content else {
        panic!("deferred GPU commit did not resume as a frame");
    };
    assert_eq!((deferred.id, deferred.commit), (id, 17));
    fx.server.send(ToFloor::SurfaceFrameDone { window, frame });
    let buffer_id = wayland_client::Proxy::id(&buffer);
    fx.until(|client| client.released.contains(&buffer_id));
}

/// N194: Live gives back every commit it has of a buffer while a newer one
/// is not sent yet. The buffer stays the server's until Live is done with
/// that one too.
#[test]
fn n194_a_buffer_with_a_commit_not_sent_yet_is_not_given_back() {
    const MAX_HELD: u64 = 16;
    let mut fx = fx_offering(vec![(ARGB, LINEAR)]);
    fx.opened();
    let plane = file(480 * 300 * 4);
    let qh = fx.queue.handle();
    let buffer = fx
        .client
        .dmabuf_buffer(&qh, plane.as_fd(), 480, 300, 480 * 4, ARGB, LINEAR)
        .expect("dmabuf buffer");
    for n in 1..=MAX_HELD {
        fx.client.attach(&buffer, 480, 300);
        fx.expect(|m| root_buffer(m).filter(|(_, b)| b.commit == n).map(|_| ()));
    }
    let id = commits(&fx)[0].0;
    fx.client.attach(&buffer, 480, 300);
    fx.step();
    fx.server.send(ToFloor::Release { id, upto: MAX_HELD });
    let upto = MAX_HELD + 1;
    fx.expect(|m| root_buffer(m).filter(|(_, b)| b.commit == upto).map(|_| ()));
    fx.step();
    assert!(fx.client.released.is_empty(), "Live has the newest commit");

    fx.server.send(ToFloor::Release { id, upto });
    let buffer = wayland_client::Proxy::id(&buffer);
    fx.until(|c| c.released.contains(&buffer));
    assert_eq!(fx.client.released.len(), 1, "back once");
}

#[test]
fn n51c_explicit_sync_hold_budget_preserves_release_order() {
    let Some(gpu) = gpu("n51c") else {
        return;
    };
    const MAX_HELD: u64 = 16;
    let (mut fx, acquire, timeline) = fx_synced(&gpu);
    let window = fx.opened();
    let (release, fd) = gpu.timeline();
    let qh = fx.queue.handle();
    let releases = fx
        .client
        .import_timeline(&qh, fd.as_fd())
        .expect("release timeline");
    let plane = file(480 * 300 * 4);
    let buffer = fx
        .client
        .dmabuf_buffer(&qh, plane.as_fd(), 480, 300, 480 * 4, ARGB, LINEAR)
        .expect("dmabuf buffer");

    for n in 1..=MAX_HELD + 1 {
        fx.client.set_points((&timeline, n), (&releases, n));
        fx.client.attach(&buffer, 480, 300);
        gpu.syncobj_timeline_signal(&[acquire], &[n])
            .expect("acquire signal");
        if n <= MAX_HELD {
            while commits(&fx).len() < usize::try_from(n).expect("small") {
                fx.step();
            }
        } else {
            for _ in 0..10 {
                fx.step();
            }
        }
    }
    let sent = commits(&fx);
    assert_eq!(sent.len(), usize::try_from(MAX_HELD).expect("small"));
    let id = sent[0].0;
    assert_eq!(gpu.reached(release), 0);

    // Earlier root-only frames were counted above; the next one is
    // the deferred commit.
    fx.drop_frames(window);
    fx.server.send(ToFloor::Release { id, upto: 1 });
    while gpu.reached(release) < 1 {
        fx.step();
    }
    let frame = fx.take_frame(window);
    let SurfaceContent::Buffer(deferred) = &frame.parts[0].content else {
        panic!("deferred explicit-sync commit did not resume as a frame");
    };
    assert_eq!((deferred.id, deferred.commit), (id, MAX_HELD + 1));
    fx.server.send(ToFloor::SurfaceFrameDone { window, frame });
    let buffer_id = wayland_client::Proxy::id(&buffer);
    fx.until(|client| client.released.contains(&buffer_id));
    assert!(gpu.reached(release) > MAX_HELD);
}

#[test]
fn n51d_multi_window_gpu_consumption_is_released_independently() {
    let mut fx = fx_offering(vec![(ARGB, LINEAR)]);
    let first_window = fx.opened();
    let (mut other, second_window) = fx.other();
    let first_plane = file(480 * 300 * 4);
    let second_plane = file(480 * 300 * 4);
    let first_qh = fx.queue.handle();
    let first_buffer = fx
        .client
        .attach_dmabuf(
            &first_qh,
            first_plane.as_fd(),
            480,
            300,
            480 * 4,
            ARGB,
            LINEAR,
        )
        .expect("first dmabuf buffer");
    let first_buffer_id = wayland_client::Proxy::id(&first_buffer);
    let first_commit = loop {
        if let Some(commit) = fx.log.iter().find_map(|message| {
            root_buffer(message)
                .filter(|(window, _)| **window == first_window)
                .map(|(_, buffer)| (buffer.id, buffer.commit))
        }) {
            break commit;
        }
        fx.step();
    };

    let second_qh = other.queue.handle();
    let second_buffer = other
        .client
        .attach_dmabuf(
            &second_qh,
            second_plane.as_fd(),
            480,
            300,
            480 * 4,
            ARGB,
            LINEAR,
        )
        .expect("second dmabuf buffer");
    let second_buffer_id = wayland_client::Proxy::id(&second_buffer);
    let second_commit = loop {
        if let Some(commit) = fx.log.iter().find_map(|message| {
            root_buffer(message)
                .filter(|(window, _)| **window == second_window)
                .map(|(_, buffer)| (buffer.id, buffer.commit))
        }) {
            break commit;
        }
        fx.both(&mut other);
    };

    // Returning the second window cannot release the first window's held
    // buffer, even though both are waiting in the same Floor server.
    fx.server.send(ToFloor::Release {
        id: second_commit.0,
        upto: second_commit.1,
    });
    fx.until_other(&mut other, |client| {
        client.released.contains(&second_buffer_id)
    });
    assert!(!fx.client.released.contains(&first_buffer_id));

    fx.server.send(ToFloor::Release {
        id: first_commit.0,
        upto: first_commit.1,
    });
    fx.until(|client| client.released.contains(&first_buffer_id));
}

#[test]
fn n52_a_layout_live_does_not_import_is_refused() {
    let mut fx = fx_offering(vec![(ARGB, LINEAR)]);
    fx.opened();
    let f = file(64 * 64 * 4);
    let qh = fx.queue.handle();
    // A tiled modifier Live did not offer.
    let _ = fx
        .client
        .attach_dmabuf(&qh, f.as_fd(), 64, 64, 256, ARGB, 0x0300_0000_0060_6014);
    fx.expect(|m| matches!(m, FromFloor::Disconnected(_)).then_some(()));
    assert!(gpu_sent(&fx).is_empty());
}

#[test]
fn n53_a_destroyed_gpu_buffer_is_forgotten() {
    let mut fx = fx_offering(vec![(ARGB, LINEAR)]);
    fx.opened();
    let f = file(480 * 300 * 4);
    let qh = fx.queue.handle();
    let buffer = fx
        .client
        .attach_dmabuf(&qh, f.as_fd(), 480, 300, 480 * 4, ARGB, LINEAR)
        .expect("dmabuf buffer");
    fx.expect(|m| root_buffer(m).is_some().then_some(()));
    let id = gpu_sent(&fx)[0].1;
    buffer.destroy();
    let forgot = fx.expect(|m| match m {
        FromFloor::Forget(id) => Some(*id),
        _ => None,
    });
    assert_eq!(forgot, id);
}

#[test]
fn n54_after_lives_device_is_made_again_planes_are_sent_again() {
    let mut fx = fx_offering(vec![(ARGB, LINEAR)]);
    let window = fx.opened();
    let f = file(480 * 300 * 4);
    let qh = fx.queue.handle();
    let buffer = fx
        .client
        .attach_dmabuf(&qh, f.as_fd(), 480, 300, 480 * 4, ARGB, LINEAR)
        .expect("dmabuf buffer");
    fx.expect(|m| root_buffer(m).is_some().then_some(()));
    // Live made its device again: it offers again and asks for the window.
    fx.server.send(ToFloor::Dmabuf {
        render_node: RENDER_DEV,
        layouts: vec![DmabufLayout {
            format: ARGB,
            modifier: LINEAR,
            plane_count: 1,
            max_width: MAX_SIDE as u32,
            max_height: MAX_SIDE as u32,
        }],
        memory: None,
    });
    fx.server.send(ToFloor::Resend {
        window,
        has: Vec::new(),
    });
    while gpu_sent(&fx).len() < 2 {
        fx.step();
    }
    assert!(gpu_sent(&fx)[1].2, "the plane again, unasked by a commit");
    fx.client.attach(&buffer, 480, 300);
    while gpu_sent(&fx).len() < 3 {
        fx.step();
    }
    assert!(!gpu_sent(&fx)[2].2, "then not again");
}

/// Live's render node, for making DRM syncobj timelines as a GPU
/// client's driver does.
struct Gpu(File);

impl AsFd for Gpu {
    fn as_fd(&self) -> std::os::fd::BorrowedFd<'_> {
        self.0.as_fd()
    }
}
impl drm::Device for Gpu {}
impl drm::control::Device for Gpu {}

impl Gpu {
    /// A new timeline: its handle here and a file of it for the client.
    fn timeline(&self) -> (drm::control::syncobj::Handle, OwnedFd) {
        let handle = self.create_syncobj(false).expect("syncobj");
        let fd = self.syncobj_to_fd(handle, false).expect("syncobj fd");
        (handle, fd)
    }

    /// The last point of `timeline` signalled.
    fn reached(&self, timeline: drm::control::syncobj::Handle) -> u64 {
        let mut points = [0];
        self.syncobj_timeline_query(&[timeline], &mut points, false)
            .expect("query");
        points[0]
    }
}

/// The fixtures' render node, when it is there and its kernel can wait on
/// a syncobj point with an eventfd (what the server needs to offer
/// explicit sync); otherwise `test` is skipped, with a note.
fn gpu(test: &str) -> Option<Gpu> {
    use smithay::backend::drm::DrmDeviceFd;
    use smithay::utils::DeviceFd;
    use std::os::unix::fs::MetadataExt;
    let file = match OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/dri/renderD128")
    {
        Ok(file) if file.metadata().is_ok_and(|m| m.rdev() == RENDER_DEV) => file,
        _ => {
            eprintln!("SKIPPING {test}: no render node 226:128");
            return None;
        }
    };
    let probe = file.try_clone().expect("dup");
    let probe = DrmDeviceFd::new(DeviceFd::from(OwnedFd::from(probe)));
    if !smithay::wayland::drm_syncobj::supports_syncobj_eventfd(&probe) {
        eprintln!("SKIPPING {test}: the kernel cannot wait on a syncobj point with an eventfd");
        return None;
    }
    Some(Gpu(file))
}

/// The fixture offering DMA-BUF, its window open (with a shared-memory
/// picture), then using explicit sync with a timeline of `gpu`'s: the
/// timeline's handle and the client's object of it.
fn fx_synced(gpu: &Gpu) -> (Fx, drm::control::syncobj::Handle, Timeline) {
    let mut fx = fx_offering(vec![(ARGB, LINEAR)]);
    fx.opened();
    let qh = fx.queue.handle();
    assert!(fx.client.explicit_sync(&qh), "explicit sync offered");
    let (handle, fd) = gpu.timeline();
    let timeline = fx
        .client
        .import_timeline(&qh, fd.as_fd())
        .expect("timeline");
    fx.step();
    assert!(!fx.broken, "the timeline is imported");
    (fx, handle, timeline)
}

type Timeline = smithay_client_toolkit::reexports::protocols::wp::linux_drm_syncobj::v1::client::wp_linux_drm_syncobj_timeline_v1::WpLinuxDrmSyncobjTimelineV1;

/// Commit a 480 by 300 DMA-BUF (a file standing in for its plane) with
/// acquire point 1 and release point 2 on `timeline`.
fn commit_synced(fx: &mut Fx, timeline: &Timeline, plane: &File) -> WlBuffer {
    let qh = fx.queue.handle();
    fx.client.set_sync_points(timeline, 1, 2);
    fx.client
        .attach_dmabuf(&qh, plane.as_fd(), 480, 300, 480 * 4, ARGB, LINEAR)
        .expect("dmabuf buffer")
}

/// Talk until the client was sent a protocol error, and return it.
fn protocol_error(fx: &mut Fx) -> (u32, String) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while fx.error.is_none() && Instant::now() < deadline {
        fx.step();
    }
    fx.error.clone().expect("a protocol error")
}

#[test]
fn n55_without_lives_gpu_there_is_no_explicit_sync() {
    let mut fx = fx();
    fx.opened();
    assert!(fx.client.syncobj.is_none());
}

#[test]
fn n56_once_live_offers_its_gpu_explicit_sync_is_offered() {
    if gpu("n56").is_none() {
        return;
    }
    let mut fx = fx_offering(vec![(ARGB, LINEAR)]);
    fx.opened();
    assert!(fx.client.syncobj.is_some());
}

#[test]
fn n57_a_commit_waits_for_its_acquire_point() {
    let Some(gpu) = gpu("n57") else {
        return;
    };
    let (mut fx, handle, timeline) = fx_synced(&gpu);
    let plane = file(480 * 300 * 4);
    let _buffer = commit_synced(&mut fx, &timeline, &plane);
    for _ in 0..10 {
        fx.step();
    }
    assert!(!fx.broken);
    assert!(gpu_sent(&fx).is_empty(), "nothing before the point");
    gpu.syncobj_timeline_signal(&[handle], &[1])
        .expect("signal");
    fx.expect(|m| root_buffer(m).is_some().then_some(()));
    assert_eq!(gpu.reached(handle), 1, "the release point waits");
}

#[test]
fn n58_live_giving_a_buffer_back_signals_its_release_point() {
    let Some(gpu) = gpu("n58") else {
        return;
    };
    let (mut fx, handle, timeline) = fx_synced(&gpu);
    let plane = file(480 * 300 * 4);
    let buffer = commit_synced(&mut fx, &timeline, &plane);
    gpu.syncobj_timeline_signal(&[handle], &[1])
        .expect("signal");
    fx.expect(|m| root_buffer(m).is_some().then_some(()));
    let (id, upto) = commits(&fx)[0];
    for _ in 0..5 {
        fx.step();
    }
    assert_eq!(gpu.reached(handle), 1, "not before Live says");
    assert!(fx.client.released.is_empty());
    fx.server.send(ToFloor::Release { id, upto });
    let buffer = wayland_client::Proxy::id(&buffer);
    fx.until(|c| c.released.contains(&buffer));
    assert!(gpu.reached(handle) >= 2, "the release point is signalled");
}

#[test]
fn n59_explicit_sync_with_a_shared_memory_buffer_or_without_points_is_an_error() {
    let Some(gpu) = gpu("n59") else {
        return;
    };
    let syncobj = "wp_linux_drm_syncobj_surface_v1".to_owned();
    // Points with a shared-memory buffer: unsupported_buffer.
    let (mut fx, _, timeline) = fx_synced(&gpu);
    let f = file(64 * 64 * 4);
    let qh = fx.queue.handle();
    let buffer = fx.client.raw_buffer(&qh, &f, 64 * 64 * 4, 64, 64, 256);
    fx.client.set_sync_points(&timeline, 1, 2);
    fx.client.attach(&buffer, 64, 64);
    assert_eq!(protocol_error(&mut fx), (2, syncobj.clone()));
    fx.expect(|m| matches!(m, FromFloor::Disconnected(_)).then_some(()));
    // A DMA-BUF without points: no_acquire_point, and nothing sent.
    let (mut fx, _, _) = fx_synced(&gpu);
    let plane = file(480 * 300 * 4);
    let qh = fx.queue.handle();
    let _ = fx
        .client
        .attach_dmabuf(&qh, plane.as_fd(), 480, 300, 480 * 4, ARGB, LINEAR);
    assert_eq!(protocol_error(&mut fx), (4, syncobj));
    fx.expect(|m| matches!(m, FromFloor::Disconnected(_)).then_some(()));
    assert!(gpu_sent(&fx).is_empty());
}

#[test]
fn n60_a_client_with_64_commits_waiting_is_cut_off_at_the_65th() {
    let Some(gpu) = gpu("n60") else {
        return;
    };
    let (mut fx, _, timeline) = fx_synced(&gpu);
    let plane = file(480 * 300 * 4);
    let qh = fx.queue.handle();
    let buffer = fx
        .client
        .dmabuf_buffer(&qh, plane.as_fd(), 480, 300, 480 * 4, ARGB, LINEAR)
        .expect("dmabuf buffer");
    // Points never signalled: every commit waits.
    let commit = |fx: &mut Fx, n: u64| {
        fx.client.set_sync_points(&timeline, 2 * n + 1, 2 * n + 2);
        fx.client.attach(&buffer, 480, 300);
    };
    for n in 0..64 {
        commit(&mut fx, n);
    }
    for _ in 0..5 {
        fx.step();
    }
    assert!(!fx.broken, "64 may wait");
    // The 65th: the client is disconnected (no protocol error fits).
    commit(&mut fx, 64);
    fx.expect(|m| matches!(m, FromFloor::Disconnected(_)).then_some(()));
    fx.step();
    assert!(fx.broken, "the client saw its connection end");
    assert!(gpu_sent(&fx).is_empty());
}

#[test]
fn n61_a_waiting_commit_of_a_destroyed_surface_has_its_release_point_signalled() {
    let Some(gpu) = gpu("n61") else {
        return;
    };
    let (mut fx, handle, timeline) = fx_synced(&gpu);
    let qh = fx.queue.handle();
    let surface = fx.client.create_surface(&qh);
    let manager = fx.client.syncobj.clone().expect("explicit sync");
    let synced = manager.get_surface(&surface, &qh, ());
    let plane = file(480 * 300 * 4);
    let buffer = fx
        .client
        .dmabuf_buffer(&qh, plane.as_fd(), 480, 300, 480 * 4, ARGB, LINEAR)
        .expect("dmabuf buffer");
    synced.set_acquire_point(&timeline, 0, 1);
    synced.set_release_point(&timeline, 0, 2);
    surface.attach(Some(&buffer), 0, 0);
    surface.commit();
    for _ in 0..5 {
        fx.step();
    }
    assert_eq!(gpu.reached(handle), 0, "it waits");
    surface.destroy();
    let deadline = Instant::now() + Duration::from_secs(5);
    while gpu.reached(handle) < 2 {
        assert!(Instant::now() < deadline, "the release point never came");
        fx.step();
    }
    assert!(!fx.broken);
}

#[test]
fn n62_live_gives_back_one_commit_of_a_buffer_at_a_time() {
    let Some(gpu) = gpu("n62") else {
        return;
    };
    let (mut fx, acquire, timeline) = fx_synced(&gpu);
    // Release points on a timeline of their own.
    let (release, fd) = gpu.timeline();
    let qh = fx.queue.handle();
    let releases = fx
        .client
        .import_timeline(&qh, fd.as_fd())
        .expect("timeline");
    let plane = file(480 * 300 * 4);
    let buffer = fx
        .client
        .dmabuf_buffer(&qh, plane.as_fd(), 480, 300, 480 * 4, ARGB, LINEAR)
        .expect("dmabuf buffer");
    for n in 1..=2 {
        fx.client.set_points((&timeline, n), (&releases, n));
        fx.client.attach(&buffer, 480, 300);
        gpu.syncobj_timeline_signal(&[acquire], &[n])
            .expect("signal");
        while commits(&fx).len() < usize::try_from(n).expect("small") {
            fx.step();
        }
    }
    let sent = commits(&fx);
    let id = sent[0].0;
    assert_eq!(sent, [(id, 1), (id, 2)]);
    // Live is done with the first commit only.
    fx.server.send(ToFloor::Release { id, upto: 1 });
    let deadline = Instant::now() + Duration::from_secs(5);
    while gpu.reached(release) < 1 {
        assert!(Instant::now() < deadline, "the first point never came");
        fx.step();
    }
    for _ in 0..5 {
        fx.step();
    }
    assert_eq!(gpu.reached(release), 1, "the second waits");
    assert!(fx.client.released.is_empty(), "the second holds the buffer");
    fx.server.send(ToFloor::Release { id, upto: 2 });
    let buffer = wayland_client::Proxy::id(&buffer);
    fx.until(|c| c.released.contains(&buffer));
    assert_eq!(gpu.reached(release), 2);
}

#[test]
fn n63_a_buffer_live_gave_back_is_not_sent_again() {
    let mut fx = fx_offering(vec![(ARGB, LINEAR)]);
    let window = fx.opened();
    let f = file(480 * 300 * 4);
    let qh = fx.queue.handle();
    let buffer = fx
        .client
        .attach_dmabuf(&qh, f.as_fd(), 480, 300, 480 * 4, ARGB, LINEAR)
        .expect("dmabuf buffer");
    fx.expect(|m| root_buffer(m).is_some().then_some(()));
    let (id, upto) = commits(&fx)[0];
    // Live made its device again: it gave back what it showed and asks.
    fx.server.send(ToFloor::Release { id, upto });
    fx.server.send(ToFloor::Resend {
        window,
        has: Vec::new(),
    });
    let released = wayland_client::Proxy::id(&buffer);
    fx.until(|c| c.released.contains(&released));
    for _ in 0..10 {
        fx.step();
    }
    assert_eq!(commits(&fx).len(), 1, "the client may be drawing into it");
    // Its next commit goes.
    fx.client.attach(&buffer, 480, 300);
    while commits(&fx).len() < 2 {
        fx.step();
    }
    assert_eq!(commits(&fx)[1], (id, 2));
}

#[test]
fn n64_a_held_release_point_still_comes_after_the_render_node_is_opened_again() {
    let Some(gpu) = gpu("n64") else {
        return;
    };
    let (mut fx, handle, timeline) = fx_synced(&gpu);
    let plane = file(480 * 300 * 4);
    let buffer = commit_synced(&mut fx, &timeline, &plane);
    // Points stay set when their timeline object goes: Smithay then no
    // longer knows the timeline, and it stays on the file it came on.
    timeline.destroy();
    gpu.syncobj_timeline_signal(&[handle], &[1])
        .expect("signal");
    fx.expect(|m| root_buffer(m).is_some().then_some(()));
    let (id, upto) = commits(&fx)[0];
    reopen_render_node(&mut fx, &gpu);
    assert_eq!(gpu.reached(handle), 1);
    fx.server.send(ToFloor::Release { id, upto });
    let buffer = wayland_client::Proxy::id(&buffer);
    fx.until(|c| c.released.contains(&buffer));
    assert!(gpu.reached(handle) >= 2, "the release point is signalled");
}

/// Another client imports a timeline and goes, so the server opens the
/// render node again (within a second).
fn reopen_render_node(fx: &mut Fx, gpu: &Gpu) {
    let (mut other, mut queue) = client_of(&fx.server, ClientConfig::default());
    let qh = queue.handle();
    let (_, fd) = gpu.timeline();
    let _ = other.import_timeline(&qh, fd.as_fd()).expect("timeline");
    queue.roundtrip(&mut other).expect("roundtrip");
    drop((other, queue));
    let deadline = Instant::now() + Duration::from_millis(1500);
    while Instant::now() < deadline {
        fx.step();
    }
}

/// N189: as N64, for a commit Live was not sent yet, its buffer held as
/// often as it may be by commits made before explicit sync.
#[test]
fn n189_the_release_point_of_a_commit_not_sent_yet_survives_a_reopening() {
    const MAX_HELD: u64 = 16;
    let Some(gpu) = gpu("n189") else {
        return;
    };
    let mut fx = fx_offering(vec![(ARGB, LINEAR)]);
    fx.opened();
    let qh = fx.queue.handle();
    let plane = file(480 * 300 * 4);
    let buffer = fx
        .client
        .dmabuf_buffer(&qh, plane.as_fd(), 480, 300, 480 * 4, ARGB, LINEAR)
        .expect("dmabuf buffer");
    for n in 1..=MAX_HELD {
        fx.client.attach(&buffer, 480, 300);
        fx.expect(|m| root_buffer(m).filter(|(_, b)| b.commit == n).map(|_| ()));
    }
    let id = commits(&fx)[0].0;
    assert!(fx.client.explicit_sync(&qh), "explicit sync offered");
    let (handle, fd) = gpu.timeline();
    let timeline = fx
        .client
        .import_timeline(&qh, fd.as_fd())
        .expect("timeline");
    gpu.syncobj_timeline_signal(&[handle], &[1])
        .expect("signal");
    fx.client.set_sync_points(&timeline, 1, 2);
    fx.client.attach(&buffer, 480, 300);
    timeline.destroy();
    reopen_render_node(&mut fx, &gpu);
    let sent = usize::try_from(MAX_HELD).expect("small");
    assert_eq!(commits(&fx).len(), sent, "the last commit waits");
    fx.server.send(ToFloor::Release { id, upto: MAX_HELD });
    let upto = MAX_HELD + 1;
    fx.expect(|m| root_buffer(m).filter(|(_, b)| b.commit == upto).map(|_| ()));
    assert_eq!(gpu.reached(handle), 1, "Live has it");
    fx.server.send(ToFloor::Release { id, upto });
    let buffer = wayland_client::Proxy::id(&buffer);
    fx.until(|c| c.released.contains(&buffer));
    assert!(gpu.reached(handle) >= 2, "the release point is signalled");
}

/// A synchronized subsurface of the window with explicit sync, and a commit
/// of it: a DMA-BUF whose acquire point (1 of `handle`'s timeline) has come
/// and whose release point is 2. Nothing is shown before the window commits.
fn commit_synced_child(
    fx: &mut Fx,
    gpu: &Gpu,
    handle: drm::control::syncobj::Handle,
    timeline: &Timeline,
) -> (WlSurface, WlBuffer) {
    let qh = fx.queue.handle();
    let child = fx
        .client
        .create_synchronized_subsurface(&qh, (0, 0))
        .expect("subsurface");
    let manager = fx.client.syncobj.clone().expect("explicit sync");
    let synced = manager.get_surface(&child, &qh, ());
    gpu.syncobj_timeline_signal(&[handle], &[1])
        .expect("signal");
    let plane = file(480 * 300 * 4);
    let buffer = fx
        .client
        .dmabuf_buffer(&qh, plane.as_fd(), 480, 300, 480 * 4, ARGB, LINEAR)
        .expect("dmabuf buffer");
    synced.set_acquire_point(timeline, 0, 1);
    synced.set_release_point(timeline, 0, 2);
    fx.client.attach_to(&child, &buffer, 480, 300);
    for _ in 0..5 {
        fx.step();
    }
    assert_eq!(gpu.reached(handle), 1, "the commit waits for its parent");
    (child, buffer)
}

/// N195 (A95): as N64, for a commit whose acquire point has come but which
/// still waits for its parent's commit when the render node is opened again.
#[test]
fn n195_the_release_point_of_a_commit_waiting_for_its_parent_survives_a_reopening() {
    let Some(gpu) = gpu("n195") else {
        return;
    };
    let (mut fx, handle, timeline) = fx_synced(&gpu);
    let window = fx.opened();
    let (_child, buffer) = commit_synced_child(&mut fx, &gpu, handle, &timeline);
    timeline.destroy();
    reopen_render_node(&mut fx, &gpu);
    fx.client.commit_surface_state();
    let frame = frame_with_buffer(&mut fx, window);
    assert_eq!(gpu.reached(handle), 1, "Live has it");
    fx.server.send(ToFloor::SurfaceFrameDone { window, frame });
    let buffer = wayland_client::Proxy::id(&buffer);
    fx.until(|c| c.released.contains(&buffer));
    assert!(gpu.reached(handle) >= 2, "the release point is signalled");
}

/// N196 (A95): as N61, for a commit that waits for its parent, not for its
/// acquire point: nothing shows it once its surface is gone.
#[test]
fn n196_a_commit_waiting_for_its_parent_gives_its_release_point_back_with_its_surface() {
    let Some(gpu) = gpu("n196") else {
        return;
    };
    let (mut fx, handle, timeline) = fx_synced(&gpu);
    let (child, _buffer) = commit_synced_child(&mut fx, &gpu, handle, &timeline);
    fx.client.destroy_subsurface(&child);
    let deadline = Instant::now() + Duration::from_secs(5);
    while gpu.reached(handle) < 2 {
        assert!(Instant::now() < deadline, "the release point never came");
        fx.step();
    }
    assert!(!fx.broken);
}

/// N203 (A95, A96): a commit Live holds while the render node is opened
/// again, which moves its timeline; then the client destroys the timeline, and
/// the node is opened once more.
#[test]
fn n203_a_release_point_survives_its_timeline_moving_and_then_going() {
    let Some(gpu) = gpu("n203") else {
        return;
    };
    let (mut fx, handle, timeline) = fx_synced(&gpu);
    let window = fx.log.iter().find_map(|m| match m {
        FromFloor::Opened { window, .. } => Some(*window),
        _ => None,
    });
    let window = window.expect("open");
    gpu.syncobj_timeline_signal(&[handle], &[1])
        .expect("signal");
    let plane = file(480 * 300 * 4);
    let buffer = commit_synced(&mut fx, &timeline, &plane);
    let frame = frame_with_buffer(&mut fx, window);
    reopen_render_node(&mut fx, &gpu);
    timeline.destroy();
    reopen_render_node(&mut fx, &gpu);
    assert_eq!(gpu.reached(handle), 1, "Live has it");
    fx.server.send(ToFloor::SurfaceFrameDone { window, frame });
    let buffer = wayland_client::Proxy::id(&buffer);
    fx.until(|c| c.released.contains(&buffer));
    assert!(gpu.reached(handle) >= 2, "the release point is signalled");
}

/// N204 (A95): a commit without points replaces one that has them before its
/// parent commits: the replaced one's release point is signalled then, not
/// when the newer buffer goes back.
#[test]
fn n204_a_replaced_commits_release_point_is_signalled_when_it_is_replaced() {
    let Some(gpu) = gpu("n204") else {
        return;
    };
    let (mut fx, handle, timeline) = fx_synced(&gpu);
    let qh = fx.queue.handle();
    let child = fx
        .client
        .create_synchronized_subsurface(&qh, (0, 0))
        .expect("subsurface");
    let manager = fx.client.syncobj.clone().expect("explicit sync");
    let synced = manager.get_surface(&child, &qh, ());
    gpu.syncobj_timeline_signal(&[handle], &[1])
        .expect("signal");
    let plane = file(480 * 300 * 4);
    let buffers = [0, 1].map(|_| {
        fx.client
            .dmabuf_buffer(&qh, plane.as_fd(), 480, 300, 480 * 4, ARGB, LINEAR)
            .expect("dmabuf buffer")
    });
    synced.set_acquire_point(&timeline, 0, 1);
    synced.set_release_point(&timeline, 0, 2);
    fx.client.attach_to(&child, &buffers[0], 480, 300);
    synced.destroy();
    fx.client.attach_to(&child, &buffers[1], 480, 300);
    for _ in 0..5 {
        fx.step();
    }
    assert_eq!(gpu.reached(handle), 1, "the parent did not commit");
    fx.client.commit_surface_state();
    let deadline = Instant::now() + Duration::from_secs(5);
    while gpu.reached(handle) < 2 {
        assert!(Instant::now() < deadline, "the release point never came");
        fx.step();
    }
    let newer = wayland_client::Proxy::id(&buffers[1]);
    assert!(!fx.client.released.contains(&newer), "the newer one shows");
}

/// N191 (A77): as N64, for a commit that waits for room in the DMA-BUF
/// budget and shows after the reopening.
#[test]
fn n191_the_release_point_of_a_commit_waiting_for_room_survives_a_reopening() {
    const BYTES: u64 = 480 * 300 * 4;
    let Some(gpu) = gpu("n191") else {
        return;
    };
    let mut fx = fx_offering(vec![(ARGB, LINEAR)]);
    fx.opened();
    // An app's share is now one buffer.
    fx.server
        .send(dmabuf(vec![(ARGB, LINEAR)], Some(4 * BYTES)));
    let qh = fx.queue.handle();
    let plane = file(BYTES);
    let first = fx
        .client
        .attach_dmabuf(&qh, plane.as_fd(), 480, 300, 480 * 4, ARGB, LINEAR)
        .expect("dmabuf buffer");
    fx.expect(|m| root_buffer(m).map(|_| ()));
    assert!(fx.client.explicit_sync(&qh), "explicit sync offered");
    let (handle, fd) = gpu.timeline();
    let timeline = fx
        .client
        .import_timeline(&qh, fd.as_fd())
        .expect("timeline");
    gpu.syncobj_timeline_signal(&[handle], &[1])
        .expect("signal");
    let plane = file(BYTES);
    let buffer = commit_synced(&mut fx, &timeline, &plane);
    timeline.destroy();
    reopen_render_node(&mut fx, &gpu);
    assert_eq!(commits(&fx).len(), 1, "the second waits for room");
    first.destroy();
    let (id, upto) = loop {
        fx.step();
        if let [_, second] = commits(&fx)[..] {
            break second;
        }
    };
    assert_eq!(gpu.reached(handle), 1, "Live has it");
    fx.server.send(ToFloor::Release { id, upto });
    let buffer = wayland_client::Proxy::id(&buffer);
    fx.until(|c| c.released.contains(&buffer));
    assert!(gpu.reached(handle) >= 2, "the release point is signalled");
}

/// The next frame of `window` that carries a GPU buffer; frames before it
/// (a root repainted, a picture) are given back. A frame with a buffer
/// other than the next one fails here, through the caller's assertion.
fn frame_with_buffer(fx: &mut Fx, window: WindowId) -> SurfaceFrame {
    for _ in 0..8 {
        let frame = fx.take_frame(window);
        if frame
            .parts
            .iter()
            .any(|p| matches!(p.content, SurfaceContent::Buffer(_)))
        {
            return frame;
        }
        fx.server.send(ToFloor::SurfaceFrameDone { window, frame });
    }
    panic!("no frame of {window:?} carried a GPU buffer");
}

/// A window of shared memory with its menu open, every frame given back and
/// none asked for.
fn fx_with_menu() -> (Fx, WindowId, (WlSurface, WindowId)) {
    let mut fx = fx_offering(vec![(ARGB, LINEAR)]);
    let window = fx.opened();
    fx.until(|client| client.configured);
    let qh = fx.queue.handle();
    let surface = fx
        .client
        .create_popup(&qh, (80, 40), (30, 20))
        .expect("xdg popup");
    let menu = fx.popup_at((30, 20));
    let frame = fx.take_frame(menu);
    fx.server.send(ToFloor::SurfaceFrameDone {
        window: menu,
        frame,
    });
    for frame in frames_sent(&mut fx, window) {
        fx.server.send(ToFloor::SurfaceFrameDone { window, frame });
    }
    let more = frames_sent(&mut fx, window).len() + frames_sent(&mut fx, menu).len();
    assert_eq!(more, 0, "not idle");
    (fx, window, (surface, menu))
}

/// Every frame `window` was sent for what its client did so far.
fn frames_sent(fx: &mut Fx, window: WindowId) -> Vec<SurfaceFrame> {
    settle(fx);
    let mut frames = Vec::new();
    while fx.log.iter().any(|m| unshown_frame(&fx.shown, m, window)) {
        frames.push(fx.take_frame(window));
    }
    frames
}

/// The one frame `window` was sent, its parts as `kinds` says, given back.
fn one_frame(fx: &mut Fx, window: WindowId, kinds: &str) {
    let mut frames = frames_sent(fx, window);
    let sent: Vec<String> = frames.iter().map(content_kinds).collect();
    assert_eq!(sent, [kinds]);
    let frame = frames.remove(0);
    fx.server.send(ToFloor::SurfaceFrameDone { window, frame });
}

/// N156 (A69): a window with a menu open goes over to GPU buffers: each
/// commit is sent in a frame of its own, whether or not it asks for a
/// callback, with nothing else there to schedule one.
#[test]
fn n156_a_gpu_commit_under_an_open_menu_is_sent_once() {
    let (mut fx, window, _menu) = fx_with_menu();
    let qh = fx.queue.handle();
    for asks in [false, true, false] {
        let plane = file(480 * 300 * 4);
        let (fd, client) = (plane.as_fd(), &mut fx.client);
        if asks {
            client.attach_dmabuf_with_frame(&qh, fd, 480, 300, 480 * 4, ARGB, LINEAR)
        } else {
            client.attach_dmabuf(&qh, fd, 480, 300, 480 * 4, ARGB, LINEAR)
        }
        .expect("dmabuf buffer");
        one_frame(&mut fx, window, "B");
    }
}

/// N156: the menu's own GPU commit, its window idle.
#[test]
fn n156_a_menus_gpu_commit_over_an_idle_window_is_sent_once() {
    let (mut fx, window, (surface, menu)) = fx_with_menu();
    let qh = fx.queue.handle();
    let plane = file(80 * 40 * 4);
    fx.client
        .attach_dmabuf_to(&qh, &surface, plane.as_fd(), 80, 40, 80 * 4, ARGB, LINEAR)
        .expect("dmabuf buffer");
    one_frame(&mut fx, menu, "B");
    assert!(frames_sent(&mut fx, window).is_empty(), "its window's too");
}

/// N156: the window's picture is out and a shared-memory buffer waits for it
/// when the GPU buffer comes. The GPU buffer is sent at once, and the
/// picture's return sends nothing.
#[test]
fn n156_a_gpu_commit_under_an_open_menu_replaces_a_buffer_that_waited() {
    let (mut fx, window, _menu) = fx_with_menu();
    let qh = fx.queue.handle();
    fx.client.paint(&qh, (0, 0, 480, 300), |_, _| 50);
    let mut out = frames_sent(&mut fx, window);
    assert_eq!(out.iter().map(content_kinds).collect::<Vec<_>>(), ["P"]);
    fx.client.paint(&qh, (0, 0, 480, 300), |_, _| 60);
    assert!(frames_sent(&mut fx, window).is_empty(), "it waits");
    let plane = file(480 * 300 * 4);
    fx.client
        .attach_dmabuf(&qh, plane.as_fd(), 480, 300, 480 * 4, ARGB, LINEAR)
        .expect("dmabuf buffer");
    one_frame(&mut fx, window, "B");
    let frame = out.remove(0);
    fx.server.send(ToFloor::SurfaceFrameDone { window, frame });
    assert!(
        frames_sent(&mut fx, window).is_empty(),
        "sent on the return"
    );
}

/// A client that sends `bad` is cut off, and the server takes the next.
fn cut_off(bad: impl FnOnce(&mut Fx)) {
    let mut fx = fx();
    let window = fx.opened();
    // Live showed the first picture: the next commit is read at once.
    fx.show(window, 1);
    bad(&mut fx);
    fx.expect(|m| matches!(m, FromFloor::Disconnected(_)).then_some(()));
    assert!(fx.broken, "the client saw its connection end");
    // The server lives on.
    let (mut client, mut queue) = client_of(&fx.server, ClientConfig::default());
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut opened = 0;
    while opened < 2 && Instant::now() < deadline {
        queue.roundtrip(&mut client).expect("roundtrip");
        while let Ok(m) = fx.rx.try_recv() {
            fx.log.push(m);
        }
        opened = fx
            .log
            .iter()
            .filter(|m| matches!(m, FromFloor::Opened { .. }))
            .count();
    }
    assert_eq!(opened, 2, "a second client still opens");
}

#[test]
fn n07_a_wrong_stride_cuts_the_client_off() {
    cut_off(|fx| {
        let f = file(4000);
        let qh = fx.queue.handle();
        let buffer = fx.client.raw_buffer(&qh, &f, 4000, 10, 10, 39);
        fx.client.attach(&buffer, 10, 10);
    });
}

#[test]
fn n08_a_buffer_too_big_cuts_the_client_off() {
    cut_off(|fx| {
        let w = MAX_SIDE + 1;
        let len = w * 4;
        let f = file(u64::try_from(len).expect("positive"));
        let qh = fx.queue.handle();
        let buffer = fx.client.raw_buffer(&qh, &f, len, w, 1, len);
        fx.client.attach(&buffer, w, 1);
    });
}

#[test]
fn n09_a_pool_beyond_its_file_cuts_the_client_off() {
    cut_off(|fx| {
        let f = file(100);
        let qh = fx.queue.handle();
        let buffer = fx.client.raw_buffer(&qh, &f, 400, 10, 10, 40);
        fx.client.attach(&buffer, 10, 10);
    });
}

#[test]
fn n10_a_file_shrunk_under_its_buffer_cuts_the_client_off() {
    cut_off(|fx| {
        let f = file(1600);
        let qh = fx.queue.handle();
        let buffer = fx.client.raw_buffer(&qh, &f, 1600, 20, 20, 80);
        fx.step();
        assert!(!fx.broken, "the buffer was fine when made");
        f.set_len(0).expect("shrink");
        fx.client.attach(&buffer, 20, 20);
    });
}

#[test]
fn n11_keyboard_focus_and_keys_reach_the_focused_window() {
    let mut fx = fx();
    let window = fx.opened();
    fx.until(TestClient::has_seat);
    fx.server.send(ToFloor::KeyboardFocus {
        window,
        focused: true,
    });
    fx.until(|c| c.keyboard_focus);
    // A (evdev 30) with Shift.
    let shift = Mods {
        shift: true,
        ..Mods::default()
    };
    fx.server.send(ToFloor::Key {
        code: 30,
        pressed: true,
        mods: shift,
    });
    fx.until(|c| c.keys.contains(&(30, true)));
    assert_ne!(fx.client.mods_depressed, 0, "Shift is held");
    fx.server.send(ToFloor::Key {
        code: 30,
        pressed: false,
        mods: Mods::default(),
    });
    fx.until(|c| c.keys.contains(&(30, false)));
    // The release of a key whose press went elsewhere is dropped.
    fx.server.send(ToFloor::Key {
        code: 16,
        pressed: false,
        mods: Mods::default(),
    });
    fx.step();
    fx.step();
    assert!(!fx.client.keys.iter().any(|&(k, _)| k == 16));
    // Another window took the focus: this one loses the keyboard.
    fx.server.send(ToFloor::KeyboardFocus {
        window,
        focused: false,
    });
    fx.until(|c| !c.keyboard_focus);
    // Losing it again when it has none changes nothing.
    fx.server.send(ToFloor::KeyboardFocus {
        window: WindowId(999),
        focused: true,
    });
    fx.step();
    assert!(!fx.client.keyboard_focus);
}

#[test]
fn n15_a_key_comes_with_the_modifiers_held_before_it() {
    let mut fx = fx();
    let window = fx.opened();
    fx.until(TestClient::has_seat);
    fx.server.send(ToFloor::KeyboardFocus {
        window,
        focused: true,
    });
    fx.until(|c| c.keyboard_focus);
    let ctrl = Mods {
        ctrl: true,
        ..Mods::default()
    };
    let none = Mods::default();
    let key = |fx: &mut Fx, code, pressed, mods| {
        fx.server.send(ToFloor::Key {
            code,
            pressed,
            mods,
        });
        fx.until(|c| c.keys.last() == Some(&(code, pressed)));
        *fx.client.key_mods.last().expect("a key")
    };
    // Ctrl (evdev 29) then B (48), as a host reports them: a modifier
    // key's own event carries the modifiers from before it.
    key(&mut fx, 29, true, none);
    assert_ne!(key(&mut fx, 48, true, ctrl), 0, "B is read with Ctrl");
    key(&mut fx, 48, false, ctrl);
    key(&mut fx, 29, false, ctrl);
    assert_eq!(key(&mut fx, 46, true, none), 0, "C is read without Ctrl");
    key(&mut fx, 46, false, none);
    // Ctrl went down where the client could not hear it: B still is read
    // with it, and C after it is let go is read without.
    assert_ne!(key(&mut fx, 48, true, ctrl), 0, "B is read with Ctrl");
    key(&mut fx, 48, false, ctrl);
    assert_eq!(key(&mut fx, 46, true, none), 0, "C is read without Ctrl");
}

#[test]
fn n16_a_click_comes_with_the_modifiers_sent_before_it() {
    let mut fx = fx();
    let window = fx.opened();
    fx.until(TestClient::has_seat);
    fx.server.send(ToFloor::KeyboardFocus {
        window,
        focused: true,
    });
    fx.until(|c| c.keyboard_focus);
    fx.server.send(ToFloor::PointerMotion {
        window,
        x: 10.0,
        y: 10.0,
        relative: None,
    });
    fx.until(|c| c.pointer_focus);
    // Ctrl held with no key the client heard (pressed while Live's window
    // was not focused): the click is read with it.
    let ctrl = Mods {
        ctrl: true,
        ..Mods::default()
    };
    for (mods, pressed) in [(ctrl, true), (Mods::default(), false)] {
        fx.server.send(ToFloor::Modifiers(mods));
        fx.server.send(ToFloor::PointerButton {
            button: 0x110,
            pressed,
        });
        fx.until(|c| c.buttons.last() == Some(&(0x110, pressed)));
    }
    let held: Vec<bool> = fx.client.button_mods.iter().map(|&m| m != 0).collect();
    assert_eq!(
        held,
        [true, false],
        "Ctrl with the press, none with the release"
    );
}

#[test]
fn n12_the_pointer_reaches_the_window_under_it() {
    let mut fx = fx();
    let window = fx.opened();
    fx.until(TestClient::has_seat);
    fx.server.send(ToFloor::PointerMotion {
        window,
        x: 10.0,
        y: 20.0,
        relative: None,
    });
    fx.until(|c| c.pointer_focus);
    assert_eq!(fx.client.pointer_at, (10.0, 20.0));
    fx.server.send(ToFloor::PointerButton {
        button: 0x110,
        pressed: true,
    });
    fx.server.send(ToFloor::PointerButton {
        button: 0x110,
        pressed: false,
    });
    fx.until(|c| c.buttons == [(0x110, true), (0x110, false)]);
    fx.server.send(ToFloor::PointerAxis {
        x: 0.0,
        y: 15.0,
        steps: Some((0, 120)),
    });
    fx.until(|c| c.scrolled > 0.0);
    fx.server.send(ToFloor::PointerLeave);
    fx.until(|c| !c.pointer_focus);
}

/// N157 (A47): Live says where the pointer is with every click and turn of
/// the wheel. A client hears a motion only when the pointer moved on its
/// surface or what is under it changed: an app on XWayland (Chromium, so
/// Spotify) starts its scrolling over at each motion, and lost every click
/// of the wheel.
#[test]
fn n157_a_pointer_that_did_not_move_sends_no_motion() {
    let mut fx = fx();
    let window = fx.opened();
    fx.until(TestClient::has_seat);
    let at = |x, y| ToFloor::PointerMotion {
        window,
        x,
        y,
        relative: None,
    };
    let wheel = || ToFloor::PointerAxis {
        x: 0.0,
        y: 15.0,
        steps: Some((0, 120)),
    };
    fx.server.send(at(35.0, 25.0));
    fx.until(|c| c.pointer_focus);
    let entered = fx.client.motions;
    for _ in 0..3 {
        fx.server.send(at(35.0, 25.0));
        fx.server.send(wheel());
    }
    fx.until(|c| c.scrolled >= 45.0);
    assert_eq!(fx.client.motions, entered, "the pointer stood still");

    // A real move is still heard, before the wheel that follows it.
    fx.server.send(at(36.0, 25.0));
    fx.server.send(wheel());
    fx.until(|c| c.scrolled >= 60.0);
    assert_eq!(fx.client.motions, entered + 1);
    assert_eq!(fx.client.pointer_at, (36.0, 25.0));

    // After a leave, the same place is an enter again.
    fx.server.send(ToFloor::PointerLeave);
    fx.until(|c| !c.pointer_focus);
    fx.server.send(at(36.0, 25.0));
    fx.until(|c| c.pointer_focus);

    // A menu that opened under the still pointer takes the next turn.
    button_at(&fx, window, (36.0, 25.0), 0x110, true);
    fx.until(|c| c.buttons == [(0x110, true)]);
    let (qh, serial) = (fx.queue.handle(), fx.client.pointer_serial);
    button_at(&fx, window, (36.0, 25.0), 0x110, false);
    fx.until(|c| c.buttons.len() == 2);
    let popup = fx
        .client
        .create_grabbing_popup(&qh, (80, 40), (30, 20), serial)
        .expect("xdg popup");
    fx.until(|c| c.popup_configured);
    fx.step();
    let menu = fx.popup_at((30, 20));
    fx.point(menu, (6.0, 5.0));
    fx.server.send(wheel());
    fx.until(|c| c.scrolled >= 75.0);
    assert_eq!(fx.client.pointer_surface, Some(popup.id()));
    assert!(!fx.client.popup_done, "the menu is open");
    assert_eq!(fx.client.pointer_at, (6.0, 5.0));
}

/// N158 (A47): a move of the mouse is one pointer frame, its new place and
/// its relative motion together: in two frames XWayland uses two X11
/// devices for it, and Chromium loses the click of the wheel that follows.
#[test]
fn n158_a_move_of_the_mouse_is_one_pointer_frame() {
    let (mut fx, window) = constrained(true);
    let moved = |x, dx| ToFloor::PointerMotion {
        window,
        x,
        y: 20.0,
        relative: Some(RelativeMove {
            dx,
            dy: 0.0,
            unaccelerated: None,
        }),
    };
    let (frames, motions) = (fx.client.pointer_frames, fx.client.motions);
    fx.server.send(moved(12.0, 2.0));
    fx.until(|c| c.pointer_frames > frames);
    assert_eq!(fx.client.pointer_at, (12.0, 20.0));
    assert_eq!(fx.client.relative_moves, [(2.0, 0.0, 2.0, 0.0)]);

    // Against the screen's edge the mouse moves and the pointer does not.
    fx.server.send(moved(12.0, 5.0));
    fx.until(|c| c.pointer_frames > frames + 1);
    assert_eq!(fx.client.relative_moves.len(), 2);
    assert_eq!(fx.client.motions, motions + 1);
    for _ in 0..3 {
        fx.step();
    }
    assert_eq!(fx.client.pointer_frames, frames + 2);
}

#[test]
fn n13_the_server_stops_when_dropped() {
    let (server, rx) = server();
    drop(server);
    let stopped = rx
        .recv_timeout(Duration::from_secs(5))
        .expect("a last message");
    assert!(matches!(stopped, FromFloor::Stopped(_)), "{stopped:?}");
}

/// Text as apps put it on the clipboard.
const TEXT: &str = "text/plain;charset=utf-8";

/// A second client of the fixture's server.
struct Other {
    client: TestClient,
    queue: EventQueue<TestClient>,
}

impl Fx {
    /// Another client, with its window open.
    fn other(&mut self) -> (Other, WindowId) {
        let first = self.opened();
        let (client, queue) = client_of(&self.server, ClientConfig::default());
        let mut other = Other { client, queue };
        let window = loop {
            let found = self.log.iter().find_map(|m| match m {
                FromFloor::Opened { window, .. } if *window != first => Some(*window),
                _ => None,
            });
            if let Some(w) = found {
                break w;
            }
            self.both(&mut other);
        };
        (other, window)
    }

    /// Let both clients and the server talk once.
    fn both(&mut self, other: &mut Other) {
        other
            .queue
            .roundtrip(&mut other.client)
            .expect("the other client");
        self.step();
    }

    /// Talk until `done` holds of the other client, or five seconds pass.
    fn until_other(&mut self, other: &mut Other, mut done: impl FnMut(&TestClient) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !done(&other.client) && Instant::now() < deadline {
            self.both(other);
        }
        assert!(done(&other.client), "the other client never got there");
    }

    fn focus(&self, window: WindowId, focused: bool) {
        self.server.send(ToFloor::KeyboardFocus { window, focused });
    }
}

/// Live's messages for a turn of the wheel at a place: the place goes
/// first, as with every input.
fn turn_at(fx: &Fx, window: WindowId, (x, y): (f64, f64)) {
    fx.server.send(ToFloor::PointerMotion {
        window,
        x,
        y,
        relative: None,
    });
    fx.server.send(ToFloor::PointerAxis {
        x: 0.0,
        y: 15.0,
        steps: Some((0, 120)),
    });
}

/// `button` at a place, pressed or let go.
fn button_at(fx: &Fx, window: WindowId, (x, y): (f64, f64), button: u32, pressed: bool) {
    fx.server.send(ToFloor::PointerMotion {
        window,
        x,
        y,
        relative: None,
    });
    fx.server.send(ToFloor::PointerButton { button, pressed });
}

/// N157: the same with clicks. Live says the place before each press and
/// each release, so the wheel after an ordinary click, or while a button is
/// held, needs the pointer to have stood still for the client too.
#[test]
fn n157_a_click_on_a_still_pointer_sends_no_motion() {
    let mut fx = fx();
    let window = fx.opened();
    fx.until(TestClient::has_pointer);
    let at = (35.0, 25.0);
    turn_at(&fx, window, at);
    fx.until(|c| c.scrolled >= 15.0);
    let motions = fx.client.motions;

    button_at(&fx, window, at, 0x110, true);
    turn_at(&fx, window, at);
    fx.until(|c| c.scrolled >= 30.0);
    assert_eq!(fx.client.motions, motions, "with the button held");

    button_at(&fx, window, at, 0x110, false);
    turn_at(&fx, window, at);
    fx.until(|c| c.scrolled >= 45.0);
    assert_eq!(fx.client.buttons, [(0x110, true), (0x110, false)]);
    assert_eq!(fx.client.motions, motions, "after the click");
}

/// N157: the pointer leaves with a button held, which the client hears as a
/// move out of the window, and comes back to the old place before or after
/// the button is let go. The client is told, so the next click lands where
/// the pointer is.
#[test]
fn n157_a_place_left_with_a_button_held_is_told_again() {
    for back_before_the_release in [true, false] {
        let mut fx = fx();
        let window = fx.opened();
        fx.until(TestClient::has_pointer);
        let at = (35.0, 25.0);
        button_at(&fx, window, at, 0x110, true);
        fx.until(|c| c.buttons == [(0x110, true)]);
        fx.server.send(ToFloor::PointerLeave);
        fx.until(|c| c.pointer_at != at);
        if back_before_the_release {
            button_at(&fx, window, at, 0x110, false);
        } else {
            fx.server.send(ToFloor::PointerButton {
                button: 0x110,
                pressed: false,
            });
        }
        button_at(&fx, window, at, 0x110, true);
        fx.until(|c| c.buttons.len() == 3);
        assert_eq!(
            fx.client.pointer_at, at,
            "back before the release: {back_before_the_release}"
        );
    }
}

/// The fixture's client has a menu open that holds the grab, and the
/// pointer moved from it to a second client's window, which the grab keeps
/// from hearing it. The second client, its window and that place.
fn away_from_a_grabbing_menu() -> (Fx, Other, WindowId, (f64, f64)) {
    let mut fx = fx();
    let (mut other, second) = fx.other();
    let first = fx.opened();
    fx.until(TestClient::has_pointer);
    fx.until_other(&mut other, TestClient::has_pointer);
    button_at(&fx, first, (10.0, 10.0), 0x110, true);
    fx.until(|c| c.buttons == [(0x110, true)]);
    let (qh, serial) = (fx.queue.handle(), fx.client.pointer_serial);
    button_at(&fx, first, (10.0, 10.0), 0x110, false);
    fx.until(|c| c.buttons.len() == 2);
    fx.client
        .create_grabbing_popup(&qh, (80, 40), (30, 20), serial)
        .expect("xdg popup");
    fx.until(|c| c.popup_configured);
    fx.step();
    let at = (40.0, 50.0);
    fx.server.send(ToFloor::PointerMotion {
        window: second,
        x: at.0,
        y: at.1,
        relative: None,
    });
    fx.until(|c| !c.pointer_focus);
    fx.both(&mut other);
    assert!(!fx.client.popup_done, "the menu is still open");
    assert!(!other.client.pointer_focus, "the grab holds the pointer");
    (fx, other, second, at)
}

/// N159 (A47): a menu's client closes it by itself (Escape), the pointer
/// resting over another client. The next turn of the wheel there goes to
/// that client, though the pointer did not move since, or left and came
/// back to the same place.
#[test]
fn n159_after_a_menu_closed_itself_the_wheel_goes_to_the_window_under_it() {
    for left in [false, true] {
        let (mut fx, mut other, second, at) = away_from_a_grabbing_menu();
        if left {
            fx.server.send(ToFloor::PointerLeave);
        }
        fx.client.destroy_popup();
        for _ in 0..3 {
            fx.step();
        }
        turn_at(&fx, second, at);
        fx.until_other(&mut other, |c| c.scrolled > 0.0);
    }
}

/// N159: the same with a right click: it is the second client's press, so
/// the menu it opens with it may take the grab and stays open.
#[test]
fn n159_after_a_menu_closed_itself_a_right_click_opens_the_next_one() {
    let (mut fx, mut other, second, at) = away_from_a_grabbing_menu();
    fx.client.destroy_popup();
    for _ in 0..3 {
        fx.step();
    }
    button_at(&fx, second, at, 0x111, true);
    fx.until_other(&mut other, |c| c.buttons == [(0x111, true)]);
    let (qh, serial) = (other.queue.handle(), other.client.pointer_serial);
    button_at(&fx, second, at, 0x111, false);
    fx.until_other(&mut other, |c| c.buttons.len() == 2);
    other
        .client
        .create_grabbing_popup(&qh, (80, 40), (30, 20), serial)
        .expect("xdg popup");
    fx.until_other(&mut other, |c| c.popup_configured);
    for _ in 0..3 {
        fx.both(&mut other);
    }
    assert!(!other.client.popup_done, "the menu was dismissed");
}

/// N209 (A79): a menu is open and holds the grab; a right click in another
/// client's window closes it, and is that client's press: the menu it opens
/// with it may take the grab and stays open. So is the next one, back in the
/// first window.
#[test]
fn n209_a_press_that_closes_a_menu_opens_the_next_clients_menu() {
    let (mut fx, mut other, second, at) = away_from_a_grabbing_menu();
    button_at(&fx, second, at, 0x111, true);
    fx.until_other(&mut other, |c| c.buttons == [(0x111, true)]);
    fx.until(|c| c.popup_done);
    fx.client.destroy_popup();
    let (qh, serial) = (other.queue.handle(), other.client.pointer_serial);
    button_at(&fx, second, at, 0x111, false);
    fx.until_other(&mut other, |c| c.buttons.len() == 2);
    other
        .client
        .create_grabbing_popup(&qh, (80, 40), (30, 20), serial)
        .expect("xdg popup");
    fx.until_other(&mut other, |c| c.popup_configured);
    for _ in 0..3 {
        fx.both(&mut other);
    }
    assert!(!other.client.popup_done, "the menu was dismissed");

    let first = fx.opened();
    let pressed = fx.client.buttons.len() + 1;
    button_at(&fx, first, (10.0, 10.0), 0x111, true);
    fx.until(|c| c.buttons.len() == pressed);
    fx.until_other(&mut other, |c| c.popup_done);
    let (qh, serial) = (fx.queue.handle(), fx.client.pointer_serial);
    fx.client.popup_done = false;
    fx.client.popup_configured = false;
    fx.client
        .create_grabbing_popup(&qh, (80, 40), (30, 20), serial)
        .expect("xdg popup");
    fx.until(|c| c.popup_configured);
    for _ in 0..3 {
        fx.step();
    }
    assert!(!fx.client.popup_done, "the first window's was dismissed");
}

/// N210 (A79): the menu that press closes is the other client's only: a menu
/// without a grab of the window pressed stays, as its client decides.
#[test]
fn n210_a_press_under_a_grab_keeps_the_menus_of_the_window_it_is_in() {
    let (mut fx, mut other, second, at) = away_from_a_grabbing_menu();
    let qh = other.queue.handle();
    other
        .client
        .create_popup(&qh, (80, 40), (200, 150))
        .expect("xdg popup");
    fx.until_other(&mut other, |c| c.popup_configured);
    button_at(&fx, second, at, 0x110, true);
    fx.until_other(&mut other, |c| c.buttons == [(0x110, true)]);
    fx.until(|c| c.popup_done);
    for _ in 0..3 {
        fx.both(&mut other);
    }
    assert!(!other.client.popup_done, "its own menu was closed");
}

/// N159: the session goes to another console and back with the pointer
/// kept from the window under it, by a menu's grab or by a drag.
#[test]
fn n159_after_a_pause_under_a_grab_the_wheel_reaches_the_window() {
    let (mut fx, mut other, second, at) = away_from_a_grabbing_menu();
    fx.server.send(ToFloor::Pause);
    fx.server.send(ToFloor::Resume);
    turn_at(&fx, second, at);
    fx.until_other(&mut other, |c| c.scrolled > 0.0);
}

#[test]
fn n159_after_a_pause_during_a_drag_the_wheel_reaches_the_window() {
    let mut fx = fx();
    let window = fx.opened();
    fx.until(TestClient::has_pointer);
    let moved = |x| ToFloor::PointerMotion {
        window,
        x,
        y: 20.0,
        relative: None,
    };
    fx.server.send(moved(10.0));
    fx.server.send(ToFloor::PointerButton {
        button: 0x110,
        pressed: true,
    });
    fx.until(|c| c.buttons == [(0x110, true)]);
    let (qh, serial) = (fx.queue.handle(), fx.client.pointer_serial);
    assert!(fx.client.start_drag(&qh, serial, (2, 3)));
    fx.until(|c| !c.pointer_focus);
    fx.server.send(moved(12.0));
    fx.server.send(ToFloor::Pause);
    fx.server.send(ToFloor::Resume);
    turn_at(&fx, window, (12.0, 20.0));
    fx.until(|c| c.scrolled > 0.0);
}

/// N161 (A47): a menu that is not under the pointer is closed by its client
/// (Escape). Its grab ends with it, so a press on the same window, the
/// pointer not moved since, is an ordinary one, and can start a drag.
#[test]
fn n161_after_a_menu_closed_itself_a_press_on_the_still_pointer_can_start_a_drag() {
    let mut fx = fx();
    let window = fx.opened();
    fx.until(TestClient::has_pointer);
    let at = (10.0, 10.0);
    button_at(&fx, window, at, 0x111, true);
    fx.until(|c| c.buttons == [(0x111, true)]);
    let (qh, serial) = (fx.queue.handle(), fx.client.pointer_serial);
    button_at(&fx, window, at, 0x111, false);
    fx.until(|c| c.buttons.len() == 2);
    fx.client
        .create_grabbing_popup(&qh, (80, 40), (30, 20), serial)
        .expect("xdg popup");
    fx.until(|c| c.popup_configured);
    fx.step();
    assert!(!fx.client.popup_done);
    fx.client.destroy_popup();
    for _ in 0..3 {
        fx.step();
    }
    button_at(&fx, window, at, 0x110, true);
    fx.until(|c| c.buttons.len() == 3);
    let serial = fx.client.pointer_serial;
    assert!(fx.client.start_drag(&qh, serial, (2, 3)));
    fx.until(|c| !c.pointer_focus);
}

/// N161: the keyboard goes back to the window with the menu, not with the
/// next key.
#[test]
fn n161_a_menu_that_closed_itself_gives_the_keyboard_back() {
    let mut fx = fx();
    let window = fx.opened();
    fx.until(TestClient::has_pointer);
    fx.server.send(ToFloor::KeyboardFocus {
        window,
        focused: true,
    });
    button_at(&fx, window, (10.0, 10.0), 0x111, true);
    fx.until(|c| c.keyboard_focus && c.buttons.len() == 1);
    let root = fx.client.keyboard_surface.clone();
    let (qh, serial) = (fx.queue.handle(), fx.client.pointer_serial);
    button_at(&fx, window, (10.0, 10.0), 0x111, false);
    fx.client
        .create_grabbing_popup(&qh, (80, 40), (30, 20), serial)
        .expect("xdg popup");
    fx.until(|c| c.popup_configured);
    fx.server.send(ToFloor::Key {
        code: 1,
        pressed: true,
        mods: Mods::default(),
    });
    fx.until(|c| c.keys.len() == 1);
    assert_ne!(fx.client.keyboard_surface, root, "the menu has it");
    fx.client.destroy_popup();
    fx.until(|c| c.keyboard_surface == root);
}

/// Read `reader` to its end while both clients keep talking (the owner
/// of the selection writes when it hears the request).
fn read_all(fx: &mut Fx, other: &mut Other, reader: std::io::PipeReader) -> Vec<u8> {
    use std::io::Read as _;
    // The request reaches the server, then the owner, which writes and
    // closes its end.
    for _ in 0..4 {
        fx.both(other);
    }
    let mut out = Vec::new();
    let mut reader = reader;
    reader.read_to_end(&mut out).expect("read the pipe");
    out
}

/// N65 (clipboard) and N66 (primary selection): what the focused client
/// offers reaches the client focused next, which reads its bytes.
fn selection_moves_between_clients(primary: bool) {
    let mut fx = fx();
    let first = fx.opened();
    let (mut other, second) = fx.other();
    fx.until(TestClient::has_seat);
    fx.focus(first, true);
    fx.until(|c| c.keyboard_focus);
    let qh = fx.queue.handle();
    assert!(
        fx.client
            .offer(&qh, primary, TEXT, b"hello from one".to_vec())
    );
    for _ in 0..3 {
        fx.both(&mut other);
    }
    let offered = |c: &TestClient| {
        if primary {
            c.primary.as_ref().map(|p| p.1.clone())
        } else {
            c.selection.as_ref().map(|p| p.1.clone())
        }
    };
    assert_eq!(offered(&other.client), None, "not focused: nothing offered");
    // The keyboard goes to the other client: so does the selection.
    fx.focus(first, false);
    fx.focus(second, true);
    fx.until_other(&mut other, |c| c.keyboard_focus && offered(c).is_some());
    assert_eq!(offered(&other.client), Some(vec![TEXT.to_owned()]));
    let reader = other.client.receive(primary, TEXT).expect("an offer");
    let bytes = read_all(&mut fx, &mut other, reader);
    assert_eq!(bytes, b"hello from one");
}

#[test]
fn n65_the_clipboard_moves_between_clients_with_the_keyboard() {
    selection_moves_between_clients(false);
}

#[test]
fn n66_the_primary_selection_moves_between_clients_with_the_keyboard() {
    selection_moves_between_clients(true);
}

#[test]
fn n67_a_client_without_the_keyboard_cannot_set_the_clipboard() {
    let mut fx = fx();
    let first = fx.opened();
    let (mut other, _second) = fx.other();
    fx.until(TestClient::has_seat);
    fx.focus(first, true);
    fx.until(|c| c.keyboard_focus);
    let qh = other.queue.handle();
    assert!(other.client.offer(&qh, false, TEXT, b"sneaky".to_vec()));
    assert!(other.client.offer(&qh, true, TEXT, b"sneaky".to_vec()));
    for _ in 0..4 {
        fx.both(&mut other);
    }
    assert!(
        fx.client.selection.is_none(),
        "the focused client is offered nothing"
    );
    assert!(fx.client.primary.is_none());
}

/// The fixture's window, locked (or confined) by its client, with the
/// pointer on it at (10, 20) and the keyboard.
fn constrained(confine: bool) -> (Fx, WindowId) {
    let mut fx = fx();
    let window = fx.opened();
    fx.until(TestClient::has_pointer);
    let qh = fx.queue.handle();
    assert!(fx.client.constrain(&qh, confine));
    fx.server.send(ToFloor::PointerMotion {
        window,
        x: 10.0,
        y: 20.0,
        relative: None,
    });
    fx.until(|c| c.pointer_focus);
    (fx, window)
}

/// The constraints Live was told of, in order.
fn told(fx: &Fx) -> Vec<Constraint> {
    fx.log
        .iter()
        .filter_map(|m| match m {
            FromFloor::Pointer { constraint, .. } => Some(*constraint),
            _ => None,
        })
        .collect()
}

#[test]
fn n68_a_lock_is_active_while_its_window_has_the_pointer_and_the_keyboard() {
    let (mut fx, window) = constrained(false);
    for _ in 0..3 {
        fx.step();
    }
    assert!(!fx.client.constrained, "the pointer alone does not lock it");
    assert!(told(&fx).is_empty());
    fx.focus(window, true);
    fx.until(|c| c.constrained);
    let said = fx.expect(|m| match m {
        FromFloor::Pointer {
            window: w,
            constraint,
        } => Some((*w, *constraint)),
        _ => None,
    });
    assert_eq!(said, (window, Constraint::Locked));
}

#[test]
fn n69_while_locked_the_client_gets_relative_motion_only() {
    let (mut fx, window) = constrained(false);
    fx.focus(window, true);
    fx.until(|c| c.constrained);
    let motions = fx.client.motions;
    fx.server.send(ToFloor::PointerMotion {
        window,
        x: 200.0,
        y: 100.0,
        relative: None,
    });
    fx.server.send(ToFloor::RelativeMotion(RelativeMove {
        dx: 3.0,
        dy: -2.0,
        unaccelerated: Some((1.5, -1.0)),
    }));
    fx.server.send(ToFloor::RelativeMotion(RelativeMove {
        dx: 4.0,
        dy: 0.5,
        unaccelerated: None,
    }));
    fx.until(|c| c.relative_moves.len() == 2);
    assert_eq!(
        fx.client.relative_moves,
        [(3.0, -2.0, 1.5, -1.0), (4.0, 0.5, 4.0, 0.5)]
    );
    assert_eq!(
        fx.client.motions, motions,
        "no absolute motion while locked"
    );
    assert_eq!(fx.client.pointer_at, (10.0, 20.0));
}

#[test]
fn n70_a_lock_ends_when_its_window_loses_the_keyboard_or_the_pointer() {
    let (mut fx, window) = constrained(false);
    fx.focus(window, true);
    fx.until(|c| c.constrained);
    // The keyboard goes: the lock ends, and Live is told.
    fx.focus(window, false);
    fx.until(|c| !c.constrained);
    fx.expect(|m| {
        matches!(
            m,
            FromFloor::Pointer {
                constraint: Constraint::Released,
                ..
            }
        )
        .then_some(())
    });
    // Back (a persistent lock comes back with the focus).
    fx.focus(window, true);
    fx.until(|c| c.constrained);
    // The pointer leaves every window (Live's window lost the focus).
    fx.server.send(ToFloor::PointerLeave);
    fx.until(|c| !c.constrained);
    for _ in 0..3 {
        fx.step();
    }
    assert_eq!(
        told(&fx),
        [
            Constraint::Locked,
            Constraint::Released,
            Constraint::Locked,
            Constraint::Released
        ]
    );
    // Back over the window: locked again; then the client lets it go.
    fx.server.send(ToFloor::PointerMotion {
        window,
        x: 10.0,
        y: 20.0,
        relative: None,
    });
    fx.until(|c| c.constrained);
    fx.client.unconstrain();
    let deadline = Instant::now() + Duration::from_secs(5);
    while told(&fx).len() < 6 && Instant::now() < deadline {
        fx.step();
    }
    assert_eq!(
        told(&fx)[4..],
        [Constraint::Locked, Constraint::Released],
        "destroying the lock releases the pointer"
    );
}

#[test]
fn n71_a_confined_pointer_still_moves() {
    let (mut fx, window) = constrained(true);
    fx.focus(window, true);
    fx.until(|c| c.constrained);
    assert_eq!(told(&fx), [Constraint::Confined]);
    let frames = fx.client.pointer_frames;
    fx.server.send(ToFloor::PointerMotion {
        window,
        x: 30.0,
        y: 40.0,
        relative: Some(RelativeMove {
            dx: 20.0,
            dy: 20.0,
            unaccelerated: Some((16.0, 16.0)),
        }),
    });
    fx.until(|c| c.pointer_frames > frames);
    assert_eq!(fx.client.pointer_at, (30.0, 40.0));
    assert_eq!(fx.client.relative_moves, [(20.0, 20.0, 16.0, 16.0)]);
    for _ in 0..3 {
        fx.step();
    }
    assert_eq!(fx.client.pointer_frames, frames + 1, "one frame for a move");
}

/// Configure the fixture's window as Live does.
fn configure_full(fx: &Fx, window: WindowId, size: (u32, u32), fullscreen: bool) {
    fx.server.send(ToFloor::Configure {
        window,
        size,
        activated: true,
        maximized: false,
        tiled: Edges::default(),
        resizing: false,
        fullscreen,
    });
}

/// What the client last asked about fullscreen, as Live was told.
fn asked_fullscreen(fx: &Fx) -> Vec<bool> {
    fx.log
        .iter()
        .filter_map(|m| match m {
            FromFloor::Fullscreen { fullscreen, .. } => Some(*fullscreen),
            _ => None,
        })
        .collect()
}

#[test]
fn n72_fullscreen_asked_is_told_and_always_answered() {
    let mut fx = fx();
    let window = fx.opened();
    configure_full(&fx, window, (480, 300), false);
    fx.until(|c| c.configures > 0);
    fx.client.set_fullscreen(true);
    fx.expect(|m| {
        matches!(m, FromFloor::Fullscreen { window: w, fullscreen: true } if *w == window)
            .then_some(())
    });
    // Live agrees: the whole output, fullscreen.
    let before = fx.client.configures;
    configure_full(&fx, window, (1280, 800), true);
    fx.until(|c| c.configures > before);
    assert_eq!(fx.client.asked, (Some(1280), Some(800)));
    let state = fx.client.state.expect("state");
    assert!(state.contains(WindowState::FULLSCREEN));
    // It leaves: told, and answered.
    fx.client.set_fullscreen(false);
    fx.expect(|m| {
        matches!(
            m,
            FromFloor::Fullscreen {
                fullscreen: false,
                ..
            }
        )
        .then_some(())
    });
    // The client drew at the full size first, so the smaller size goes.
    fx.show(window, 1);
    let before = fx.client.configures;
    configure_full(&fx, window, (480, 300), false);
    fx.until(|c| c.configures > before);
    assert!(
        !fx.client
            .state
            .expect("state")
            .contains(WindowState::FULLSCREEN)
    );
    // Live refuses (it answers with the state the window has): the
    // client is still answered.
    fx.client.set_fullscreen(true);
    let deadline = Instant::now() + Duration::from_secs(5);
    while asked_fullscreen(&fx).len() < 3 && Instant::now() < deadline {
        fx.step();
    }
    assert_eq!(asked_fullscreen(&fx), [true, false, true]);
    let before = fx.client.configures;
    configure_full(&fx, window, (480, 300), false);
    fx.until(|c| c.configures > before);
    assert!(
        !fx.client
            .state
            .expect("state")
            .contains(WindowState::FULLSCREEN)
    );
}

#[test]
fn n73_fullscreen_asked_before_the_window_maps_is_told_after_it_opens() {
    let mut fx = fx();
    fx.client.set_fullscreen(true);
    let window = fx.opened();
    let opened = fx
        .log
        .iter()
        .position(|m| matches!(m, FromFloor::Opened { .. }));
    let asked = fx.expect(|m| match m {
        FromFloor::Fullscreen {
            window: w,
            fullscreen,
        } if *w == window => Some(*fullscreen),
        _ => None,
    });
    assert!(asked);
    let at = fx
        .log
        .iter()
        .position(|m| matches!(m, FromFloor::Fullscreen { .. }));
    assert!(opened < at, "after it opened: {:?}", fx.log);
}

#[test]
fn n277_a_window_that_asks_to_be_minimized_is_told_once_it_is_mapped() {
    let mut fx = fx();
    fx.client.set_minimized();
    let window = fx.opened();
    let asked = |fx: &Fx| {
        let asks = |m: &&FromFloor| matches!(m, FromFloor::Minimized { .. });
        fx.log.iter().filter(asks).count()
    };
    assert_eq!(asked(&fx), 0, "there was nothing to put away");
    fx.client.set_minimized();
    fx.expect(|m| {
        matches!(m, FromFloor::Minimized { window: w, minimized: true } if *w == window)
            .then_some(())
    });
    assert_eq!(asked(&fx), 1);
}

/// N79: the opt-in layer-shell bridge performs the real protocol handshake,
/// maps a surface only after the client commits its acknowledged size, and
/// routes the detached placement without manufacturing an XDG `Opened`.
#[test]
fn n79_layer_surface_configures_maps_and_closes() {
    let mut fx = layer_fx();
    fx.until(|client| client.configured && client.drawn);

    let (window, layer, position, size) = fx.expect(|message| match message {
        FromFloor::Layer {
            window,
            layer,
            x,
            y,
            size,
            ..
        } => Some((*window, *layer, (*x, *y), *size)),
        _ => None,
    });
    assert_eq!(layer, livspeil_floor::server::LayerSurfaceKind::Top);
    assert_eq!(position, (0, 0));
    assert_eq!(size, (1280, 32));
    assert!(!fx.client.keyboard_focus);
    assert!(
        !fx.log
            .iter()
            .any(|message| matches!(message, FromFloor::Opened { .. }))
    );

    fx.client.unmap();
    fx.expect(|message| match message {
        FromFloor::Closed(candidate) if *candidate == window => Some(()),
        _ => None,
    });
    let qh = fx.queue.handle();
    fx.client.draw_now(&qh);
    let remapped = fx.expect(|message| match message {
        FromFloor::Layer {
            window: candidate,
            size,
            ..
        } if *candidate == window => Some(*size),
        _ => None,
    });
    assert_eq!(remapped, (1280, 32));

    fx.server.send(ToFloor::Close(window));
    fx.until(|client| client.closed);
}

/// N80: an exclusive top layer owns the keyboard while mapped, receives the
/// same typed key stream as an XDG client, and releases focus on unmap.
#[test]
fn n80_exclusive_layer_focuses_and_delivers_keys() {
    let cfg = LayerClientConfig {
        keyboard_interactivity: KeyboardInteractivity::Exclusive,
        ..LayerClientConfig::default()
    };
    let mut fx = layer_fx_with(cfg);
    fx.until(|client| client.configured && client.drawn && client.keyboard_focus);

    fx.server.send(ToFloor::Key {
        code: 30,
        pressed: true,
        mods: Mods::default(),
    });
    fx.until(|client| !client.keys.is_empty());
    assert_eq!(fx.client.keys, [(30, true)]);

    fx.client.unmap();
    fx.until(|client| !client.keyboard_focus);
}

/// N81: an on-demand layer remains unfocused until Live explicitly selects
/// it, while the default non-interactive layer cannot be selected at all.
#[test]
fn n81_on_demand_layer_requires_explicit_focus() {
    let cfg = LayerClientConfig {
        keyboard_interactivity: KeyboardInteractivity::OnDemand,
        ..LayerClientConfig::default()
    };
    let mut fx = layer_fx_with(cfg);
    fx.until(|client| client.configured && client.drawn);
    assert!(!fx.client.keyboard_focus);
    let window = fx.expect(|message| match message {
        FromFloor::Layer { window, .. } => Some(*window),
        _ => None,
    });

    fx.server.send(ToFloor::KeyboardFocus {
        window,
        focused: true,
    });
    fx.until(|client| client.keyboard_focus);
    fx.server.send(ToFloor::Key {
        code: 31,
        pressed: true,
        mods: Mods::default(),
    });
    fx.until(|client| !client.keys.is_empty());
    assert_eq!(fx.client.keys, [(31, true)]);
}

/// N82: a popup created through `zwlr_layer_surface_v1.get_popup` is admitted
/// as a window's is, and told over its layer surface.
#[test]
fn n82_a_layer_surfaces_popup_is_shown_over_it() {
    let mut fx = layer_fx();
    fx.until(|client| client.configured && client.drawn);
    let window = fx.expect(|message| match message {
        FromFloor::Layer { window, .. } => Some(*window),
        _ => None,
    });
    let picture = fx.expect(|message| {
        root_picture(message)
            .filter(|(candidate, _)| **candidate == window)
            .map(|(_, picture)| picture.clone())
    });
    let frame = frame_lending(&fx.log, window, &picture).expect("the root frame");
    fx.server.send(ToFloor::SurfaceFrameDone { window, frame });
    // That root-only frame is acknowledged: only later frames are taken.
    fx.log.retain(|message| root_picture(message).is_none());
    let qh = fx.queue.handle();
    assert!(fx.client.create_popup(&qh, (80, 40), (12, 8)));
    fx.until(|client| client.popup_configured);
    assert_eq!(fx.client.popup_geometry, Some(((12, 8), (80, 40))));

    let menu = fx.expect(|message| match message {
        FromFloor::Popup {
            window,
            over,
            x: 12,
            y: 8,
            ..
        } => Some((*window, *over)),
        _ => None,
    });
    assert_eq!(menu.1, window, "over its layer surface");
    fx.expect(|message| {
        let picture = root_picture(message);
        picture.filter(|(w, _)| **w == menu.0).map(|_| ())
    });

    fx.server.send(ToFloor::Close(window));
    fx.until(|client| client.closed);
    fx.until(|client| client.popup_done);
}

/// N83: a physical-session pause withdraws an exclusive layer's keyboard,
/// rejects queued input without disconnecting the client, and restores the
/// effective focus after resume.
#[test]
fn n83_pause_withdraws_layer_focus_and_resume_restores_it() {
    let cfg = LayerClientConfig {
        keyboard_interactivity: KeyboardInteractivity::Exclusive,
        ..LayerClientConfig::default()
    };
    let mut fx = layer_fx_with(cfg);
    fx.until(|client| client.configured && client.drawn && client.keyboard_focus);

    fx.server.send(ToFloor::Pause);
    fx.until(|client| !client.keyboard_focus);
    fx.server.send(ToFloor::Key {
        code: 30,
        pressed: true,
        mods: Mods::default(),
    });
    for _ in 0..4 {
        fx.step();
    }
    assert!(fx.client.keys.is_empty(), "input crossed the paused seat");

    fx.server.send(ToFloor::Resume);
    fx.until(|client| client.keyboard_focus);
    fx.server.send(ToFloor::Key {
        code: 31,
        pressed: true,
        mods: Mods::default(),
    });
    fx.until(|client| client.keys == [(31, true)]);
}

/// N84: the opt-in text-input bridge withdraws both protocol sides during a
/// pause, does not disconnect either client, and requires an explicit
/// re-enable after focus is restored.
#[test]
fn n84_text_input_pause_and_focus_lifecycle_is_symmetric() {
    let mut fx = text_input_fx();
    let (mut input_method, mut input_method_queue) = input_method_client_of(&fx.server);
    let window = fx.opened();
    fx.until(TestClient::has_seat);
    fx.focus(window, true);
    fx.until(|client| client.keyboard_focus);

    // Let the input-method instance register before enabling the application
    // side. Smithay then owns the activation serial and focus transition.
    for _ in 0..3 {
        text_input_step(&mut fx, &mut input_method, &mut input_method_queue);
    }
    assert!(fx.client.enable_text_input());
    let deadline = Instant::now() + Duration::from_secs(5);
    while (fx.client.text_input_enters < 1 || input_method.activated < 1)
        && Instant::now() < deadline
    {
        text_input_step(&mut fx, &mut input_method, &mut input_method_queue);
    }
    assert_eq!(fx.client.text_input_enters, 1);
    assert_eq!(input_method.activated, 1);
    let done_after_initial_commit = input_method.done;
    assert!(done_after_initial_commit >= 1);
    assert!(
        !fx.broken,
        "application client disconnected: {:?}",
        fx.error
    );

    fx.server.send(ToFloor::Pause);
    let deadline = Instant::now() + Duration::from_secs(5);
    while (fx.client.text_input_leaves < 1 || input_method.deactivated < 1)
        && Instant::now() < deadline
    {
        text_input_step(&mut fx, &mut input_method, &mut input_method_queue);
    }
    assert_eq!(fx.client.text_input_leaves, 1);
    assert_eq!(input_method.deactivated, 1);
    assert_eq!(input_method.done, done_after_initial_commit + 1);
    assert!(!fx.broken, "pause disconnected the application client");

    // A duplicate pause must not manufacture another leave/deactivate pair.
    fx.server.send(ToFloor::Pause);
    for _ in 0..3 {
        text_input_step(&mut fx, &mut input_method, &mut input_method_queue);
    }
    assert_eq!(fx.client.text_input_leaves, 1);
    assert_eq!(input_method.deactivated, 1);
    assert_eq!(input_method.done, done_after_initial_commit + 1);

    fx.server.send(ToFloor::Resume);
    fx.until(|client| client.keyboard_focus);
    assert!(fx.client.enable_text_input());
    let deadline = Instant::now() + Duration::from_secs(5);
    while (fx.client.text_input_enters < 2 || input_method.activated < 2)
        && Instant::now() < deadline
    {
        text_input_step(&mut fx, &mut input_method, &mut input_method_queue);
    }
    assert_eq!(fx.client.text_input_enters, 2);
    assert_eq!(input_method.activated, 2);
    let deactivated_before_focus_loss = input_method.deactivated;
    assert!(deactivated_before_focus_loss >= 2);
    let done_before_focus_loss = input_method.done;
    assert!(done_before_focus_loss > done_after_initial_commit + 1);

    // An ordinary focus loss follows the same protocol boundary as pause.
    fx.focus(window, false);
    let deadline = Instant::now() + Duration::from_secs(5);
    while (fx.client.text_input_leaves < 2 || input_method.deactivated < 2)
        && Instant::now() < deadline
    {
        text_input_step(&mut fx, &mut input_method, &mut input_method_queue);
    }
    assert_eq!(fx.client.text_input_leaves, 2);
    assert_eq!(input_method.deactivated, deactivated_before_focus_loss + 1);
    assert_eq!(input_method.done, done_before_focus_loss + 1);
    assert!(!fx.broken, "focus loss disconnected the application client");
}

/// N85: an IME cannot commit with a stale serial, and disconnecting it leaves
/// the focused application usable so a replacement IME can activate again.
#[test]
fn n85_text_input_rejects_stale_serial_and_recovers_ime_disconnect() {
    let mut fx = text_input_fx();
    let (mut input_method, mut input_method_queue) = input_method_client_of(&fx.server);
    let window = fx.opened();
    fx.until(TestClient::has_seat);
    fx.focus(window, true);
    fx.until(|client| client.keyboard_focus);
    for _ in 0..3 {
        text_input_step(&mut fx, &mut input_method, &mut input_method_queue);
    }

    assert!(fx.client.enable_text_input());
    let deadline = Instant::now() + Duration::from_secs(5);
    while input_method.activated < 1 && Instant::now() < deadline {
        text_input_step(&mut fx, &mut input_method, &mut input_method_queue);
    }
    assert_eq!(input_method.activated, 1);

    let done_before_stale_commit = fx.client.text_input_done.len();
    input_method.commit(u32::MAX);
    let deadline = Instant::now() + Duration::from_secs(5);
    while fx.client.text_input_done.len() < done_before_stale_commit + 1
        && Instant::now() < deadline
    {
        text_input_step(&mut fx, &mut input_method, &mut input_method_queue);
    }
    assert_eq!(
        fx.client.text_input_done[done_before_stale_commit], 0,
        "a stale IME serial must ask the text client to discard its state"
    );

    let done_before_valid_commit = fx.client.text_input_done.len();
    input_method.commit(1);
    let deadline = Instant::now() + Duration::from_secs(5);
    while fx.client.text_input_done.len() < done_before_valid_commit + 1
        && Instant::now() < deadline
    {
        text_input_step(&mut fx, &mut input_method, &mut input_method_queue);
    }
    assert_eq!(fx.client.text_input_done[done_before_valid_commit], 1);
    assert!(!fx.broken, "serial handling disconnected the text client");

    let leaves_before_disconnect = fx.client.text_input_leaves;
    drop(input_method);
    drop(input_method_queue);
    let deadline = Instant::now() + Duration::from_secs(5);
    while fx.client.text_input_leaves < leaves_before_disconnect + 1 && Instant::now() < deadline {
        fx.step();
    }
    assert_eq!(fx.client.text_input_leaves, leaves_before_disconnect + 1);
    assert!(!fx.broken, "IME disconnect took down the text client");

    let (mut replacement, mut replacement_queue) = input_method_client_of(&fx.server);
    for _ in 0..3 {
        text_input_step(&mut fx, &mut replacement, &mut replacement_queue);
    }
    assert!(fx.client.enable_text_input());
    let deadline = Instant::now() + Duration::from_secs(5);
    while replacement.activated < 1 && Instant::now() < deadline {
        text_input_step(&mut fx, &mut replacement, &mut replacement_queue);
    }
    assert_eq!(replacement.activated, 1);
    assert!(
        !fx.broken,
        "replacement IME could not reactivate the text client"
    );
}

/// The protocols a client sees, by interface name (and version).
fn advertised(server: &Server) -> Vec<(String, u32)> {
    use wayland_client::globals::{GlobalListContents, registry_queue_init};
    use wayland_client::protocol::wl_registry::{self, WlRegistry};
    struct State;
    impl wayland_client::Dispatch<WlRegistry, GlobalListContents> for State {
        fn event(
            _: &mut Self,
            _: &WlRegistry,
            _: wl_registry::Event,
            _: &GlobalListContents,
            _: &Connection,
            _: &wayland_client::QueueHandle<Self>,
        ) {
        }
    }
    let (ours, theirs) = UnixStream::pair().expect("socket pair");
    server.send(ToFloor::AddClient(ours));
    let conn = Connection::from_socket(theirs).expect("connection");
    let (globals, _queue) = registry_queue_init::<State>(&conn).expect("globals");
    let mut list: Vec<(String, u32)> = globals
        .contents()
        .clone_list()
        .into_iter()
        .map(|g| (g.interface, g.version))
        .collect();
    list.sort();
    list.dedup();
    list
}

/// N78: the globals advertised are those `specs/floor.md` (part 1)
/// lists ("What apps need"), so the list of what apps get cannot drift.
#[test]
fn n78_the_globals_are_the_documented_ones() {
    let doc = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../specs/floor.md"))
        .expect("the protocols doc");
    let block = doc
        .split("```globals\n")
        .nth(1)
        .and_then(|rest| rest.split("```").next())
        .expect("a globals block");
    let mut documented = Vec::new();
    let mut elsewhere = Vec::new();
    for line in block.lines().filter(|l| !l.trim().is_empty()) {
        let (name, version) = line.split_once(' ').expect("interface and version");
        match version.parse::<u32>() {
            Ok(v) => documented.push((name.to_owned(), v)),
            Err(_) => elsewhere.push(name.to_owned()),
        }
    }
    documented.sort();
    let (server, _rx) = server();
    let seen = advertised(&server);
    assert_eq!(seen, documented, "update the doc's globals block");
    // Those only with a GPU or to Xwayland are not given here.
    for name in elsewhere {
        assert!(seen.iter().all(|(n, _)| *n != name), "{name} is advertised");
    }
}

#[test]
fn n78b_text_input_globals_are_advertised_only_as_an_opt_in_pair() {
    let (default_server, _rx) = server();
    let default_globals = advertised(&default_server);
    assert!(
        default_globals
            .iter()
            .all(|(name, _)| name != "zwp_text_input_manager_v3")
    );
    assert!(
        default_globals
            .iter()
            .all(|(name, _)| name != "zwp_input_method_manager_v2")
    );

    let (opt_in, _rx) = Server::start(
        ServerOptions {
            output: (1280, 800),
            scale: 1.0,
            listen: false,
            xwayland: true,
            xwayland_policy: XwaylandPolicy::default(),
            presentation: false,
            layer_shell: false,
            text_input: true,
            ..ServerOptions::default()
        },
        || {},
    )
    .expect("opt-in text input server");
    let globals = advertised(&opt_in);
    assert!(globals.contains(&("zwp_text_input_manager_v3".to_owned(), 1)));
    assert!(globals.contains(&("zwp_input_method_manager_v2".to_owned(), 1)));
}

#[derive(Default)]
struct XdgOutputProbe {
    position: Option<(i32, i32)>,
    size: Option<(i32, i32)>,
    name: Option<String>,
    description: Option<String>,
}

impl Dispatch<WlRegistry, GlobalListContents> for XdgOutputProbe {
    fn event(
        _: &mut Self,
        _: &WlRegistry,
        _: wayland_client::protocol::wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<WlOutput, ()> for XdgOutputProbe {
    fn event(
        _: &mut Self,
        _: &WlOutput,
        _: wayland_client::protocol::wl_output::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<ZxdgOutputManagerV1, ()> for XdgOutputProbe {
    fn event(
        _: &mut Self,
        _: &ZxdgOutputManagerV1,
        _: zxdg_output_manager_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<ZxdgOutputV1, ()> for XdgOutputProbe {
    fn event(
        state: &mut Self,
        _: &ZxdgOutputV1,
        event: zxdg_output_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            zxdg_output_v1::Event::LogicalPosition { x, y } => {
                state.position = Some((x, y));
            }
            zxdg_output_v1::Event::LogicalSize { width, height } => {
                state.size = Some((width, height));
            }
            zxdg_output_v1::Event::Name { name } => state.name = Some(name),
            zxdg_output_v1::Event::Description { description } => {
                state.description = Some(description);
            }
            zxdg_output_v1::Event::Done => {}
            _ => {}
        }
    }
}

/// N78a: the advertised output metadata is usable, not only present in the
/// registry. This protects the logical geometry contract used by XWayland
/// and fractional-scale clients.
#[test]
fn n78a_xdg_output_reports_logical_geometry_and_identity() {
    let (server, _rx) = server();
    let (ours, theirs) = UnixStream::pair().expect("socket pair");
    server.send(ToFloor::AddClient(ours));
    let conn = Connection::from_socket(theirs).expect("connection");
    let (globals, mut queue) =
        wayland_client::globals::registry_queue_init::<XdgOutputProbe>(&conn).expect("globals");
    let qh = queue.handle();
    let manager = globals
        .bind::<ZxdgOutputManagerV1, _, _>(&qh, 3..=3, ())
        .expect("xdg-output manager");
    let output = globals
        .bind::<WlOutput, _, _>(&qh, 1..=4, ())
        .expect("wl_output");
    let _metadata = manager.get_xdg_output(&output, &qh, ());
    let mut probe = XdgOutputProbe::default();
    queue
        .roundtrip(&mut probe)
        .expect("output metadata roundtrip");
    assert_eq!(probe.position, Some((0, 0)));
    assert_eq!(probe.size, Some((1280, 800)));
    assert_eq!(probe.name.as_deref(), Some("livspeil-0"));
    assert_eq!(
        probe.description.as_deref(),
        Some("Livspeil - Live - livspeil-0")
    );
}

/// N79: a FIFO wait blocks a later commit until the frame that set the
/// barrier has crossed the Floor-to-Live consumption boundary.
#[test]
fn n79_fifo_barrier_waits_for_live_to_consume_the_previous_frame() {
    let mut fx = fx();
    let window = fx.opened();
    fx.until(|client| client.configured);
    assert!(fx.client.fifo.is_some(), "the FIFO global was not offered");
    let qh = fx.queue.handle();

    // Return the initial picture, then make the next content commit establish
    // the barrier. It remains held by Live until the test returns it below.
    fx.show(window, 1);
    fx.client.set_fifo_barrier();
    fx.client.draw_now(&qh);
    let deadline = Instant::now() + Duration::from_secs(5);
    while fx.pictures().len() < 2 {
        assert!(Instant::now() < deadline, "second picture never came");
        fx.step();
    }
    let picture = fx.pictures()[1].clone();

    // This callback-only commit waits on the barrier and therefore cannot
    // produce a new complete frame while the previous picture is held.
    let before = fx.log.len();
    fx.client.wait_fifo_barrier();
    fx.client.request_frame(&qh);
    for _ in 0..3 {
        fx.step();
    }
    assert!(
        !fx.log[before..]
            .iter()
            .any(|message| matches!(message, FromFloor::Frame { window: w, .. } if *w == window))
    );

    // Returning the exact frame signals the barrier. The previously blocked
    // callback-only commit can now be emitted and must still be returned as
    // a complete surface frame.
    fx.return_picture(window, &picture);
    let deadline = Instant::now() + Duration::from_secs(5);
    let frame = loop {
        if let Some(position) = fx.log.iter().position(
            |message| matches!(message, FromFloor::Frame { window: w, .. } if *w == window),
        ) {
            let FromFloor::Frame { frame, .. } = fx.log.remove(position) else {
                unreachable!();
            };
            break frame;
        }
        assert!(
            Instant::now() < deadline,
            "released FIFO frame never came: {:?}",
            fx.log
        );
        fx.step();
    };
    assert!(frame.parts.iter().all(|part| matches!(
        part.content,
        SurfaceContent::Keep | SurfaceContent::Picture(_)
    )));
    fx.server.send(ToFloor::SurfaceFrameDone { window, frame });
}

/// N86: a client drag icon crosses the Floor/Live boundary as a visual-only
/// surface and follows the core Wayland pointer-plus-offset positioning rule.
#[test]
fn n86_client_drag_icon_is_positioned_and_torn_down_on_drop() {
    let mut fx = fx();
    let window = fx.opened();
    fx.until(|client| client.configured);
    let qh = fx.queue.handle();

    // Establish a protocol pointer focus and an absolute Live position, then
    // create the implicit pointer grab required by wl_data_device.start_drag.
    fx.server
        .send(ToFloor::PointerPosition { x: 320.0, y: 240.0 });
    fx.server.send(ToFloor::PointerMotion {
        window,
        x: 320.0,
        y: 240.0,
        relative: None,
    });
    fx.server.send(ToFloor::PointerButton {
        button: 0x110,
        pressed: true,
    });
    fx.until(|client| client.pointer_serial != 0);
    assert!(fx.client.start_drag(&qh, fx.client.pointer_serial, (7, 9)));

    let icon = fx.expect(|message| match message {
        FromFloor::DndIcon {
            window,
            client: _,
            x,
            y,
            size,
        } => Some((*window, (*x, *y), *size)),
        _ => None,
    });
    assert_eq!(icon.1, (327, 249));
    assert_eq!(icon.2, (24, 16));

    fx.server
        .send(ToFloor::PointerPosition { x: 500.0, y: 400.0 });
    fx.expect(|message| match message {
        FromFloor::DndIcon { window, x, y, .. } if *window == icon.0 => Some((*x, *y)),
        _ => None,
    });

    fx.server.send(ToFloor::PointerButton {
        button: 0x110,
        pressed: false,
    });
    fx.expect(|message| match message {
        FromFloor::Closed(window) if *window == icon.0 => Some(()),
        _ => None,
    });
}

/// N87: destroying the source cancels the visual icon even though no pointer
/// button release reaches the server.
#[test]
fn n87_drag_icon_source_destruction_is_idempotent() {
    let mut fx = fx();
    let window = fx.opened();
    fx.until(|client| client.configured);
    let qh = fx.queue.handle();
    fx.server
        .send(ToFloor::PointerPosition { x: 80.0, y: 60.0 });
    fx.server.send(ToFloor::PointerMotion {
        window,
        x: 80.0,
        y: 60.0,
        relative: None,
    });
    fx.server.send(ToFloor::PointerButton {
        button: 0x110,
        pressed: true,
    });
    fx.until(|client| client.pointer_serial != 0);
    assert!(fx.client.start_drag(&qh, fx.client.pointer_serial, (0, 0)));
    let icon = fx.expect(|message| match message {
        FromFloor::DndIcon { window, .. } => Some(*window),
        _ => None,
    });

    fx.client.destroy_drag_source();
    fx.expect(|message| match message {
        FromFloor::Closed(window) if *window == icon => Some(()),
        _ => None,
    });
}

/// N88: a physical-seat pause withdraws the DnD grab and icon together,
/// without leaving the visual surface retained across the pause boundary.
#[test]
fn n88_drag_icon_is_removed_when_the_seat_pauses() {
    let mut fx = fx();
    let window = fx.opened();
    fx.until(|client| client.configured);
    let qh = fx.queue.handle();
    fx.server
        .send(ToFloor::PointerPosition { x: 110.0, y: 90.0 });
    fx.server.send(ToFloor::PointerMotion {
        window,
        x: 110.0,
        y: 90.0,
        relative: None,
    });
    fx.server.send(ToFloor::PointerButton {
        button: 0x110,
        pressed: true,
    });
    fx.until(|client| client.pointer_serial != 0);
    assert!(fx.client.start_drag(&qh, fx.client.pointer_serial, (2, 3)));
    let icon = fx.expect(|message| match message {
        FromFloor::DndIcon { window, .. } => Some(*window),
        _ => None,
    });

    fx.server.send(ToFloor::Pause);
    fx.expect(|message| match message {
        FromFloor::Closed(window) if *window == icon => Some(()),
        _ => None,
    });
}

/// The opt-in presentation protocol reports the exact wire timestamp,
/// sequence, refresh interval and zero-copy bit supplied by Live.
#[test]
fn presentation_feedback_reports_valid_timing_and_zero_copy() {
    let mut fx = presentation_fx();
    let window = fx.presentation_window();
    let generation = fx.next_presentation_generation(window);

    fx.server.send(ToFloor::Presented {
        windows: vec![PresentedWindow {
            window,
            generation,
            zero_copy: true,
        }],
        time: Some(Duration::new(42, 123_000_000)),
        sequence: (1_u64 << 32) | 7,
        refresh_mhz: 60_000,
    });
    fx.wait_for_presentation_feedback(1);

    assert_eq!(
        fx.client.presentation_feedbacks,
        vec![PresentationFeedback::Presented {
            time_seconds: 42,
            time_nanoseconds: 123_000_000,
            refresh_nanoseconds: 16_666_666,
            sequence: (1_u64 << 32) | 7,
            flags: 0x1 | 0x8,
        }]
    );
}

/// A terminal Live discard completes the matching client feedback exactly
/// once, through the real Floor socket and Smithay presentation callback.
#[test]
fn presentation_feedback_reports_exact_discard() {
    let mut fx = presentation_fx();
    let window = fx.presentation_window();
    let generation = fx.next_presentation_generation(window);

    fx.server.send(ToFloor::PresentationDiscarded {
        content: PresentedWindow {
            window,
            generation,
            zero_copy: false,
        },
        reason: PresentationDiscardReason::Dropped,
    });
    fx.wait_for_presentation_feedback(1);

    assert_eq!(
        fx.client.presentation_feedbacks,
        vec![PresentationFeedback::Discarded]
    );
}

/// Exact terminal identities never consume a later generation. Unknown and
/// duplicate identities are harmless, while each future generation remains
/// independently completable.
#[test]
fn presentation_feedback_preserves_exact_generation_ordering() {
    let mut fx = presentation_fx();
    let window = fx.presentation_window();
    let a = fx.next_presentation_generation(window);
    let b = fx.next_presentation_generation(window);
    let c = fx.next_presentation_generation(window);

    let identity = |generation| PresentedWindow {
        window,
        generation,
        zero_copy: false,
    };
    fx.server.send(ToFloor::PresentationDiscarded {
        content: identity(a),
        reason: PresentationDiscardReason::Replaced,
    });
    fx.wait_for_presentation_feedback(1);
    assert_eq!(
        fx.client.presentation_feedbacks,
        vec![PresentationFeedback::Discarded]
    );

    // Repeating A and naming an unknown generation cannot manufacture a
    // second terminal event or touch B/C.
    fx.server.send(ToFloor::PresentationDiscarded {
        content: identity(a),
        reason: PresentationDiscardReason::Replaced,
    });
    fx.server.send(ToFloor::PresentationDiscarded {
        content: identity(c.saturating_add(1000)),
        reason: PresentationDiscardReason::Dropped,
    });
    for _ in 0..4 {
        fx.step();
    }
    assert_eq!(fx.client.presentation_feedbacks.len(), 1);

    fx.server.send(ToFloor::Presented {
        windows: vec![identity(b)],
        time: Some(Duration::new(7, 8)),
        sequence: 11,
        refresh_mhz: 50_000,
    });
    fx.wait_for_presentation_feedback(2);
    assert!(matches!(
        fx.client.presentation_feedbacks[1],
        PresentationFeedback::Presented {
            time_seconds: 7,
            time_nanoseconds: 8,
            sequence: 11,
            flags: 0x1,
            ..
        }
    ));

    // C was a future generation when B completed and must still be pending.
    assert_eq!(fx.client.presentation_feedbacks.len(), 2);
    fx.server.send(ToFloor::Presented {
        windows: vec![identity(c)],
        time: Some(Duration::new(9, 10)),
        sequence: 12,
        refresh_mhz: 50_000,
    });
    fx.wait_for_presentation_feedback(3);
    assert!(matches!(
        fx.client.presentation_feedbacks[2],
        PresentationFeedback::Presented {
            time_seconds: 9,
            time_nanoseconds: 10,
            sequence: 12,
            flags: 0x1,
            ..
        }
    ));
}

/// A refresh that showed nothing new (`ToFloor::Refreshed`) answers frame
/// callbacks only: the feedback of the frame still in flight stays queued
/// until its own vblank report.
#[test]
fn refresh_without_new_content_leaves_presentation_feedback_queued() {
    let mut fx = presentation_fx();
    let window = fx.presentation_window();
    let generation = fx.next_presentation_generation(window);
    let answered = fx.client.frames_done;

    fx.server.send(ToFloor::Refreshed {
        windows: vec![window],
    });
    fx.until(|client| client.frames_done > answered);
    for _ in 0..6 {
        fx.step();
    }
    assert!(fx.client.presentation_feedbacks.is_empty());

    fx.server.send(ToFloor::Presented {
        windows: vec![PresentedWindow {
            window,
            generation,
            zero_copy: false,
        }],
        time: Some(Duration::new(5, 6)),
        sequence: 1,
        refresh_mhz: 60_000,
    });
    fx.wait_for_presentation_feedback(1);
    assert!(matches!(
        fx.client.presentation_feedbacks[0],
        PresentationFeedback::Presented { .. }
    ));
}

/// A physical report without both monotonic vblank time and refresh timing is
/// not a presentation claim; Floor safely terminates the feedback as dropped.
#[test]
fn presentation_feedback_without_timing_is_discarded() {
    let mut fx = presentation_fx();
    let window = fx.presentation_window();
    let generation = fx.next_presentation_generation(window);

    fx.server.send(ToFloor::Presented {
        windows: vec![PresentedWindow {
            window,
            generation,
            zero_copy: false,
        }],
        time: None,
        sequence: 3,
        refresh_mhz: 60_000,
    });
    fx.wait_for_presentation_feedback(1);

    assert_eq!(
        fx.client.presentation_feedbacks,
        vec![PresentationFeedback::Discarded]
    );
}
