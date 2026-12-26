// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: MPL-2.0

//! Holding the pointer for the app (pointer lock and confinement), and
//! the raw motion a host delivers meanwhile: mouse look in a game, a 3D
//! view turned by the mouse, a nested desktop whose client locked the
//! pointer.
//!
//! The app asks with [`App::grab_pointer`]: [`PointerGrab::Locked`] keeps
//! the pointer where it is and hides it, [`PointerGrab::Confined`] keeps
//! it inside the window. The request is state, like the window title: a
//! host reads [`App::pointer_grab`] after dispatching input and after
//! waking the app, and holds the pointer while its window has the
//! keyboard focus (a request made without the focus waits for it). Where
//! the platform has only one of the two modes the host uses the other.
//!
//! While it holds the pointer the host delivers the device's motion as
//! [`GrabEvent::Motion`] ([`InputEvent::Grab`](crate::InputEvent::Grab)),
//! to the deepest element on the focused path with an
//! [`Element::on_grab`] handler. Pointer events go on as before (a locked
//! pointer does not move, so there are none; a confined one moves as
//! usual) and keys are not touched. When the window loses the keyboard
//! focus the host lets the pointer go, the request ends (it is
//! [`PointerGrab::Free`] again) and the handler hears [`GrabEvent::Ended`];
//! the app asks again when it wants the pointer back. Releasing it is
//! asking for [`PointerGrab::Free`]. With nobody asking, a host does
//! nothing of this: no grab, no raw motion.

use std::rc::Rc;
use std::time::Duration;

use livspeil_ui_layout::Vec2;

use crate::app::{App, EventCx};
use crate::element::{Element, ElementId};

/// How the app wants the pointer held.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum PointerGrab {
    /// Not held: the pointer moves freely (the default).
    #[default]
    Free,
    /// Locked where it is and hidden; only raw motion arrives.
    Locked,
    /// Kept inside the window; it moves and raw motion arrives too.
    Confined,
}

/// The device's motion while the pointer is held.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RawMotion {
    /// How far it moved, as the platform reports it: on Linux (Wayland,
    /// X11) in logical pixels before pointer acceleration. Positive is
    /// right and down.
    pub delta: Vec2,
    /// Host timestamp (monotonic).
    pub time: Duration,
}

/// What the host tells the app while it holds the pointer for it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum GrabEvent {
    /// The pointing device moved.
    Motion(RawMotion),
    /// The host let the pointer go without being asked (the window lost
    /// the keyboard focus): the request is [`PointerGrab::Free`] again.
    Ended,
}

pub(crate) type GrabHandler = Rc<dyn Fn(&GrabEvent, &mut EventCx<'_>)>;

/// The app's request, in the state slot of id 0 (see `platform.rs`), a
/// type of its own.
#[derive(Debug, Default)]
struct GrabState(PointerGrab);

const SLOT: ElementId = ElementId(0);

impl App {
    /// Ask the host to hold the pointer as `grab` says (see the module
    /// docs), or with [`PointerGrab::Free`] to let it go.
    pub fn grab_pointer(&mut self, grab: PointerGrab) {
        self.element_state_mut::<GrabState>(SLOT).0 = grab;
        self.notify(crate::app::POINTER);
    }

    /// How the app asked for the pointer to be held (hosts read it).
    #[must_use]
    pub fn pointer_grab(&self) -> PointerGrab {
        self.element_state::<GrabState>(SLOT)
            .map_or(PointerGrab::Free, |s| s.0)
    }
}

impl Element {
    /// Handle the host's [`GrabEvent`]s while the pointer is held for the
    /// app (focused path, bubble: the deepest handler gets them).
    #[must_use]
    pub fn on_grab(mut self, f: impl Fn(&GrabEvent, &mut EventCx<'_>) + 'static) -> Self {
        self.handlers_mut().grab = Some(Rc::new(f));
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{InputEvent, Render, TestHost, ViewContext, div};
    use livspeil_ui_layout::Size;
    use std::cell::RefCell;

    struct V(Rc<RefCell<Vec<GrabEvent>>>);

    impl Render for V {
        fn render(&mut self, _cx: &mut ViewContext<'_, Self>) -> Element {
            let seen = self.0.clone();
            div()
                .key("root")
                .size(300.0, 200.0)
                .on_grab(move |ev, _| seen.borrow_mut().push(*ev))
                .child(div().key("child").size(50.0, 50.0).focusable())
        }
    }

    #[test]
    fn the_request_is_state_and_ending_it_frees_the_pointer() {
        let seen = Rc::new(RefCell::new(Vec::new()));
        let mut app = App::new();
        let v = app.new_view(V(seen.clone()));
        app.set_root(v);
        let mut host = TestHost::new(app, Size::new(300.0, 200.0));
        host.run_until_idle(10);
        assert_eq!(host.app.pointer_grab(), PointerGrab::Free);
        host.app.grab_pointer(PointerGrab::Locked);
        assert_eq!(host.app.pointer_grab(), PointerGrab::Locked);
        assert!(!host.app.needs_frame(), "a side channel: no frame");
        // Motion reaches the handler from the focused child, bubbling.
        let child = host.app.find("child").expect("child");
        host.app.focus(child);
        let motion = RawMotion {
            delta: Vec2::new(3.0, -1.5),
            time: Duration::from_millis(5),
        };
        host.app
            .dispatch(InputEvent::Grab(GrabEvent::Motion(motion)));
        host.app.dispatch(InputEvent::Grab(GrabEvent::Ended));
        assert_eq!(
            *seen.borrow(),
            [GrabEvent::Motion(motion), GrabEvent::Ended]
        );
        assert_eq!(host.app.pointer_grab(), PointerGrab::Free);
    }
}
