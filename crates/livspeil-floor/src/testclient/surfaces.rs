// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Window geometry, popups and subsurfaces of the fixture.

#[allow(clippy::wildcard_imports)]
use super::*;

impl TestClient {
    /// Set the window geometry (the part of the surface that is the
    /// window), applied with the next commit.
    pub fn set_geometry(&self, x: u32, y: u32, width: u32, height: u32) {
        use smithay_client_toolkit::shell::xdg::XdgSurface;
        self.window.set_window_geometry(x, y, width, height);
    }

    /// Draw popups with a shadow margin `(x, y)` on each side, outside
    /// their window geometry (GTK menus draw their own shadows).
    pub fn popup_shadow(&mut self, margin: (i32, i32)) {
        self.popup_shadow = margin;
    }

    /// Make popups commit empty with a frame callback on their configure
    /// and draw only when it is answered, as Firefox's menus do.
    pub fn popup_waits_for_frame(&mut self, wait: bool) {
        self.popup_waits_for_frame = wait;
    }

    /// Draw the fixture's popup again, in `bgra`, at its configured size
    /// (a menu painting its content after a first frame). False when it
    /// has none.
    pub fn redraw_popup(&mut self, qh: &QueueHandle<TestClient>, bgra: [u8; 4]) -> bool {
        self.popup_colour = bgra;
        match (self.popup.clone(), self.popup_size) {
            (Some(popup), Some(size)) => {
                self.draw_popup(qh, &popup, size);
                true
            }
            _ => false,
        }
    }

    /// Redraw at once on a configure when no frame is waiting for its
    /// callback, as GTK and Firefox do, instead of on the next callback.
    pub fn redraw_on_configure(&mut self, eager: bool) {
        self.eager = eager;
    }

    /// The largest size the window can have, from its next commit on.
    pub fn set_max_size(&self, size: (u32, u32)) {
        self.window.set_max_size(Some(size));
    }

    /// Create a submenu: an XDG popup whose parent is the last submenu (the
    /// fixture's popup for the first), placed at `offset` from its parent's
    /// geometry, drawn in shared memory in its depth's colour
    /// ([`super::submenu_colour`]) when its initial configure arrives. None
    /// without a popup.
    pub fn create_submenu(
        &mut self,
        qh: &QueueHandle<TestClient>,
        size: (u32, u32),
        offset: (i32, i32),
    ) -> Option<wl_surface::WlSurface> {
        let parent = match self.submenus.last() {
            Some(last) => last.xdg_surface().clone(),
            None => self.popup.as_ref()?.xdg_surface().clone(),
        };
        let positioner = XdgPositioner::new(&self.xdg_shell).ok()?;
        positioner.set_size(size.0 as i32, size.1 as i32);
        positioner.set_anchor_rect(0, 0, 1, 1);
        positioner.set_anchor(xdg_positioner::Anchor::TopLeft);
        positioner.set_gravity(xdg_positioner::Gravity::BottomRight);
        positioner.set_offset(offset.0, offset.1);
        let submenu =
            Popup::new(&parent, &positioner, qh, &self.compositor, &self.xdg_shell).ok()?;
        let surface = submenu.wl_surface().clone();
        self.submenus.push(submenu);
        Some(surface)
    }

    pub(super) fn submenu_depth(&self, popup: &Popup) -> Option<usize> {
        self.submenus
            .iter()
            .position(|submenu| submenu.wl_surface() == popup.wl_surface())
    }

    pub(super) fn draw_submenu(
        &mut self,
        qh: &QueueHandle<Self>,
        popup: &Popup,
        depth: usize,
        size: (i32, i32),
    ) {
        let Ok((buffer, canvas)) =
            self.pool
                .create_buffer(size.0, size.1, size.0 * 4, wl_shm::Format::Argb8888)
        else {
            return;
        };
        for px in canvas.as_chunks_mut::<4>().0 {
            *px = super::submenu_colour(depth);
        }
        let surface = popup.wl_surface();
        surface.damage_buffer(0, 0, size.0, size.1);
        if buffer.attach_to(surface).is_ok() {
            surface.frame(qh, surface.clone());
            surface.commit();
            self.submenus_configured += 1;
        }
    }

    /// The fixture's popup surface, to give it subsurfaces (GTK and
    /// Firefox draw a menu's content in one).
    #[must_use]
    pub fn popup_surface(&self) -> Option<wl_surface::WlSurface> {
        self.popup.as_ref().map(|popup| popup.wl_surface().clone())
    }

    /// The server said `surface` entered or left the output.
    pub(super) fn told_output(&mut self, surface: &wl_surface::WlSurface, entered: bool) {
        let popup = self
            .popup
            .as_ref()
            .is_some_and(|popup| popup.wl_surface() == surface);
        self.outputs_told.push(OutputTold {
            surface: surface.id(),
            entered,
            drawn: if popup {
                self.popup_configured
            } else {
                self.frames_drawn > 0
            },
        });
    }

    /// The window's surface.
    #[must_use]
    pub fn window_surface(&self) -> wl_surface::WlSurface {
        self.window.wl_surface().clone()
    }

    /// Another surface, with no role (its pictures are not shown).
    pub fn create_surface(&self, qh: &QueueHandle<TestClient>) -> wl_surface::WlSurface {
        self.compositor.create_surface(qh)
    }

    /// Create an XDG popup anchored to the window and draw a small SHM menu
    /// when its initial configure arrives.
    pub fn create_popup(
        &mut self,
        qh: &QueueHandle<TestClient>,
        size: (u32, u32),
        offset: (i32, i32),
    ) -> Option<wl_surface::WlSurface> {
        self.create_popup_with_constraints(
            qh,
            size,
            offset,
            xdg_positioner::ConstraintAdjustment::empty(),
        )
    }

    /// Create a popup with explicit xdg-positioner constraint adjustments.
    pub fn create_popup_with_constraints(
        &mut self,
        qh: &QueueHandle<TestClient>,
        size: (u32, u32),
        offset: (i32, i32),
        adjustment: xdg_positioner::ConstraintAdjustment,
    ) -> Option<wl_surface::WlSurface> {
        let surface = self.compositor.create_surface(qh);
        self.create_popup_on(qh, surface, size, offset, adjustment, false, None)
    }

    /// Create a popup that takes an explicit grab with the press `serial`
    /// before its initial commit, in the order xdg-shell requires and GTK
    /// uses (a grab after the popup committed is refused).
    pub fn create_grabbing_popup(
        &mut self,
        qh: &QueueHandle<TestClient>,
        size: (u32, u32),
        offset: (i32, i32),
        serial: u32,
    ) -> Option<wl_surface::WlSurface> {
        let surface = self.compositor.create_surface(qh);
        self.create_popup_on(
            qh,
            surface,
            size,
            offset,
            xdg_positioner::ConstraintAdjustment::empty(),
            false,
            Some(serial),
        )
    }

    /// Create a popup that asks to be reconfigured when its constraint target
    /// changes, such as after an output resize.
    pub fn create_reactive_popup_with_constraints(
        &mut self,
        qh: &QueueHandle<TestClient>,
        size: (u32, u32),
        offset: (i32, i32),
        adjustment: xdg_positioner::ConstraintAdjustment,
    ) -> Option<wl_surface::WlSurface> {
        let surface = self.compositor.create_surface(qh);
        self.create_popup_on(qh, surface, size, offset, adjustment, true, None)
    }

    /// Make `surface`, whose menu role was destroyed
    /// ([`TestClient::drop_popup_role`]), a menu again.
    pub fn recreate_popup(
        &mut self,
        qh: &QueueHandle<TestClient>,
        surface: &wl_surface::WlSurface,
        size: (u32, u32),
        offset: (i32, i32),
    ) -> Option<wl_surface::WlSurface> {
        // xdg-shell takes a surface with no buffer only.
        surface.attach(None, 0, 0);
        surface.commit();
        self.create_popup_on(
            qh,
            surface.clone(),
            size,
            offset,
            xdg_positioner::ConstraintAdjustment::empty(),
            false,
            None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn create_popup_on(
        &mut self,
        qh: &QueueHandle<TestClient>,
        surface: wl_surface::WlSurface,
        size: (u32, u32),
        offset: (i32, i32),
        adjustment: xdg_positioner::ConstraintAdjustment,
        reactive: bool,
        grab: Option<u32>,
    ) -> Option<wl_surface::WlSurface> {
        let positioner = XdgPositioner::new(&self.xdg_shell).ok()?;
        positioner.set_size(size.0 as i32, size.1 as i32);
        positioner.set_anchor_rect(0, 0, 1, 1);
        positioner.set_anchor(xdg_positioner::Anchor::TopLeft);
        positioner.set_gravity(xdg_positioner::Gravity::BottomRight);
        positioner.set_offset(offset.0, offset.1);
        positioner.set_constraint_adjustment(adjustment);
        if reactive {
            positioner.set_reactive();
        }
        // The initial commit comes after the grab, if any.
        let popup = Popup::from_surface(
            Some(self.window.xdg_surface()),
            &positioner,
            qh,
            surface,
            &self.xdg_shell,
        )
        .ok()?;
        if let (Some(serial), Some(seat)) = (grab, self.seat.as_ref()) {
            popup.xdg_popup().grab(seat, serial);
        }
        popup.wl_surface().commit();
        let surface = popup.wl_surface().clone();
        self.popup_configured = false;
        self.popup = Some(popup);
        Some(surface)
    }

    /// Destroy the menu's `xdg_popup` and `xdg_surface` and keep its
    /// `wl_surface`, which is returned.
    pub fn drop_popup_role(&mut self) -> Option<wl_surface::WlSurface> {
        let popup = self.popup.take()?;
        popup.xdg_popup().destroy();
        popup.xdg_surface().destroy();
        let surface = popup.wl_surface().clone();
        self.roleless_popups.push(popup);
        Some(surface)
    }

    /// Destroy the menu's `wl_surface` before its role, out of the order
    /// xdg-shell asks for.
    pub fn destroy_popup_surface_first(&mut self) {
        if let Some(popup) = self.popup.take() {
            popup.wl_surface().destroy();
        }
    }

    /// Open one more menu of the window, never drawn or closed.
    pub fn leak_popup(&mut self, qh: &QueueHandle<TestClient>, size: (i32, i32), at: (i32, i32)) {
        use smithay_client_toolkit::shell::xdg::XdgSurface;
        let Ok(positioner) = XdgPositioner::new(&self.xdg_shell) else {
            return;
        };
        positioner.set_size(size.0, size.1);
        positioner.set_anchor_rect(0, 0, 1, 1);
        positioner.set_offset(at.0, at.1);
        let parent = self.window.xdg_surface();
        let popup = Popup::new(parent, &positioner, qh, &self.compositor, &self.xdg_shell);
        self.leaked_popups.extend(popup);
    }

    /// Destroy the fixture's popup role and surface.
    pub fn destroy_popup(&mut self) {
        self.popup.take();
    }

    /// Request an explicit grab for the fixture's popup.
    pub fn grab_popup(&self, serial: u32) -> bool {
        let (Some(popup), Some(seat)) = (self.popup.as_ref(), self.seat.as_ref()) else {
            return false;
        };
        popup.xdg_popup().grab(seat, serial);
        true
    }

    /// Request an explicit grab from the popup's configure callback, after
    /// its initial commit: too late for xdg-shell (a hostile or sloppy
    /// client), so the compositor refuses it. Grab in time with
    /// [`TestClient::create_grabbing_popup`].
    pub fn grab_popup_on_configure(&mut self, serial: u32) -> bool {
        if self.popup.is_none() {
            return false;
        }
        self.popup_grab_on_configure = Some(serial);
        true
    }

    /// Request a reactive popup reposition.
    pub fn reposition_popup(&mut self, offset: (i32, i32), token: u32) -> bool {
        let Some(popup) = self.popup.as_ref() else {
            return false;
        };
        let Some(((_, _), (width, height))) = self.popup_geometry else {
            return false;
        };
        let Ok(positioner) = XdgPositioner::new(&self.xdg_shell) else {
            return false;
        };
        positioner.set_size(width, height);
        positioner.set_anchor_rect(0, 0, 1, 1);
        positioner.set_anchor(xdg_positioner::Anchor::TopLeft);
        positioner.set_gravity(xdg_positioner::Gravity::BottomRight);
        positioner.set_offset(offset.0, offset.1);
        positioner.set_reactive();
        popup.reposition(&positioner, token);
        true
    }

    /// Create one desynchronized SHM subsurface below the test window.
    pub fn create_subsurface(
        &mut self,
        qh: &QueueHandle<TestClient>,
        offset: (i32, i32),
    ) -> Option<wl_surface::WlSurface> {
        let parent = self.window.wl_surface().clone();
        self.create_subsurface_of(qh, &parent, offset)
    }

    /// Create one synchronized SHM subsurface below the test window.
    pub fn create_synchronized_subsurface(
        &mut self,
        qh: &QueueHandle<TestClient>,
        offset: (i32, i32),
    ) -> Option<wl_surface::WlSurface> {
        let parent = self.window.wl_surface().clone();
        self.create_synchronized_subsurface_of(qh, &parent, offset)
    }

    /// Create one desynchronized SHM subsurface below `parent`.
    pub fn create_subsurface_of(
        &mut self,
        qh: &QueueHandle<TestClient>,
        parent: &wl_surface::WlSurface,
        offset: (i32, i32),
    ) -> Option<wl_surface::WlSurface> {
        self.create_subsurface_of_mode(qh, parent, offset, true)
    }

    /// Create one synchronized SHM subsurface below `parent`.
    pub fn create_synchronized_subsurface_of(
        &mut self,
        qh: &QueueHandle<TestClient>,
        parent: &wl_surface::WlSurface,
        offset: (i32, i32),
    ) -> Option<wl_surface::WlSurface> {
        self.create_subsurface_of_mode(qh, parent, offset, false)
    }

    pub(super) fn create_subsurface_of_mode(
        &mut self,
        qh: &QueueHandle<TestClient>,
        parent: &wl_surface::WlSurface,
        offset: (i32, i32),
        desynchronized: bool,
    ) -> Option<wl_surface::WlSurface> {
        let manager = self.subcompositor.as_ref()?;
        let child = self.compositor.create_surface(qh);
        let subsurface = manager.get_subsurface(&child, parent, qh, ());
        subsurface.set_position(offset.0, offset.1);
        if desynchronized {
            subsurface.set_desync();
        }
        self.subsurfaces.push((child.clone(), subsurface));
        Some(child)
    }

    /// Attach a small SHM buffer to the fixture's subsurface and commit it.
    pub fn draw_subsurface(
        &mut self,
        child: &wl_surface::WlSurface,
        qh: &QueueHandle<TestClient>,
        size: (u32, u32),
        grey: u8,
    ) {
        let (width, height) = size;
        let Ok((buffer, canvas)) = self.pool.create_buffer(
            width as i32,
            height as i32,
            width as i32 * 4,
            wl_shm::Format::Argb8888,
        ) else {
            return;
        };
        for px in canvas.as_chunks_mut::<4>().0 {
            *px = [grey, grey, grey, 255];
        }
        child.damage_buffer(0, 0, width as i32, height as i32);
        child.frame(qh, child.clone());
        if buffer.attach_to(child).is_ok() {
            child.commit();
        }
    }

    /// `surface` takes the pointer in `rects` (x, y, width, height) but not in
    /// `holes`, from its next commit, which this is not.
    pub fn take_pointer_in(
        &self,
        surface: &wl_surface::WlSurface,
        rects: &[(i32, i32, i32, i32)],
        holes: &[(i32, i32, i32, i32)],
    ) {
        let Ok(region) = Region::new(&self.compositor) else {
            return;
        };
        for &(x, y, w, h) in rects {
            region.add(x, y, w, h);
        }
        for &(x, y, w, h) in holes {
            region.subtract(x, y, w, h);
        }
        surface.set_input_region(Some(region.wl_region()));
    }

    /// Unmap a subsurface without replacing its buffer.
    pub fn unmap_subsurface(&self, child: &wl_surface::WlSurface) {
        child.attach(None, 0, 0);
        child.commit();
    }

    /// Move a mapped subsurface without changing its buffer.
    pub fn move_subsurface(&self, child: &wl_surface::WlSurface, offset: (i32, i32)) {
        if let Some((_, subsurface)) = self
            .subsurfaces
            .iter()
            .find(|(surface, _)| surface == child)
        {
            subsurface.set_position(offset.0, offset.1);
            child.commit();
        }
    }

    /// Place one mapped subsurface above a sibling without changing buffers.
    pub fn place_subsurface_above(
        &self,
        child: &wl_surface::WlSurface,
        sibling: &wl_surface::WlSurface,
    ) {
        if let Some((_, subsurface)) = self
            .subsurfaces
            .iter()
            .find(|(surface, _)| surface == child)
        {
            subsurface.place_above(sibling);
        }
    }

    /// Place one mapped subsurface below a sibling without changing buffers.
    pub fn place_subsurface_below(
        &self,
        child: &wl_surface::WlSurface,
        sibling: &wl_surface::WlSurface,
    ) {
        if let Some((_, subsurface)) = self
            .subsurfaces
            .iter()
            .find(|(surface, _)| surface == child)
        {
            subsurface.place_below(sibling);
        }
    }

    /// Take `child` off its window and leave the surface as it is, as Chromium
    /// does with a page it will show again.
    pub fn take_off(&mut self, child: &wl_surface::WlSurface) {
        let of_child = |(surface, _): &(wl_surface::WlSurface, _)| surface == child;
        if let Some(position) = self.subsurfaces.iter().position(of_child) {
            self.subsurfaces.swap_remove(position).1.destroy();
        }
    }

    /// Put `child`, which was taken off, back on the window, without drawing.
    pub fn put_back(
        &mut self,
        qh: &QueueHandle<TestClient>,
        child: &wl_surface::WlSurface,
        offset: (i32, i32),
    ) {
        let Some(manager) = self.subcompositor.as_ref() else {
            return;
        };
        let parent = self.window.wl_surface();
        let subsurface = manager.get_subsurface(child, parent, qh, ());
        subsurface.set_position(offset.0, offset.1);
        // It is synchronized until told otherwise, so what it drew while it
        // was off the window comes with this commit.
        parent.commit();
        subsurface.set_desync();
        self.subsurfaces.push((child.clone(), subsurface));
    }

    /// Destroy the subsurface role and its surface while it is mapped.
    pub fn destroy_subsurface(&mut self, child: &wl_surface::WlSurface) {
        if let Some(position) = self
            .subsurfaces
            .iter()
            .position(|(surface, _)| surface == child)
        {
            let (_, subsurface) = self.subsurfaces.swap_remove(position);
            subsurface.destroy();
        }
        child.destroy();
    }
}

impl TestClient {
    /// Draw the fixture's popup menu at `size` (and its shadow).
    pub(super) fn draw_popup(&mut self, qh: &QueueHandle<Self>, popup: &Popup, size: (i32, i32)) {
        self.popup_size = Some(size);
        let (sx, sy) = self.popup_shadow;
        let width = (size.0 + 2 * sx) as u32;
        let height = (size.1 + 2 * sy) as u32;
        let Ok((buffer, canvas)) = self.pool.create_buffer(
            width as i32,
            height as i32,
            width as i32 * 4,
            wl_shm::Format::Argb8888,
        ) else {
            return;
        };
        for px in canvas.as_chunks_mut::<4>().0 {
            *px = self.popup_colour;
        }
        if (sx, sy) != (0, 0) {
            popup
                .xdg_surface()
                .set_window_geometry(sx, sy, size.0, size.1);
        }
        let surface = popup.wl_surface();
        if let Some(serial) = self.popup_grab_on_configure.take()
            && let Some(seat) = self.seat.as_ref()
        {
            popup.xdg_popup().grab(seat, serial);
        }
        surface.damage_buffer(0, 0, width as i32, height as i32);
        if buffer.attach_to(surface).is_ok() {
            surface.frame(qh, surface.clone());
            surface.commit();
            self.popup_configured = true;
        }
    }
}
