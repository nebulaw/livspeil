// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! `wl_shm`, served by the server itself rather than Smithay's, so that
//! shared memory is never mapped: a pool is the client's file, checked to
//! be a regular file, and the rows a commit changed are read from it with
//! `pread` into the window's picture. Reading needs no `unsafe`, and a client that
//! shrinks its file gets a read error (and is disconnected) instead of
//! crashing the server with `SIGBUS`.

use std::fs::File;
use std::os::unix::fs::FileExt;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use smithay::reexports::wayland_server::{
    Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New, Resource, WEnum,
    protocol::{
        wl_buffer::{self, WlBuffer},
        wl_shm::{self, WlShm},
        wl_shm_pool::{self, WlShmPool},
    },
};

use super::picture::{Area, BadBuffer, Crop, Format, Layout, Picture};
use super::state::{PoolFile, PoolsFull, ServerState};

/// A client's pool: its file, the size it declared, and its place among
/// the pool files the client may hold.
#[derive(Debug)]
pub(crate) struct Pool {
    file: File,
    size: AtomicU64,
    _place: PoolFile,
}

/// A buffer: its pool and where it is in it.
#[derive(Debug)]
pub(crate) struct ShmBuffer {
    pool: Arc<Pool>,
    pub(crate) layout: Layout,
}

/// Why a committed buffer could not be read.
#[derive(Debug)]
pub(crate) enum ReadError {
    /// Not a buffer of this server's `wl_shm` (none other is offered).
    Foreign,
    /// The file is shorter than the client said, or cannot be read.
    Io(String),
}

/// Scratch space kept between reads; let go when it grew past this.
const SCRATCH_KEPT: usize = 32 << 20;

/// Read `area` (in `crop`'s pixels) of `buffer` from its client's file
/// into `picture` (`crop`'s size). Rows that lie one after the other in
/// the file go straight into the picture in one read; others go through
/// `scratch`.
pub(crate) fn read_into(
    buffer: &WlBuffer,
    crop: Crop,
    area: Area,
    picture: &mut Picture,
    scratch: &mut Vec<u8>,
) -> Result<(), ReadError> {
    let data = buffer.data::<ShmBuffer>().ok_or(ReadError::Foreign)?;
    if area.is_empty() {
        return Ok(());
    }
    let layout = data.layout;
    let (start, len) = layout.span(crop, area);
    let io = |e: std::io::Error| ReadError::Io(e.to_string());
    if layout.packed(crop, area) {
        let at = area.y as usize * picture.width as usize * 4;
        let into = picture
            .pixels
            .get_mut(at..at + len)
            .ok_or_else(|| ReadError::Io("picture too small".to_owned()))?;
        return data.pool.file.read_exact_at(into, start).map_err(io);
    }
    scratch.clear();
    scratch.resize(len, 0);
    let read = data.pool.file.read_exact_at(scratch, start).map_err(io);
    let copied = read.and_then(|()| {
        layout
            .copy(area, scratch, picture)
            .ok_or_else(|| ReadError::Io("short read".to_owned()))
    });
    if scratch.capacity() > SCRATCH_KEPT {
        *scratch = Vec::new();
    }
    copied
}

/// The buffer's layout, when it is one of this server's.
pub(crate) fn layout(buffer: &WlBuffer) -> Option<Layout> {
    buffer.data::<ShmBuffer>().map(|b| b.layout)
}

impl GlobalDispatch<WlShm, ()> for ServerState {
    fn bind(
        _state: &mut Self,
        _dh: &DisplayHandle,
        _client: &Client,
        resource: New<WlShm>,
        _global: &(),
        data_init: &mut DataInit<'_, Self>,
    ) {
        let shm = data_init.init(resource, ());
        shm.format(wl_shm::Format::Argb8888);
        shm.format(wl_shm::Format::Xrgb8888);
    }
}

impl Dispatch<WlShm, ()> for ServerState {
    fn request(
        state: &mut Self,
        client: &Client,
        shm: &WlShm,
        request: wl_shm::Request,
        _data: &(),
        _dh: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        let wl_shm::Request::CreatePool { id, fd, size } = request else {
            return;
        };
        let Ok(size) = u64::try_from(size) else {
            shm.post_error(wl_shm::Error::InvalidStride, "negative pool size");
            return;
        };
        if size == 0 {
            shm.post_error(wl_shm::Error::InvalidStride, "empty pool");
            return;
        }
        let file = File::from(fd);
        // Only a regular file (memfd, tmpfs, a file on disk) can be read
        // without blocking; a pipe or a device is refused.
        let fits = file
            .metadata()
            .is_ok_and(|m| m.file_type().is_file() && m.len() >= size);
        if !fits {
            shm.post_error(
                wl_shm::Error::InvalidFd,
                "the pool is not a regular file of at least its size",
            );
            return;
        }
        let place = match state.take_pool_file(client) {
            Ok(place) => place,
            Err(PoolsFull { cap }) => {
                tracing::warn!(client = ?client.id(), cap, "floor server: too many shm pools");
                shm.post_error(
                    wl_shm::Error::InvalidFd,
                    format!("too many pools: a client may hold {cap}"),
                );
                return;
            }
        };
        data_init.init(
            id,
            Arc::new(Pool {
                file,
                size: AtomicU64::new(size),
                _place: place,
            }),
        );
    }
}

impl Dispatch<WlShmPool, Arc<Pool>> for ServerState {
    fn request(
        _state: &mut Self,
        _client: &Client,
        pool_resource: &WlShmPool,
        request: wl_shm_pool::Request,
        pool: &Arc<Pool>,
        _dh: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        match request {
            wl_shm_pool::Request::CreateBuffer {
                id,
                offset,
                width,
                height,
                stride,
                format,
            } => {
                let format = match format {
                    WEnum::Value(wl_shm::Format::Argb8888) => Format::Argb8888,
                    WEnum::Value(wl_shm::Format::Xrgb8888) => Format::Xrgb8888,
                    _ => {
                        pool_resource.post_error(wl_shm::Error::InvalidFormat, "unknown format");
                        return;
                    }
                };
                let size = pool.size.load(Ordering::Acquire);
                match Layout::check(size, offset, width, height, stride, format) {
                    Ok(layout) => {
                        data_init.init(
                            id,
                            ShmBuffer {
                                pool: pool.clone(),
                                layout,
                            },
                        );
                    }
                    Err(bad) => {
                        let why = match bad {
                            BadBuffer::Size => "buffer size out of range",
                            BadBuffer::Stride => "stride does not match the width",
                            BadBuffer::Bounds => "buffer outside its pool",
                        };
                        pool_resource.post_error(wl_shm::Error::InvalidStride, why);
                    }
                }
            }
            wl_shm_pool::Request::Resize { size } => {
                let ok = u64::try_from(size).is_ok_and(|size| {
                    size >= pool.size.load(Ordering::Acquire)
                        && pool.file.metadata().is_ok_and(|m| m.len() >= size)
                });
                match u64::try_from(size) {
                    Ok(size) if ok => pool.size.store(size, Ordering::Release),
                    _ => pool_resource.post_error(
                        wl_shm::Error::InvalidFd,
                        "a pool only grows, within its file",
                    ),
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<WlBuffer, ShmBuffer> for ServerState {
    fn request(
        _state: &mut Self,
        _client: &Client,
        _buffer: &WlBuffer,
        _request: wl_buffer::Request,
        _data: &ShmBuffer,
        _dh: &DisplayHandle,
        _data_init: &mut DataInit<'_, Self>,
    ) {
        // Destroy is the only request; the object goes by itself.
    }
}
