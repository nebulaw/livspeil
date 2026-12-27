// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Saying where the window's menus are (`org_kde_kwin_appmenu`).

use smithay_client_toolkit::shell::WaylandSurface;
use wayland_client::{Connection, Dispatch, QueueHandle, globals::GlobalList};
use wayland_protocols_plasma::appmenu::client::{
    org_kde_kwin_appmenu::{self, OrgKdeKwinAppmenu},
    org_kde_kwin_appmenu_manager::{self, OrgKdeKwinAppmenuManager},
};

use super::TestClient;

/// The global, and the objects made for the window, oldest first.
pub(super) struct Menus {
    manager: OrgKdeKwinAppmenuManager,
    made: Vec<OrgKdeKwinAppmenu>,
}

impl Menus {
    pub(super) fn bind(globals: &GlobalList, qh: &QueueHandle<TestClient>) -> Option<Self> {
        let manager = globals.bind(qh, 1..=2, ()).ok()?;
        Some(Self {
            manager,
            made: Vec::new(),
        })
    }
}

impl TestClient {
    /// Make a new object for the window's menus; false when the server does
    /// not offer to show them.
    pub fn add_menu(&mut self, qh: &QueueHandle<Self>) -> bool {
        let Some(menus) = &mut self.menus else {
            return false;
        };
        let surface = self.window.wl_surface();
        menus.made.push(menus.manager.create(surface, qh, ()));
        true
    }

    /// Give the address by the object made `nth`.
    pub fn set_menu(&self, nth: usize, service: &str, path: &str) {
        if let Some(menu) = self.menus.as_ref().and_then(|m| m.made.get(nth)) {
            menu.set_address(service.to_owned(), path.to_owned());
        }
    }

    /// Take the object made `nth` back; those after it move up.
    pub fn remove_menu(&mut self, nth: usize) {
        if let Some(menus) = &mut self.menus
            && nth < menus.made.len()
        {
            menus.made.remove(nth).release();
        }
    }
}

impl Dispatch<OrgKdeKwinAppmenuManager, ()> for TestClient {
    fn event(
        _: &mut Self,
        _: &OrgKdeKwinAppmenuManager,
        _: org_kde_kwin_appmenu_manager::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<OrgKdeKwinAppmenu, ()> for TestClient {
    fn event(
        _: &mut Self,
        _: &OrgKdeKwinAppmenu,
        _: org_kde_kwin_appmenu::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}
