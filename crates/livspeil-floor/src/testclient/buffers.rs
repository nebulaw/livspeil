// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Drawing: shared-memory and DMA-BUF buffers, scale, viewports,
//! explicit sync and frame callbacks.

#[allow(clippy::wildcard_imports)]
use super::*;

impl TestClient {
    /// A buffer of `width` by `height` with `stride` from a pool of
    /// `pool_size` bytes over `file`: the way to hand the server a bad
    /// buffer on purpose.
    pub fn raw_buffer(
        &self,
        qh: &QueueHandle<TestClient>,
        file: &std::fs::File,
        pool_size: i32,
        width: i32,
        height: i32,
        stride: i32,
    ) -> wl_buffer::WlBuffer {
        use std::os::fd::AsFd;
        let pool = self
            .shm
            .wl_shm()
            .create_pool(file.as_fd(), pool_size, qh, Raw);
        let buffer =
            pool.create_buffer(0, width, height, stride, wl_shm::Format::Argb8888, qh, Raw);
        pool.destroy();
        buffer
    }

    /// Commit a new buffer at the current size whose pixel (x, y) is
    /// `grey(x, y)`, with only `damage` (x, y, width, height) damaged.
    pub fn paint(
        &mut self,
        qh: &QueueHandle<TestClient>,
        damage: (i32, i32, i32, i32),
        grey: impl Fn(i32, i32) -> u8,
    ) {
        let (w, h) = self.size;
        let Ok((buffer, canvas)) =
            self.pool
                .create_buffer(w as i32, h as i32, w as i32 * 4, wl_shm::Format::Argb8888)
        else {
            return;
        };
        let (ax, ay, aw, ah) = damage;
        for (i, px) in canvas.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let v = grey((i as u32 % w) as i32, (i as u32 / w) as i32);
            *px = [v, v, v, 255];
        }
        let surface = self.window.wl_surface();
        surface.damage_buffer(ax, ay, aw, ah);
        surface.frame(qh, surface.clone());
        if buffer.attach_to(surface).is_ok() {
            self.window.commit();
            self.frames_drawn += 1;
        }
    }

    /// Commit a buffer of `pixels` (width, height) at buffer scale
    /// `scale`, or through a viewport to `destination` (logical pixels):
    /// a client drawing for a scaled output.
    pub fn draw_scaled(
        &mut self,
        qh: &QueueHandle<TestClient>,
        pixels: (u32, u32),
        scale: i32,
        destination: Option<(i32, i32)>,
    ) {
        let (w, h) = pixels;
        let Ok((buffer, canvas)) =
            self.pool
                .create_buffer(w as i32, h as i32, w as i32 * 4, wl_shm::Format::Argb8888)
        else {
            return;
        };
        canvas.fill(90);
        let surface = self.window.wl_surface().clone();
        surface.set_buffer_scale(scale);
        if let Some((dw, dh)) = destination
            && let Some(viewporter) = &self.viewporter
        {
            let viewport = self
                .viewport
                .get_or_insert_with(|| viewporter.get_viewport(&surface, qh, ()));
            viewport.set_destination(dw, dh);
        }
        surface.damage_buffer(0, 0, w as i32, h as i32);
        surface.frame(qh, surface.clone());
        if buffer.attach_to(&surface).is_ok() {
            self.window.commit();
            self.frames_drawn += 1;
        }
    }

    /// Commit pending surface state without attaching a new buffer.
    pub fn commit_surface_state(&self) {
        self.window.wl_surface().commit();
    }

    /// Request that the next committed update starts a FIFO barrier.
    pub fn set_fifo_barrier(&self) {
        if let Some(fifo) = &self.fifo {
            fifo.set_barrier();
        }
    }

    /// Make the next committed update wait for the previous FIFO barrier.
    pub fn wait_fifo_barrier(&self) {
        if let Some(fifo) = &self.fifo {
            fifo.wait_barrier();
        }
    }

    /// Request a frame callback and commit without attaching a new buffer.
    /// This exercises the protocol's callback-only, no-content-change path.
    pub fn request_frame(&self, qh: &QueueHandle<TestClient>) {
        let surface = self.window.wl_surface();
        self.request_frame_on(surface, qh);
    }

    /// Request a frame callback on another mapped surface and commit without
    /// attaching content. This lets protocol tests distinguish callback
    /// ownership for popup and subsurface generations from the root path.
    pub fn request_frame_on(&self, surface: &wl_surface::WlSurface, qh: &QueueHandle<TestClient>) {
        surface.frame(qh, surface.clone());
        surface.commit();
    }

    /// Change the root surface's buffer scale and commit it without a new
    /// buffer. This exercises Wayland's state-only layout transition.
    pub fn set_buffer_scale(&self, scale: i32) {
        self.window.wl_surface().set_buffer_scale(scale);
    }

    /// Change a surface's buffer scale without attaching a new buffer.
    pub fn set_surface_buffer_scale(&self, surface: &wl_surface::WlSurface, scale: i32) {
        surface.set_buffer_scale(scale);
    }

    /// Change the root surface's buffer transform for the next commit.
    pub fn set_buffer_transform(&self, transform: wl_output::Transform) {
        self.window.wl_surface().set_buffer_transform(transform);
    }

    /// Change an already-created viewport destination without attaching a
    /// new buffer. Returns false when the client did not bind viewporter.
    pub fn set_viewport_destination(&self, width: i32, height: i32) -> bool {
        let Some(viewport) = &self.viewport else {
            return false;
        };
        viewport.set_destination(width, height);
        true
    }

    /// Make a `linux-dmabuf-v1` buffer of one plane (`fd`, `stride`) of
    /// `width` by `height`, DRM `format` and `modifier`, attach it whole and
    /// commit. `None` without the protocol.
    #[allow(clippy::too_many_arguments)]
    pub fn attach_dmabuf(
        &mut self,
        qh: &QueueHandle<TestClient>,
        fd: std::os::fd::BorrowedFd<'_>,
        width: i32,
        height: i32,
        stride: u32,
        format: u32,
        modifier: u64,
    ) -> Option<wl_buffer::WlBuffer> {
        let surface = self.window.wl_surface().clone();
        self.attach_dmabuf_to(qh, &surface, fd, width, height, stride, format, modifier)
    }

    /// Make a one-plane DMA-BUF, expose it through a viewport at
    /// `destination` logical pixels, attach it to the fixture's toplevel
    /// surface and commit it.  This is the GPU equivalent of
    /// [`TestClient::draw_scaled`].
    #[allow(clippy::too_many_arguments)]
    pub fn attach_dmabuf_scaled(
        &mut self,
        qh: &QueueHandle<TestClient>,
        fd: std::os::fd::BorrowedFd<'_>,
        width: i32,
        height: i32,
        stride: u32,
        format: u32,
        modifier: u64,
        destination: (i32, i32),
    ) -> Option<wl_buffer::WlBuffer> {
        let viewporter = self.viewporter.as_ref()?;
        let surface = self.window.wl_surface().clone();
        let viewport = self
            .viewport
            .get_or_insert_with(|| viewporter.get_viewport(&surface, qh, ()));
        viewport.set_destination(destination.0, destination.1);
        self.attach_dmabuf_to(qh, &surface, fd, width, height, stride, format, modifier)
    }

    /// Make and commit a `linux-dmabuf-v1` buffer on `surface`.
    #[allow(clippy::too_many_arguments)]
    pub fn attach_dmabuf_to(
        &self,
        qh: &QueueHandle<TestClient>,
        surface: &wl_surface::WlSurface,
        fd: std::os::fd::BorrowedFd<'_>,
        width: i32,
        height: i32,
        stride: u32,
        format: u32,
        modifier: u64,
    ) -> Option<wl_buffer::WlBuffer> {
        self.attach_dmabuf_to_inner(
            qh, surface, fd, width, height, stride, format, modifier, false,
        )
    }

    /// Make and commit a one-plane DMA-BUF on `surface` with a frame
    /// callback attached to the same commit. This exercises the callback
    /// lifetime of a GPU-backed presentation rather than a later control
    /// commit.
    #[allow(clippy::too_many_arguments)]
    pub fn attach_dmabuf_with_frame(
        &self,
        qh: &QueueHandle<TestClient>,
        fd: std::os::fd::BorrowedFd<'_>,
        width: i32,
        height: i32,
        stride: u32,
        format: u32,
        modifier: u64,
    ) -> Option<wl_buffer::WlBuffer> {
        let surface = self.window.wl_surface().clone();
        self.attach_dmabuf_to_inner(
            qh, &surface, fd, width, height, stride, format, modifier, true,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn attach_dmabuf_to_inner(
        &self,
        qh: &QueueHandle<TestClient>,
        surface: &wl_surface::WlSurface,
        fd: std::os::fd::BorrowedFd<'_>,
        width: i32,
        height: i32,
        stride: u32,
        format: u32,
        modifier: u64,
        request_frame: bool,
    ) -> Option<wl_buffer::WlBuffer> {
        let buffer = self.dmabuf_buffer(qh, fd, width, height, stride, format, modifier)?;
        if request_frame {
            surface.frame(qh, surface.clone());
        }
        surface.attach(Some(&buffer), 0, 0);
        surface.damage_buffer(0, 0, width, height);
        surface.commit();
        Some(buffer)
    }

    /// Make a `linux-dmabuf-v1` buffer as [`TestClient::attach_dmabuf`]
    /// does, without attaching it.
    #[allow(clippy::too_many_arguments)]
    pub fn dmabuf_buffer(
        &self,
        qh: &QueueHandle<TestClient>,
        fd: std::os::fd::BorrowedFd<'_>,
        width: i32,
        height: i32,
        stride: u32,
        format: u32,
        modifier: u64,
    ) -> Option<wl_buffer::WlBuffer> {
        let dmabuf = self.dmabuf.as_ref()?;
        let params = dmabuf.create_params(qh, ());
        #[allow(clippy::cast_possible_truncation)]
        params.add(fd, 0, 0, stride, (modifier >> 32) as u32, modifier as u32);
        let buffer = params.create_immed(
            width,
            height,
            format,
            zwp_linux_buffer_params_v1::Flags::empty(),
            qh,
            Raw,
        );
        params.destroy();
        Some(buffer)
    }

    /// Use explicit sync on the window: from now on every buffer needs
    /// an acquire and a release point. False without the protocol.
    pub fn explicit_sync(&mut self, qh: &QueueHandle<TestClient>) -> bool {
        let Some(manager) = &self.syncobj else {
            return false;
        };
        if self.syncobj_surface.is_none() {
            self.syncobj_surface = Some(manager.get_surface(self.window.wl_surface(), qh, ()));
        }
        true
    }

    /// Import the DRM syncobj timeline `fd`. `None` without the protocol.
    pub fn import_timeline(
        &self,
        qh: &QueueHandle<TestClient>,
        fd: std::os::fd::BorrowedFd<'_>,
    ) -> Option<wp_linux_drm_syncobj_timeline_v1::WpLinuxDrmSyncobjTimelineV1> {
        Some(self.syncobj.as_ref()?.import_timeline(fd, qh, ()))
    }

    /// Set the acquire and release points of the next commit, on
    /// `timeline` (after [`TestClient::explicit_sync`]).
    pub fn set_sync_points(
        &self,
        timeline: &wp_linux_drm_syncobj_timeline_v1::WpLinuxDrmSyncobjTimelineV1,
        acquire: u64,
        release: u64,
    ) {
        self.set_points((timeline, acquire), (timeline, release));
    }

    /// Set the acquire and release points of the next commit, each on a
    /// timeline of its own (after [`TestClient::explicit_sync`]).
    pub fn set_points(
        &self,
        acquire: (
            &wp_linux_drm_syncobj_timeline_v1::WpLinuxDrmSyncobjTimelineV1,
            u64,
        ),
        release: (
            &wp_linux_drm_syncobj_timeline_v1::WpLinuxDrmSyncobjTimelineV1,
            u64,
        ),
    ) {
        #[allow(clippy::cast_possible_truncation)]
        let split = |p: u64| ((p >> 32) as u32, p as u32);
        if let Some(surface) = &self.syncobj_surface {
            let (hi, lo) = split(acquire.1);
            surface.set_acquire_point(acquire.0, hi, lo);
            let (hi, lo) = split(release.1);
            surface.set_release_point(release.0, hi, lo);
        }
    }

    /// Attach `buffer` to the window and commit.
    pub fn attach(&mut self, buffer: &wl_buffer::WlBuffer, width: i32, height: i32) {
        let surface = self.window.wl_surface().clone();
        self.attach_to(&surface, buffer, width, height);
    }

    /// Attach `buffer` to `surface` and commit it.
    pub fn attach_to(
        &self,
        surface: &wl_surface::WlSurface,
        buffer: &wl_buffer::WlBuffer,
        width: i32,
        height: i32,
    ) {
        surface.attach(Some(buffer), 0, 0);
        surface.damage_buffer(0, 0, width, height);
        surface.commit();
    }

    pub(super) fn draw(&mut self, qh: &QueueHandle<TestClient>) {
        if self.frames_drawn == 0 {
            self.fraction_when_drawn = self.fraction_told;
        }
        let (w, h) = self.size;
        let stride = w as i32 * 4;
        let format = if self.cfg.opaque {
            wl_shm::Format::Xrgb8888
        } else {
            wl_shm::Format::Argb8888
        };
        let Ok((buffer, canvas)) = self.pool.create_buffer(w as i32, h as i32, stride, format)
        else {
            return;
        };
        let base = i32::from(self.cfg.grey);
        for (i, px) in canvas.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let x = (i as u32 % w) as i32;
            let y = (i as u32 / w) as i32;
            // Soft vertical gradient plus a lighter block and a grid so
            // clipping at the rounded corners and scaling are visible.
            let mut v = base + y * 24 / h as i32;
            if (x / 40 + y / 40) % 2 == 0 {
                v += 6;
            }
            if x > 24 && x < 24 + 160 && y > 24 && y < 24 + 56 {
                v = 200;
            }
            let v = v.clamp(0, 255) as u8;
            *px = [v, v, v, 255];
        }
        let surface = self.window.wl_surface();
        surface.damage_buffer(0, 0, w as i32, h as i32);
        surface.frame(qh, surface.clone());
        if buffer.attach_to(surface).is_ok() {
            self.window.commit();
            self.frames_drawn += 1;
        }
    }
}
