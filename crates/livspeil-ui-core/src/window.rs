// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: MPL-2.0

//! Window requests from the UI to the window it is in: start a window
//! move (a handle: a custom title bar or toolbar), zoom (double-click on
//! it), minimize, close.
//!
//! The window is the nearest element around the one that asks that is a
//! window ([`Element::on_window_request`]): a desktop's frame around an
//! app's content (D126). Without one the host's window hears: like the
//! other platform requests (`platform.rs`) these are side channels then,
//! which never make the app need a frame. A host reads them with
//! [`App::take_window_requests`] after dispatching input and applies them
//! (winit: `drag_window`, `set_maximized`, `set_minimized`).
//!
//! The title is state rather than a request: [`App::set_window_title`]
//! replaces one the host has not yet taken.
//!
//! [`Element::window_handle`] marks an element as a handle that moves the
//! window: a primary press on it (or on a descendant that does not handle
//! pointer input itself) asks for [`WindowRequest::Drag`], a double press
//! for [`WindowRequest::Zoom`]. A window element answers a drag by taking
//! the press as its own drag ([`EventCx::drag_press`]); a press on its
//! content never starts that drag.

use std::time::Duration;

use livspeil_ui_layout::Point;

use crate::app::{App, EventCx};
use std::rc::Rc;

use crate::element::{Element, ElementId, PointerFilter};
use crate::input::{MouseButton, PointerKind};

/// Two presses within this time (and [`DOUBLE_PRESS_SLOP`]) are a double press.
pub const DOUBLE_PRESS_TIME: Duration = Duration::from_millis(400);
/// Largest distance (px) between the two presses of a double press.
pub const DOUBLE_PRESS_SLOP: f32 = 4.0;

/// A request to the host window.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum WindowRequest {
    /// Start moving the window with the pressed pointer (a drag region).
    Drag,
    /// Toggle the zoomed (maximized) state, as a double-click on the
    /// titlebar does.
    Zoom,
    /// Minimize the window.
    Minimize,
    /// Close the window now. The app asks for this once it is ready to, so
    /// a host does not ask it again.
    Close,
}

#[derive(Debug, Default)]
struct WindowState {
    requests: Vec<WindowRequest>,
    title: Option<String>,
}

/// State slot for the window requests (see `platform.rs`: id 0 never names
/// an element). A different type than the platform state, so a separate
/// entry in the same slot.
const SLOT: ElementId = ElementId(0);

impl App {
    /// Ask the host for a window action.
    pub fn request_window(&mut self, request: WindowRequest) {
        let s = self.element_state_mut::<WindowState>(SLOT);
        if !s.requests.contains(&request) {
            s.requests.push(request);
        }
    }

    /// Retitle the window.
    pub fn set_window_title(&mut self, title: impl Into<String>) {
        self.element_state_mut::<WindowState>(SLOT).title = Some(title.into());
    }

    /// The title set since the last call, clearing it (hosts).
    pub fn take_window_title(&mut self) -> Option<String> {
        self.element_state_mut::<WindowState>(SLOT).title.take()
    }

    /// The pending window requests in order, clearing them (hosts).
    pub fn take_window_requests(&mut self) -> Vec<WindowRequest> {
        std::mem::take(&mut self.element_state_mut::<WindowState>(SLOT).requests)
    }
}

/// Per-element state of a drag region: the last press.
#[derive(Debug, Default)]
struct LastPress {
    at: Option<(Duration, Point)>,
}

/// Whether a press on `target` inside the region `region` belongs to the
/// region: no element from the target up to (excluding) the region takes
/// pointer input itself (click, drag or pointer-down handlers, or focus).
fn press_is_for_region(cx: &EventCx<'_>, target: ElementId, region: ElementId) -> bool {
    let mut cur = Some(target);
    while let Some(id) = cur {
        if id == region {
            return true;
        }
        let Some(node) = cx.tree.nodes.get(&id) else {
            return false;
        };
        if node.tab_index.is_some() {
            return false;
        }
        if let Some(h) = &node.handlers
            && (h.click.is_some()
                || h.drag.is_some()
                || h.pointer.iter().any(|(f, _, _)| *f == PointerFilter::Down))
        {
            return false;
        }
        cur = node.parent;
    }
    false
}

impl Element {
    /// Make this element a window handle (a custom title bar, an app's
    /// toolbar): a primary press on it, or on a descendant that does not
    /// handle the pointer itself, asks the window it is in for
    /// [`WindowRequest::Drag`]; a double press for [`WindowRequest::Zoom`].
    #[must_use]
    pub fn window_handle(self) -> Self {
        self.on_pointer_down(|ev, cx| {
            if ev.kind != PointerKind::Down(MouseButton::Left) {
                return;
            }
            let (target, region) = (cx.target(), cx.element_id());
            if !press_is_for_region(cx, target, region) {
                return;
            }
            let last = cx.state::<LastPress>().at.replace((ev.time, ev.position));
            let double = last.is_some_and(|(t, p)| {
                ev.time.saturating_sub(t) <= DOUBLE_PRESS_TIME
                    && (ev.position - p).length() <= DOUBLE_PRESS_SLOP
            });
            if double {
                cx.state::<LastPress>().at = None;
                cx.request_window(WindowRequest::Zoom);
            } else {
                cx.request_window(WindowRequest::Drag);
            }
        })
    }
}

impl Element {
    /// Make this element a window around its subtree, as a desktop's frame
    /// is around an app's content: the window requests of what is inside it
    /// ([`EventCx::request_window`], a [`Element::window_handle`]) come to
    /// `f` instead of going further out. Its own drag ([`Element::on_drag`])
    /// moves the window, so no press on its content starts it: `f` hands it
    /// the press of a handle with [`EventCx::drag_press`].
    #[must_use]
    pub fn on_window_request(
        mut self,
        f: impl Fn(WindowRequest, &mut EventCx<'_>) + 'static,
    ) -> Self {
        self.handlers_mut().window = Some(Rc::new(f));
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Render, TestHost, ViewContext, div};
    use livspeil_ui_layout::Size;

    struct V;

    impl Render for V {
        fn render(&mut self, _cx: &mut ViewContext<'_, Self>) -> Element {
            div()
                .key("bar")
                .size(300.0, 28.0)
                .window_handle()
                .child(div().key("label").size(50.0, 28.0))
                .child(div().key("button").size(50.0, 28.0).on_click(|_, _| {}))
        }
    }

    fn host() -> TestHost {
        let mut app = App::new();
        let v = app.new_view(V);
        app.set_root(v);
        let mut host = TestHost::new(app, Size::new(300.0, 100.0));
        host.run_until_idle(10);
        host
    }

    #[test]
    fn press_drags_double_press_zooms() {
        let mut h = host();
        assert!(h.app.take_window_requests().is_empty());
        h.click(200.0, 10.0);
        assert_eq!(h.app.take_window_requests(), vec![WindowRequest::Drag]);
        h.advance(Duration::from_millis(100));
        h.click(201.0, 10.0);
        assert_eq!(h.app.take_window_requests(), vec![WindowRequest::Zoom]);
        // Long after: a plain drag again.
        h.advance(Duration::from_millis(600));
        h.click(201.0, 10.0);
        assert_eq!(h.app.take_window_requests(), vec![WindowRequest::Drag]);
        assert!(!h.app.needs_frame());
    }

    #[test]
    fn passive_children_drag_controls_do_not() {
        let mut h = host();
        h.click(20.0, 10.0); // label: passive
        assert_eq!(h.app.take_window_requests(), vec![WindowRequest::Drag]);
        h.advance(Duration::from_millis(600));
        h.click(70.0, 10.0); // button: handles clicks
        assert!(h.app.take_window_requests().is_empty());
    }

    /// A frame around content with a handle band and a button in it, as a
    /// desktop draws one around an app (D126): what the frame heard.
    #[derive(Default)]
    struct Heard {
        requests: Vec<WindowRequest>,
        drags: Vec<crate::DragPhase>,
        content_drags: usize,
    }

    struct Framed(Rc<std::cell::RefCell<Heard>>);

    impl Render for Framed {
        fn render(&mut self, _cx: &mut ViewContext<'_, Self>) -> Element {
            let (heard, dragged, content) = (self.0.clone(), self.0.clone(), self.0.clone());
            let band = div()
                .key("band")
                .size(300.0, 28.0)
                .window_handle()
                .child(div().key("label").size(50.0, 28.0))
                .child(div().key("button").size(50.0, 28.0).on_click(|_, _| {}));
            let body = div()
                .key("body")
                .size(300.0, 72.0)
                .on_drag(move |_, _| content.borrow_mut().content_drags += 1);
            div()
                .key("frame")
                .flex_col()
                .size(300.0, 100.0)
                .on_window_request(move |request, cx| {
                    heard.borrow_mut().requests.push(request);
                    if request == WindowRequest::Drag {
                        cx.drag_press();
                    }
                })
                .on_drag(move |ev, _| dragged.borrow_mut().drags.push(ev.phase))
                .child(
                    div()
                        .key("content")
                        .flex_col()
                        .child(band)
                        .child(div().key("plain").size(300.0, 0.0)),
                )
                .child(body)
        }
    }

    fn framed() -> (TestHost, Rc<std::cell::RefCell<Heard>>) {
        let heard = Rc::new(std::cell::RefCell::new(Heard::default()));
        let mut app = App::new();
        let v = app.new_view(Framed(heard.clone()));
        app.set_root(v);
        let mut host = TestHost::new(app, Size::new(300.0, 100.0));
        host.run_until_idle(10);
        (host, heard)
    }

    #[test]
    fn a_handle_in_a_window_moves_that_window_not_the_host() {
        use crate::DragPhase;
        let (mut h, heard) = framed();
        h.drag(Point::new(200.0, 10.0), Point::new(240.0, 30.0), 4);
        assert!(h.app.take_window_requests().is_empty(), "the host heard");
        let seen = heard.borrow();
        assert_eq!(seen.requests, vec![WindowRequest::Drag]);
        assert_eq!(seen.drags.first(), Some(&DragPhase::Start));
        assert_eq!(seen.drags.last(), Some(&DragPhase::End));
    }

    #[test]
    fn a_window_drag_starts_only_on_a_handle_s_empty_space() {
        let (mut h, heard) = framed();
        // The content below the band keeps its own drag.
        h.drag(Point::new(100.0, 60.0), Point::new(150.0, 90.0), 4);
        // A control in the band keeps its press.
        h.advance(Duration::from_millis(600));
        h.drag(Point::new(70.0, 10.0), Point::new(120.0, 20.0), 4);
        let seen = heard.borrow();
        assert!(seen.content_drags > 0, "the content lost its drag");
        assert!(seen.drags.is_empty(), "the window moved: {:?}", seen.drags);
        assert!(seen.requests.is_empty());
    }

    #[test]
    fn a_double_press_on_a_handle_zooms_its_window() {
        let (mut h, heard) = framed();
        h.click(20.0, 10.0);
        h.advance(Duration::from_millis(100));
        h.click(21.0, 10.0);
        assert_eq!(
            heard.borrow().requests,
            vec![WindowRequest::Drag, WindowRequest::Zoom]
        );
        assert!(h.app.take_window_requests().is_empty());
    }
}
