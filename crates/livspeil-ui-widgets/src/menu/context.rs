// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: MPL-2.0

//! Context menus.

use std::rc::Rc;

use livspeil_ui_core::{Element, MouseButton, PointerKind};

use super::popup::{Take, open_with};
use super::{Menu, MenuAnchor};
use crate::env::Env;
use crate::keymap::actions;

/// Context menus: secondary click (or Shift+F10 / the `menu.context`
/// action while focused) opens a menu at the pointer (or the element's
/// center), kept on screen.
#[derive(Clone, Debug)]
pub struct ContextMenu {
    menu: Rc<Menu>,
}

impl ContextMenu {
    /// A context menu.
    #[must_use]
    pub fn new(menu: Menu) -> Self {
        ContextMenu {
            menu: Rc::new(menu),
        }
    }

    /// Attach to `el`.
    #[must_use]
    pub fn attach(self, env: &Env, el: Element) -> Element {
        let (env1, env2) = (env.clone(), env.clone());
        let (m1, m2) = (self.menu.clone(), self.menu);
        el.on_pointer_down(move |ev, cx| {
            if ev.kind == PointerKind::Down(MouseButton::Right) {
                open_with(
                    &env1,
                    cx,
                    m1.clone(),
                    MenuAnchor::Point(ev.position),
                    None,
                    Take::Focus,
                );
                cx.stop_propagation();
            }
        })
        .on_action(actions::CONTEXT_MENU, move |cx| {
            let id = cx.element_id();
            let at = cx.visual_bounds(id).unwrap_or_else(|| cx.bounds()).center();
            open_with(
                &env2,
                cx,
                m2.clone(),
                MenuAnchor::Point(at),
                None,
                Take::FirstItem,
            );
        })
    }
}
