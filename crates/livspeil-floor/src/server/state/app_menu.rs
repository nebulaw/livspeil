// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Where a window's menus are ([`MenuPlace`]). The app has them on the session
//! bus and may say at which address, with KDE's `org_kde_kwin_appmenu` (Qt,
//! Firefox). One that does not (Electron), and an X11 app, registers them
//! there, which the Floor cannot see: it says whose window this is.
//!
//! The protocol is always offered. By itself it makes no app give its menus
//! away: they do that when the bus has a desktop to show them.
//!
//! Its state applies at once, not with a commit. An app may give a surface its
//! address before the surface is a window, so the surface keeps it; Live hears
//! of it once the window is open, and then of each change.

use std::sync::Mutex;

use smithay::{
    reexports::wayland_server::{
        Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New, Resource, Weak,
        backend::{ClientId, ObjectId},
        protocol::wl_surface::WlSurface,
    },
    wayland::compositor::with_states,
};
use wayland_protocols_plasma::appmenu::server::{
    org_kde_kwin_appmenu::{self, OrgKdeKwinAppmenu},
    org_kde_kwin_appmenu_manager::{self, OrgKdeKwinAppmenuManager},
};

use super::{FromFloor, MenuPlace, Process, ServerState, Window};

/// The longest name the bus has, in bytes. A path has no limit of its own
/// there, and gets the same here.
const LONGEST: usize = 255;

/// Let apps say where their menus are.
pub(super) fn offer(dh: &DisplayHandle) {
    dh.create_global::<ServerState, OrgKdeKwinAppmenuManager, ()>(2, ());
}

/// What a surface keeps: the last object made for it, and the place that one
/// gave.
type Said = Option<(ObjectId, Option<MenuPlace>)>;

#[derive(Default)]
struct SurfaceMenu(Mutex<Said>);

/// Change what `surface` keeps.
fn with_menu<T>(surface: &WlSurface, f: impl FnOnce(&mut Said) -> T) -> T {
    with_states(surface, |states| {
        states
            .data_map
            .insert_if_missing_threadsafe(SurfaceMenu::default);
        match states.data_map.get::<SurfaceMenu>() {
            Some(menu) => f(&mut menu.0.lock().unwrap_or_else(|e| e.into_inner())),
            // Put there just now.
            None => f(&mut None),
        }
    })
}

/// The address, unless a part of it is empty or too long.
fn address(service: String, path: String) -> Option<MenuPlace> {
    let fits = |text: &str| (1..=LONGEST).contains(&text.len());
    (fits(&service) && fits(&path)).then_some(MenuPlace::Address { service, path })
}

/// Where the menus of `w` are to be looked for.
fn place(w: &Window) -> Option<MenuPlace> {
    let process = w.process.map(Process::pid);
    if let Some(x) = w.x11() {
        let window = x.window_id();
        return Some(MenuPlace::X11 { window, process });
    }
    let said = w.surface.as_ref().and_then(|surface| {
        with_menu(surface, |said| said.as_ref().and_then(|(_, at)| at.clone()))
    });
    said.or(process.map(MenuPlace::Process))
}

impl ServerState {
    /// Tell Live where the menus of window `index` are, if that is not what
    /// it was last told. Only an open window with a frame is told.
    pub(super) fn sync_menu(&mut self, index: usize) {
        let w = &mut self.windows[index];
        if !w.mapped || w.overlay || w.layer.is_some() {
            return;
        }
        let menu = place(w);
        if menu != w.menu {
            w.menu.clone_from(&menu);
            self.out.send(FromFloor::Menu { window: w.id, menu });
        }
    }

    /// `object` says that the menus of its surface are at `menu` now. An
    /// object that another has replaced has no say.
    fn set_menu(&mut self, object: &ObjectId, surface: &Weak<WlSurface>, menu: Option<MenuPlace>) {
        let Ok(surface) = surface.upgrade() else {
            return;
        };
        let taken = with_menu(&surface, |kept| match kept {
            Some((by, at)) if by == object => {
                *at = menu;
                true
            }
            _ => false,
        });
        if let Some(index) = self.index_of(&surface).filter(|_| taken) {
            self.sync_menu(index);
        }
    }
}

impl GlobalDispatch<OrgKdeKwinAppmenuManager, ()> for ServerState {
    fn bind(
        _state: &mut Self,
        _dh: &DisplayHandle,
        _client: &Client,
        resource: New<OrgKdeKwinAppmenuManager>,
        _global: &(),
        data_init: &mut DataInit<'_, Self>,
    ) {
        data_init.init(resource, ());
    }
}

impl Dispatch<OrgKdeKwinAppmenuManager, ()> for ServerState {
    fn request(
        state: &mut Self,
        _client: &Client,
        _manager: &OrgKdeKwinAppmenuManager,
        request: org_kde_kwin_appmenu_manager::Request,
        _data: &(),
        _dh: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        let org_kde_kwin_appmenu_manager::Request::Create { id, surface } = request else {
            return;
        };
        let object = data_init.init(id, surface.downgrade());
        with_menu(&surface, |menu| *menu = Some((object.id(), None)));
        if let Some(index) = state.index_of(&surface) {
            state.sync_menu(index);
        }
    }
}

impl Dispatch<OrgKdeKwinAppmenu, Weak<WlSurface>> for ServerState {
    fn request(
        state: &mut Self,
        _client: &Client,
        object: &OrgKdeKwinAppmenu,
        request: org_kde_kwin_appmenu::Request,
        surface: &Weak<WlSurface>,
        _dh: &DisplayHandle,
        _data_init: &mut DataInit<'_, Self>,
    ) {
        if let org_kde_kwin_appmenu::Request::SetAddress {
            service_name,
            object_path,
        } = request
        {
            let menu = address(service_name, object_path);
            state.set_menu(&object.id(), surface, menu);
        }
    }

    fn destroyed(
        state: &mut Self,
        _client: ClientId,
        object: &OrgKdeKwinAppmenu,
        surface: &Weak<WlSurface>,
    ) {
        state.set_menu(&object.id(), surface, None);
    }
}
