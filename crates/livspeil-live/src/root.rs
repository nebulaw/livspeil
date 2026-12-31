// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Live's root, above the desktop and everything that opens over it: every
//! key passes here first, whatever has the keyboard.
//!
//! - **A key of the desktop's is taken here**, before a menu, the launcher or
//!   a text field sees it: what is open closes as for a press beside it, the
//!   desktop has the keyboard again, and the key does what it does.
//! - **Unless what has the keyboard claims every key**
//!   (`Element::claims_keys`): a field recording a shortcut must be able to
//!   take any, the desktop's own too.
//! - **A key let go is told to the apps' side**, whoever has the keyboard: a
//!   key down when an app loses it must not be down when it has it again.
//! - Any other key goes where the keyboard is.

use std::cell::Cell;
use std::rc::Rc;

use livspeil_shell::Shell;
use livspeil_ui_core::{
    App, Element, EventCx, KeyEvent, Model, Phase, Render, View, ViewContext, div,
};
use livspeil_ui_widgets::Env;

use crate::keys;
use crate::live::{Live, show_launcher};
use crate::mode::ModeView;

/// Who takes the desktop's keys, and what they close.
#[derive(Clone)]
pub(crate) struct Keys {
    /// Where menus and the launcher open.
    pub(crate) env: Env,
    pub(crate) shell: Shell,
    pub(crate) live: Model<Live>,
    pub(crate) modes: View<ModeView>,
    /// Whether the last key pressed was a held one's repeat.
    pub(crate) repeat: Rc<Cell<bool>>,
}

/// The app's root view.
pub(crate) struct LiveRoot {
    content: Box<dyn Fn() -> Element>,
    keys: Keys,
}

impl LiveRoot {
    /// The root above `content`, which holds the desktop and what opens over
    /// it.
    pub(crate) fn new<V: Render>(content: View<V>, keys: Keys) -> Self {
        LiveRoot {
            content: Box::new(move || Element::view(&content)),
            keys,
        }
    }
}

impl Keys {
    fn key(&self, ev: &KeyEvent, cx: &mut EventCx<'_>) {
        self.modes.read(cx).record_key(ev);
        if !ev.pressed {
            self.live.update(cx, |l, _| l.key_released(ev));
            return;
        }
        self.repeat.set(ev.repeat);
        if cx.keys_claimed() {
            return;
        }
        let Some(action) = keys::live_action(cx, ev) else {
            return;
        };
        if keys::is_debug_tool(action) && !self.modes.read(cx).is_debug() {
            return;
        }
        if self.is_locked(cx) && !keys::is_debug_action(action) {
            return;
        }
        cx.stop_propagation();
        if !ev.repeat || cx.action_repeats(action) {
            self.take(action, cx);
        }
    }

    /// Whether the Debug mode keeps the desktop's keys from the desktop.
    fn is_locked(&self, app: &App) -> bool {
        self.live.read(app).keys_locked() || self.modes.read(app).input_locked(app)
    }

    /// Do `action`, on the desktop: not on what was open over it.
    fn take(&self, action: &'static str, app: &mut App) {
        let board_was_open = self.shell.shows_board(app);
        let launcher_was_open = show_launcher(app, self.live, self.shell, false);
        self.live.update(app, |l, _| l.close_menus());
        self.env.dismiss_popups(app);
        if let Some(desktop) = app.find("desktop") {
            self.env.focus(app, desktop);
        }
        // The key that opened the launcher closes it, and the one that closes
        // a window closes what is in front of the windows.
        if launcher_was_open && matches!(action, keys::LAUNCHER | keys::CLOSE) {
            return;
        }
        if board_was_open && action == keys::CLOSE {
            return;
        }
        app.dispatch_action(action);
    }
}

impl Render for LiveRoot {
    fn render(&mut self, cx: &mut ViewContext<'_, Self>) -> Element {
        let viewport = cx.viewport();
        let keys = self.keys.clone();
        div()
            .name("live-root")
            .size(viewport.width, viewport.height)
            .on_key(Phase::Capture, move |ev, cx| keys.key(ev, cx))
            .child((self.content)())
    }
}
